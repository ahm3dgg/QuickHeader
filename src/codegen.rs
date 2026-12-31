use anyhow::{Context, Result, bail};
use pdb2::{
    ClassKind, FallibleIterator, FieldAttributes, Indirection, PDB, PrimitiveKind,
    PrimitiveType, Source, TypeData, TypeFinder, TypeIndex, Variant,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;

use crate::winbindex::Arch;

#[derive(Debug, Clone)]
pub struct CodegenOptions {
    pub arch: Arch,
    pub follow_pointers: bool,
    pub include_offsets: bool,
    pub header_banner: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum TypeKind {
    Struct,
    Union,
    Enum,
}

impl TypeKind {
    fn c_keyword(self) -> &'static str {
        match self {
            TypeKind::Struct => "struct",
            TypeKind::Union => "union",
            TypeKind::Enum => "enum",
        }
    }
}

#[derive(Debug, Clone)]
struct RootTarget {
    idx: TypeIndex,
    kind: TypeKind,
    name: String,
    exact_match: bool,
}

#[derive(Debug, Clone)]
struct MemberItem {
    offset: u64,
    name: String,
    field_type: TypeIndex,
    size: u64,
    align: u64,
    bitfield: Option<BitfieldInfo>,
}

#[derive(Debug, Clone, Copy)]
struct BitfieldInfo {
    underlying_type: TypeIndex,
    length: u8,
    position: u8,
    storage_size: u64,
}

#[derive(Debug, Clone)]
pub struct TypeEntry {
    pub kind: &'static str,
    pub name: String,
    pub name_lower: String,
}

/// Fast-path scan of named structs, unions, and enums in the TPI stream.
/// Filters by `raw_kind()` before parsing so non-UDT records are skipped completely.
pub fn list_types<'s, S: Source<'s> + 's>(pdb: &mut PDB<'s, S>) -> Result<Vec<TypeEntry>> {
    let tpi = pdb
        .type_information()
        .context("failed to read TPI stream from PDB")?;
    let mut iter = tpi.iter();
    let est = tpi.len() / 8;
    let mut seen_structs: HashSet<String> = HashSet::with_capacity(est);
    let mut seen_unions: HashSet<String> = HashSet::with_capacity(est / 4);
    let mut seen_enums: HashSet<String> = HashSet::with_capacity(est / 4);

    while let Some(typ) = iter.next().context("failed while iterating TPI records")? {
        if !is_named_type_kind(typ.raw_kind()) {
            continue;
        }
        match typ.parse() {
            Ok(TypeData::Class(c)) => {
                let name = c.name.to_string();
                if !name.is_empty() && !is_anonymous_name(&name) && !seen_structs.contains(name.as_ref()) {
                    seen_structs.insert(name.into_owned());
                }
            }
            Ok(TypeData::Union(u)) => {
                let name = u.name.to_string();
                if !name.is_empty() && !is_anonymous_name(&name) && !seen_unions.contains(name.as_ref()) {
                    seen_unions.insert(name.into_owned());
                }
            }
            Ok(TypeData::Enumeration(e)) => {
                let name = e.name.to_string();
                if !name.is_empty() && !is_anonymous_name(&name) && !seen_enums.contains(name.as_ref()) {
                    seen_enums.insert(name.into_owned());
                }
            }
            _ => {}
        }
    }

    let mut entries: Vec<TypeEntry> =
        Vec::with_capacity(seen_structs.len() + seen_unions.len() + seen_enums.len());
    for name in seen_structs {
        let name_lower = name.to_ascii_lowercase();
        entries.push(TypeEntry {
            kind: "struct",
            name,
            name_lower,
        });
    }
    for name in seen_unions {
        let name_lower = name.to_ascii_lowercase();
        entries.push(TypeEntry {
            kind: "union",
            name,
            name_lower,
        });
    }
    for name in seen_enums {
        let name_lower = name.to_ascii_lowercase();
        entries.push(TypeEntry {
            kind: "enum",
            name,
            name_lower,
        });
    }
    entries.sort_unstable_by(|a, b| a.name_lower.cmp(&b.name_lower).then_with(|| a.kind.cmp(b.kind)));
    Ok(entries)
}

pub fn generate_headers<'s, S: Source<'s> + 's>(
    pdb: &mut PDB<'s, S>,
    requested_types: &[String],
    opts: &CodegenOptions,
) -> Result<(String, Vec<String>)> {
    if requested_types.is_empty() {
        bail!("no type names specified");
    }
    let tpi = pdb
        .type_information()
        .context("failed to read TPI stream from PDB")?;
    let mut finder = tpi.finder();
    let mut iter = tpi.iter();

    let est = tpi.len() / 8;
    let mut canonical_structs: HashMap<String, (TypeIndex, bool, u64)> =
        HashMap::with_capacity(est);
    let mut canonical_unions: HashMap<String, (TypeIndex, bool, u64)> =
        HashMap::with_capacity(est / 4);
    let mut canonical_enums: HashMap<String, (TypeIndex, bool)> = HashMap::with_capacity(est / 4);

    while let Some(typ) = iter.next().context("failed while iterating TPI records")? {
        finder.update(&iter);
        // Fast-path filter: skip non-UDT records (~85% of TPI) without parsing them.
        if !is_named_type_kind(typ.raw_kind()) {
            continue;
        }
        let idx = typ.index();
        match typ.parse() {
            Ok(TypeData::Class(c)) => {
                let name = c.name.to_string();
                if name.is_empty() || is_anonymous_name(&name) {
                    continue;
                }
                let complete = !c.properties.forward_reference() && c.fields.is_some();
                if let Some(entry) = canonical_structs.get_mut(name.as_ref()) {
                    if (!entry.1 && complete) || (entry.1 == complete && c.size > entry.2) {
                        *entry = (idx, complete, c.size);
                    }
                } else {
                    canonical_structs.insert(name.into_owned(), (idx, complete, c.size));
                }
            }
            Ok(TypeData::Union(u)) => {
                let name = u.name.to_string();
                if name.is_empty() || is_anonymous_name(&name) {
                    continue;
                }
                let complete = !u.properties.forward_reference() && u.fields != TypeIndex(0);
                if let Some(entry) = canonical_unions.get_mut(name.as_ref()) {
                    if (!entry.1 && complete) || (entry.1 == complete && u.size > entry.2) {
                        *entry = (idx, complete, u.size);
                    }
                } else {
                    canonical_unions.insert(name.into_owned(), (idx, complete, u.size));
                }
            }
            Ok(TypeData::Enumeration(e)) => {
                let name = e.name.to_string();
                if name.is_empty() || is_anonymous_name(&name) {
                    continue;
                }
                let complete = !e.properties.forward_reference();
                if let Some(entry) = canonical_enums.get_mut(name.as_ref()) {
                    if !entry.1 && complete {
                        *entry = (idx, true);
                    }
                } else {
                    canonical_enums.insert(name.into_owned(), (idx, complete));
                }
            }
            _ => {}
        }
    }

    let struct_map: HashMap<String, TypeIndex> = canonical_structs
        .into_iter()
        .map(|(k, (idx, _, _))| (k, idx))
        .collect();
    let union_map: HashMap<String, TypeIndex> = canonical_unions
        .into_iter()
        .map(|(k, (idx, _, _))| (k, idx))
        .collect();
    let enum_map: HashMap<String, TypeIndex> = canonical_enums
        .into_iter()
        .map(|(k, (idx, _))| (k, idx))
        .collect();

    let mut targets: Vec<RootTarget> = Vec::with_capacity(requested_types.len());
    let mut seen_target_idx: HashSet<TypeIndex> = HashSet::with_capacity(requested_types.len());
    let mut errors: Vec<String> = Vec::new();
    for req in requested_types {
        match find_root_type(req, &struct_map, &union_map, &enum_map) {
            Ok(target) => {
                if !target.exact_match {
                    eprintln!(
                        "[*] Exact match for '{req}' not found; resolved to '{}'",
                        target.name
                    );
                }
                if seen_target_idx.insert(target.idx) {
                    targets.push(target);
                }
            }
            Err(err) => errors.push(err.to_string()),
        }
    }
    if !errors.is_empty() {
        bail!("{}", errors.join("\n"));
    }

    let mut cg = Generator {
        finder: &finder,
        structs: &struct_map,
        unions: &union_map,
        enums: &enum_map,
        opts,
        visiting: HashSet::new(),
        visited: HashSet::new(),
        order: Vec::new(),
        forward_decls: BTreeSet::new(),
        emitted_enums: HashSet::new(),
        emitted_enumerators: HashSet::new(),
        uses_int128: false,
        size_cache: HashMap::new(),
        align_cache: HashMap::new(),
        member_cache: HashMap::new(),
    };

    for target in &targets {
        cg.collect_type(target.idx, true)?;
    }

    let mut out = String::with_capacity(targets.len().saturating_mul(16 * 1024).min(4 * 1024 * 1024));
    writeln!(out, "// {}", opts.header_banner).unwrap();
    if targets.len() == 1 {
        let t = &targets[0];
        writeln!(out, "// Resolved type: {} {}", t.kind.c_keyword(), t.name).unwrap();
    } else {
        let list: Vec<String> = targets
            .iter()
            .map(|t| format!("{} {}", t.kind.c_keyword(), t.name))
            .collect();
        writeln!(out, "// Resolved types: {}", list.join(", ")).unwrap();
    }
    writeln!(out, "// Self-contained C header.").unwrap();
    writeln!(out, "#pragma once").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "#if !defined(__IDA__) && !defined(_MSC_VER)").unwrap();
    writeln!(out, "#ifndef __int8").unwrap();
    writeln!(out, "#define __int8 char").unwrap();
    writeln!(out, "#endif").unwrap();
    writeln!(out, "#ifndef __int16").unwrap();
    writeln!(out, "#define __int16 short").unwrap();
    writeln!(out, "#endif").unwrap();
    writeln!(out, "#ifndef __int32").unwrap();
    writeln!(out, "#define __int32 int").unwrap();
    writeln!(out, "#endif").unwrap();
    writeln!(out, "#ifndef __int64").unwrap();
    writeln!(out, "#define __int64 long long").unwrap();
    writeln!(out, "#endif").unwrap();
    writeln!(out, "#endif").unwrap();
    writeln!(out).unwrap();

    if cg.uses_int128 {
        writeln!(out, "struct _QUICKHEADER_UINT128 {{").unwrap();
        writeln!(out, "    unsigned __int64 LowPart;").unwrap();
        writeln!(out, "    unsigned __int64 HighPart;").unwrap();
        writeln!(out, "}};").unwrap();
        writeln!(out).unwrap();
    }

    // Emit forward declarations for all pointer/self-referenced structs and unions so mutual
    // recursion and incomplete opaque pointers parse cleanly in standard C parsers.
    if !cg.forward_decls.is_empty() {
        writeln!(out, "/* Forward declarations */").unwrap();
        for (kw, tag) in &cg.forward_decls {
            writeln!(out, "{kw} {tag};").unwrap();
        }
        writeln!(out).unwrap();
    }

    let mut emitted_body_tags: HashSet<(TypeKind, String)> = HashSet::new();
    let order = cg.order.clone();
    for idx in order {
        if let Some(tag) = cg.canonical_tag_of(idx)
            && !emitted_body_tags.insert(tag)
        {
            continue;
        }
        cg.emit_type_def(&mut out, idx)?;
    }

    let resolved_names = targets.into_iter().map(|t| t.name).collect();
    Ok((out, resolved_names))
}

fn is_named_type_kind(kind: u16) -> bool {
    matches!(
        kind,
        0x0004..=0x0007 // LF_{CLASS,STRUCTURE,UNION,ENUM}_16t
            | 0x1004..=0x1007 // LF_{CLASS,STRUCTURE,UNION,ENUM}_ST
            | 0x1504..=0x1507 // LF_{CLASS,STRUCTURE,UNION,ENUM}
            | 0x1519 // LF_INTERFACE
            | 0x1608..=0x160b // LF_{CLASS,STRUCTURE,UNION,INTERFACE}2
    )
}

fn find_root_type(
    raw: &str,
    structs: &HashMap<String, TypeIndex>,
    unions: &HashMap<String, TypeIndex>,
    enums: &HashMap<String, TypeIndex>,
) -> Result<RootTarget> {
    let trimmed = raw.trim();
    let (hint, name) = if let Some(rest) = trimmed.strip_prefix("struct ") {
        (Some(TypeKind::Struct), rest.trim())
    } else if let Some(rest) = trimmed.strip_prefix("class ") {
        (Some(TypeKind::Struct), rest.trim())
    } else if let Some(rest) = trimmed.strip_prefix("union ") {
        (Some(TypeKind::Union), rest.trim())
    } else if let Some(rest) = trimmed.strip_prefix("enum ") {
        (Some(TypeKind::Enum), rest.trim())
    } else {
        (None, trimmed)
    };

    let lookup_exact = |candidate: &str, exact: bool| -> Option<RootTarget> {
        let order: &[TypeKind] = match hint {
            Some(TypeKind::Struct) => &[TypeKind::Struct],
            Some(TypeKind::Union) => &[TypeKind::Union],
            Some(TypeKind::Enum) => &[TypeKind::Enum],
            None => &[TypeKind::Struct, TypeKind::Union, TypeKind::Enum],
        };
        for &kind in order {
            let map = match kind {
                TypeKind::Struct => structs,
                TypeKind::Union => unions,
                TypeKind::Enum => enums,
            };
            if let Some(&idx) = map.get(candidate) {
                return Some(RootTarget {
                    idx,
                    kind,
                    name: candidate.to_string(),
                    exact_match: exact,
                });
            }
        }
        None
    };

    if let Some(hit) = lookup_exact(name, true) {
        return Ok(hit);
    }
    if !name.starts_with('_') {
        let with_underscore = format!("_{name}");
        if let Some(hit) = lookup_exact(&with_underscore, false) {
            return Ok(hit);
        }
    }

    // Case-insensitive fallback
    let lower = name.to_ascii_lowercase();
    let lower_u = format!("_{lower}");
    for (map, kind) in [
        (structs, TypeKind::Struct),
        (unions, TypeKind::Union),
        (enums, TypeKind::Enum),
    ] {
        if let Some(h) = hint
            && h != kind
        {
            continue;
        }
        if let Some((k, &idx)) = map
            .iter()
            .find(|(k, _)| {
                let kl = k.to_ascii_lowercase();
                kl == lower || kl == lower_u
            })
        {
            return Ok(RootTarget {
                idx,
                kind,
                name: k.clone(),
                exact_match: false,
            });
        }
    }

    // Suggest nearby matches (only allocated on error path)
    let mut suggestions: Vec<String> = structs
        .keys()
        .chain(unions.keys())
        .chain(enums.keys())
        .filter(|n| n.to_ascii_lowercase().contains(&lower))
        .cloned()
        .collect();
    suggestions.sort();
    suggestions.dedup();
    suggestions.truncate(8);

    let hint_msg = if suggestions.is_empty() {
        String::new()
    } else {
        format!("\nDid you mean: {}?", suggestions.join(", "))
    };
    bail!("type '{raw}' not found in PDB.{hint_msg}");
}

struct Generator<'a, 't> {
    finder: &'a TypeFinder<'t>,
    structs: &'a HashMap<String, TypeIndex>,
    unions: &'a HashMap<String, TypeIndex>,
    enums: &'a HashMap<String, TypeIndex>,
    opts: &'a CodegenOptions,
    visiting: HashSet<TypeIndex>,
    visited: HashSet<TypeIndex>,
    order: Vec<TypeIndex>,
    forward_decls: BTreeSet<(&'static str, String)>,
    emitted_enums: HashSet<String>,
    emitted_enumerators: HashSet<String>,
    uses_int128: bool,
    size_cache: HashMap<TypeIndex, u64>,
    align_cache: HashMap<TypeIndex, u64>,
    member_cache: HashMap<TypeIndex, Rc<[MemberItem]>>,
}

impl<'a, 't> Generator<'a, 't> {
    fn canonicalize(&self, idx: TypeIndex) -> TypeIndex {
        let Ok(item) = self.finder.find(idx) else {
            return idx;
        };
        match item.parse() {
            Ok(TypeData::Class(c)) => {
                let name = c.name.to_string();
                if let Some(&canon) = self.structs.get(name.as_ref()) {
                    canon
                } else {
                    idx
                }
            }
            Ok(TypeData::Union(u)) => {
                let name = u.name.to_string();
                if let Some(&canon) = self.unions.get(name.as_ref()) {
                    canon
                } else {
                    idx
                }
            }
            Ok(TypeData::Enumeration(e)) => {
                let name = e.name.to_string();
                if let Some(&canon) = self.enums.get(name.as_ref()) {
                    canon
                } else {
                    idx
                }
            }
            _ => idx,
        }
    }

    fn canonical_tag_of(&self, idx: TypeIndex) -> Option<(TypeKind, String)> {
        let item = self.finder.find(idx).ok()?;
        match item.parse().ok()? {
            TypeData::Class(c) => {
                let name = c.name.to_string();
                if is_anonymous_name(&name) {
                    None
                } else {
                    Some((TypeKind::Struct, sanitize_ident(&name)))
                }
            }
            TypeData::Union(u) => {
                let name = u.name.to_string();
                if is_anonymous_name(&name) {
                    None
                } else {
                    Some((TypeKind::Union, sanitize_ident(&name)))
                }
            }
            TypeData::Enumeration(e) => {
                let name = e.name.to_string();
                if is_anonymous_name(&name) {
                    None
                } else {
                    Some((TypeKind::Enum, sanitize_ident(&name)))
                }
            }
            _ => None,
        }
    }

    fn collect_type(&mut self, raw_idx: TypeIndex, by_value: bool) -> Result<()> {
        let idx = self.canonicalize(raw_idx);
        if idx == TypeIndex(0) {
            return Ok(());
        }
        let Ok(item) = self.finder.find(idx) else {
            return Ok(());
        };
        let Ok(data) = item.parse() else {
            return Ok(());
        };

        match data {
            TypeData::Primitive(p) => {
                if p.indirection.is_none()
                    && matches!(
                        p.kind,
                        PrimitiveKind::Octa
                            | PrimitiveKind::UOcta
                            | PrimitiveKind::I128
                            | PrimitiveKind::U128
                    )
                {
                    self.uses_int128 = true;
                }
            }
            TypeData::Modifier(m) => {
                self.collect_type(m.underlying_type, by_value)?;
            }
            TypeData::Pointer(ptr) => {
                if ptr.attributes.pointer_to_member() {
                    return Ok(());
                }
                let expand = self.opts.follow_pointers;
                self.collect_type(ptr.underlying_type, expand)?;
            }
            TypeData::Array(arr) => {
                self.collect_type(arr.element_type, by_value)?;
            }
            TypeData::Bitfield(bf) => {
                self.collect_type(bf.underlying_type, true)?;
            }
            TypeData::Procedure(proc_ty) => {
                if let Some(ret) = proc_ty.return_type {
                    self.collect_type(ret, false)?;
                }
                if let Ok(args_item) = self.finder.find(proc_ty.argument_list)
                    && let Ok(TypeData::ArgumentList(list)) = args_item.parse()
                {
                    for arg in list.arguments {
                        self.collect_type(arg, false)?;
                    }
                }
            }
            TypeData::Enumeration(e) => {
                let name = e.name.to_string();
                if is_anonymous_name(&name) {
                    return Ok(());
                }
                if self.visited.contains(&idx) || self.visiting.contains(&idx) {
                    return Ok(());
                }
                self.visiting.insert(idx);
                self.collect_type(e.underlying_type, true)?;
                self.visiting.remove(&idx);
                self.visited.insert(idx);
                self.order.push(idx);
            }
            TypeData::Class(c) => {
                let name = c.name.to_string();
                let safe = sanitize_ident(&name);
                let anon = is_anonymous_name(&name);

                if !by_value {
                    if !anon {
                        self.forward_decls.insert(("struct", safe));
                    }
                    return Ok(());
                }

                if self.visited.contains(&idx) || self.visiting.contains(&idx) {
                    if !anon {
                        self.forward_decls.insert(("struct", safe));
                    }
                    return Ok(());
                }

                if c.fields.is_none() {
                    if !anon {
                        self.forward_decls.insert(("struct", safe));
                    }
                    if c.size > 0 && !anon {
                        self.visited.insert(idx);
                        self.order.push(idx);
                    }
                    return Ok(());
                }

                self.visiting.insert(idx);
                let members = self.collect_members(c.fields)?;
                for m in members.iter() {
                    self.collect_member_deps(m.field_type)?;
                }
                self.visiting.remove(&idx);

                if !anon {
                    self.visited.insert(idx);
                    self.order.push(idx);
                }
            }
            TypeData::Union(u) => {
                let name = u.name.to_string();
                let safe = sanitize_ident(&name);
                let anon = is_anonymous_name(&name);

                if !by_value {
                    if !anon {
                        self.forward_decls.insert(("union", safe));
                    }
                    return Ok(());
                }

                if self.visited.contains(&idx) || self.visiting.contains(&idx) {
                    if !anon {
                        self.forward_decls.insert(("union", safe));
                    }
                    return Ok(());
                }

                if u.fields == TypeIndex(0) {
                    if !anon {
                        self.forward_decls.insert(("union", safe));
                    }
                    if u.size > 0 && !anon {
                        self.visited.insert(idx);
                        self.order.push(idx);
                    }
                    return Ok(());
                }

                self.visiting.insert(idx);
                let members = self.collect_members(Some(u.fields))?;
                for m in members.iter() {
                    self.collect_member_deps(m.field_type)?;
                }
                self.visiting.remove(&idx);

                if !anon {
                    self.visited.insert(idx);
                    self.order.push(idx);
                }
            }
            _ => {}
        }

        Ok(())
    }

    fn collect_member_deps(&mut self, raw_idx: TypeIndex) -> Result<()> {
        let idx = self.canonicalize(raw_idx);
        let Ok(item) = self.finder.find(idx) else {
            return Ok(());
        };
        match item.parse() {
            Ok(TypeData::Modifier(m)) => self.collect_member_deps(m.underlying_type),
            Ok(TypeData::Class(c)) if is_anonymous_name(&c.name.to_string()) => {
                if self.visiting.contains(&idx) {
                    return Ok(());
                }
                self.visiting.insert(idx);
                let members = self.collect_members(c.fields)?;
                for m in members.iter() {
                    self.collect_member_deps(m.field_type)?;
                }
                self.visiting.remove(&idx);
                Ok(())
            }
            Ok(TypeData::Union(u)) if is_anonymous_name(&u.name.to_string()) => {
                if self.visiting.contains(&idx) {
                    return Ok(());
                }
                self.visiting.insert(idx);
                let members = self.collect_members(Some(u.fields))?;
                for m in members.iter() {
                    self.collect_member_deps(m.field_type)?;
                }
                self.visiting.remove(&idx);
                Ok(())
            }
            _ => self.collect_type(idx, true),
        }
    }

    fn collect_members(&mut self, field_list_idx: Option<TypeIndex>) -> Result<Rc<[MemberItem]>> {
        let Some(root_idx) = field_list_idx else {
            return Ok(Rc::from([]));
        };
        if let Some(cached) = self.member_cache.get(&root_idx) {
            return Ok(Rc::clone(cached));
        }

        let mut out = Vec::new();
        let mut current = Some(root_idx);
        let mut seen = HashSet::new();
        let mut base_counter = 0usize;

        while let Some(idx) = current {
            if !seen.insert(idx) {
                break;
            }
            let Ok(item) = self.finder.find(idx) else {
                break;
            };
            let Ok(TypeData::FieldList(list)) = item.parse() else {
                break;
            };
            for field in list.fields {
                match field {
                    TypeData::Member(m) => {
                        let ft = self.canonicalize(m.field_type);
                        let (size, align, bitfield) = self.inspect_member_layout(ft);
                        out.push(MemberItem {
                            offset: m.offset,
                            name: m.name.to_string().into_owned(),
                            field_type: ft,
                            size,
                            align,
                            bitfield,
                        });
                    }
                    TypeData::BaseClass(b) => {
                        let ft = self.canonicalize(b.base_class);
                        let (size, align, _) = self.inspect_member_layout(ft);
                        let name = format!("_base_{base_counter}");
                        base_counter += 1;
                        out.push(MemberItem {
                            offset: u64::from(b.offset),
                            name,
                            field_type: ft,
                            size,
                            align,
                            bitfield: None,
                        });
                    }
                    _ => {}
                }
            }
            current = list.continuation;
        }

        let rc: Rc<[MemberItem]> = Rc::from(out);
        self.member_cache.insert(root_idx, Rc::clone(&rc));
        Ok(rc)
    }

    fn inspect_member_layout(&mut self, idx: TypeIndex) -> (u64, u64, Option<BitfieldInfo>) {
        if let Ok(item) = self.finder.find(idx)
            && let Ok(TypeData::Bitfield(bf)) = item.parse()
        {
            let size = self.type_size(bf.underlying_type).max(1);
            let align = self.type_align(bf.underlying_type).max(1);
            return (
                size,
                align,
                Some(BitfieldInfo {
                    underlying_type: bf.underlying_type,
                    length: bf.length,
                    position: bf.position,
                    storage_size: size,
                }),
            );
        }
        (self.type_size(idx), self.type_align(idx).max(1), None)
    }

    fn type_size(&mut self, raw_idx: TypeIndex) -> u64 {
        let idx = self.canonicalize(raw_idx);
        if let Some(&cached) = self.size_cache.get(&idx) {
            return cached;
        }
        // Guard against cycles
        self.size_cache.insert(idx, 0);
        let size = self.compute_type_size(idx);
        self.size_cache.insert(idx, size);
        size
    }

    fn compute_type_size(&mut self, idx: TypeIndex) -> u64 {
        let Ok(item) = self.finder.find(idx) else {
            return 0;
        };
        let Ok(data) = item.parse() else {
            return 0;
        };
        match data {
            TypeData::Primitive(p) => primitive_size(p, self.opts.arch),
            TypeData::Pointer(ptr) => {
                if ptr.attributes.pointer_to_member() {
                    self.opts.arch.pointer_size()
                } else {
                    match ptr.attributes.size() {
                        0 => self.opts.arch.pointer_size(),
                        s => u64::from(s),
                    }
                }
            }
            TypeData::Modifier(m) => self.type_size(m.underlying_type),
            TypeData::Class(c) => c.size,
            TypeData::Union(u) => u.size,
            TypeData::Enumeration(e) => self.type_size(e.underlying_type),
            TypeData::Bitfield(bf) => self.type_size(bf.underlying_type),
            TypeData::Array(arr) => {
                // In PDB, ArrayType::dimensions contains cumulative byte sizes.
                arr.dimensions.first().map(|&d| u64::from(d)).unwrap_or(0)
            }
            _ => 0,
        }
    }

    fn type_align(&mut self, raw_idx: TypeIndex) -> u64 {
        let idx = self.canonicalize(raw_idx);
        if let Some(&cached) = self.align_cache.get(&idx) {
            return cached;
        }
        self.align_cache.insert(idx, 1);
        let align = self.compute_type_align(idx).max(1);
        self.align_cache.insert(idx, align);
        align
    }

    fn compute_type_align(&mut self, idx: TypeIndex) -> u64 {
        let Ok(item) = self.finder.find(idx) else {
            return 1;
        };
        let Ok(data) = item.parse() else {
            return 1;
        };
        let ptr_size = self.opts.arch.pointer_size();
        match data {
            TypeData::Primitive(p) => primitive_size(p, self.opts.arch).clamp(1, 8),
            TypeData::Pointer(_) => ptr_size,
            TypeData::Modifier(m) => self.type_align(m.underlying_type),
            TypeData::Enumeration(e) => self.type_align(e.underlying_type),
            TypeData::Bitfield(bf) => self.type_align(bf.underlying_type),
            TypeData::Array(arr) => self.type_align(arr.element_type),
            TypeData::Class(c) => {
                if let Ok(members) = self.collect_members(c.fields) {
                    members
                        .iter()
                        .map(|m| m.align)
                        .max()
                        .unwrap_or(1)
                        .clamp(1, 16)
                } else {
                    1
                }
            }
            TypeData::Union(u) => {
                if let Ok(members) = self.collect_members(Some(u.fields)) {
                    members
                        .iter()
                        .map(|m| m.align)
                        .max()
                        .unwrap_or(1)
                        .clamp(1, 16)
                } else {
                    1
                }
            }
            _ => 1,
        }
    }

    fn emit_type_def(&mut self, out: &mut String, idx: TypeIndex) -> Result<()> {
        let Ok(item) = self.finder.find(idx) else {
            return Ok(());
        };
        match item.parse()? {
            TypeData::Enumeration(e) => {
                let name = sanitize_ident(&e.name.to_string());
                if !self.emitted_enums.insert(name.clone()) {
                    return Ok(());
                }
                let raw_size = self.type_size(e.underlying_type);
                let underlying_size = if raw_size == 0 { 4 } else { raw_size };
                let underlying_c = self.base_type_str(e.underlying_type);
                let values = self.collect_enum_values(e.fields)?;

                if underlying_size == 4 {
                    writeln!(out, "/* size: 0x{underlying_size:x} */").unwrap();
                    writeln!(out, "enum {name} {{").unwrap();
                    self.write_enumerators(out, &name, &values, false);
                    writeln!(out, "}};").unwrap();
                } else if underlying_size < 4 {
                    writeln!(
                        out,
                        "/* size: 0x{underlying_size:x} (underlying: {underlying_c}) */"
                    )
                    .unwrap();
                    writeln!(out, "typedef {underlying_c} {name};").unwrap();
                    if !values.is_empty() {
                        writeln!(out, "enum {{").unwrap();
                        self.write_enumerators(out, &name, &values, false);
                        writeln!(out, "}};").unwrap();
                    }
                } else {
                    writeln!(
                        out,
                        "/* size: 0x{underlying_size:x} (64-bit enum; constants in comments for C compatibility) */"
                    )
                    .unwrap();
                    writeln!(out, "typedef {underlying_c} {name};").unwrap();
                    if !values.is_empty() {
                        writeln!(out, "/*").unwrap();
                        self.write_enumerators(out, &name, &values, true);
                        writeln!(out, "*/").unwrap();
                    }
                }
                writeln!(out).unwrap();
            }
            TypeData::Class(c) => {
                let kind_kw = match c.kind {
                    ClassKind::Class | ClassKind::Struct | ClassKind::Interface => "struct",
                };
                let name = sanitize_ident(&c.name.to_string());
                if c.fields.is_none() {
                    writeln!(out, "/* opaque size: 0x{:x} */", c.size).unwrap();
                    writeln!(out, "{kind_kw} {name} {{").unwrap();
                    writeln!(out, "    unsigned char _opaque[0x{:x}];", c.size.max(1)).unwrap();
                    writeln!(out, "}};").unwrap();
                    writeln!(out).unwrap();
                    return Ok(());
                }

                let members = self.collect_members(c.fields)?;
                let align = members.iter().map(|m| m.align).max().unwrap_or(1).clamp(1, 16);
                let packed = members.iter().any(|m| m.align > 1 && m.offset % m.align != 0);

                writeln!(out, "/* size: 0x{:x}, align: {align} */", c.size).unwrap();
                if packed {
                    writeln!(out, "#pragma pack(push, 1)").unwrap();
                }
                writeln!(out, "{kind_kw} {name} {{").unwrap();
                let mut active = HashSet::new();
                active.insert(idx);
                let mut pad_id = 0usize;
                let end = self.emit_struct_members(out, &members, 0, c.size, 1, &mut active, &mut pad_id)?;
                if c.size > end {
                    let gap = c.size - end;
                    let pad_comment = self.offset_comment(end);
                    writeln!(
                        out,
                        "    unsigned char _pad_tail_{pad_id}[0x{gap:x}];{pad_comment}"
                    )
                    .unwrap();
                }
                writeln!(out, "}};").unwrap();
                if packed {
                    writeln!(out, "#pragma pack(pop)").unwrap();
                }
                writeln!(out).unwrap();
            }
            TypeData::Union(u) => {
                let name = sanitize_ident(&u.name.to_string());
                if u.fields == TypeIndex(0) {
                    writeln!(out, "/* opaque size: 0x{:x} */", u.size).unwrap();
                    writeln!(out, "union {name} {{").unwrap();
                    writeln!(out, "    unsigned char _opaque[0x{:x}];", u.size.max(1)).unwrap();
                    writeln!(out, "}};").unwrap();
                    writeln!(out).unwrap();
                    return Ok(());
                }
                let members = self.collect_members(Some(u.fields))?;
                let align = members.iter().map(|m| m.align).max().unwrap_or(1).clamp(1, 16);
                writeln!(out, "/* size: 0x{:x}, align: {align} */", u.size).unwrap();
                writeln!(out, "union {name} {{").unwrap();
                let mut active = HashSet::new();
                active.insert(idx);
                let mut pad_id = 0usize;
                self.emit_union_members(out, &members, u.size, 1, &mut active, &mut pad_id)?;
                writeln!(out, "}};").unwrap();
                writeln!(out).unwrap();
            }
            _ => {}
        }
        Ok(())
    }

    fn collect_enum_values(&self, fields_idx: TypeIndex) -> Result<Vec<(String, Variant)>> {
        let mut values = Vec::new();
        let mut current = Some(fields_idx);
        let mut seen = HashSet::new();

        while let Some(idx) = current {
            if !seen.insert(idx) {
                break;
            }
            let Ok(item) = self.finder.find(idx) else {
                break;
            };
            let Ok(TypeData::FieldList(list)) = item.parse() else {
                break;
            };
            for field in list.fields {
                if let TypeData::Enumerate(en) = field {
                    values.push((en.name.to_string().into_owned(), en.value));
                }
            }
            current = list.continuation;
        }
        Ok(values)
    }

    fn write_enumerators(
        &mut self,
        out: &mut String,
        enum_name: &str,
        values: &[(String, Variant)],
        in_comment: bool,
    ) {
        let mut local_seen = HashSet::new();
        for (i, (raw_name, val)) in values.iter().enumerate() {
            let mut ident = sanitize_ident(raw_name);
            if !in_comment && self.emitted_enumerators.contains(&ident) {
                ident = format!("{enum_name}_{ident}");
            }
            if !local_seen.insert(ident.clone()) {
                ident = format!("{ident}_{i}");
                local_seen.insert(ident.clone());
            }
            if !in_comment {
                self.emitted_enumerators.insert(ident.clone());
            }
            let formatted = format_variant(*val);
            let comma = if i + 1 < values.len() && !in_comment { "," } else { "" };
            writeln!(out, "    {ident} = {formatted}{comma}").unwrap();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_struct_members(
        &mut self,
        out: &mut String,
        raw_members: &[MemberItem],
        base_offset: u64,
        total_size: u64,
        indent: usize,
        active_inline: &mut HashSet<TypeIndex>,
        pad_id: &mut usize,
    ) -> Result<u64> {
        let mut members: Vec<MemberItem> = raw_members.to_vec();
        members.sort_by_key(|m| {
            (
                m.offset,
                u8::from(m.bitfield.is_none()),
                m.bitfield.map(|b| b.position).unwrap_or(0),
            )
        });

        let pad_str = "    ".repeat(indent);
        let mut cursor = base_offset;
        let mut used_names: HashSet<String> = HashSet::new();

        // Group members into overlapping byte-range clusters
        let mut i = 0;
        while i < members.len() {
            let g_start = members[i].offset;
            let mut g_end = g_start.saturating_add(members[i].size);
            let mut j = i + 1;
            while j < members.len() {
                let m = &members[j];
                let m_end = m.offset.saturating_add(m.size);
                // Overlap occurs if m starts before g_end (or zero-sized at same offset with another field)
                let overlaps = if members[i].size == 0 && m.size == 0 {
                    m.offset == g_start
                } else {
                    m.offset < g_end
                };
                if overlaps {
                    g_end = g_end.max(m_end);
                    j += 1;
                } else {
                    break;
                }
            }

            if g_start > cursor {
                let gap = g_start - cursor;
                let id = *pad_id;
                *pad_id += 1;
                let comment = self.offset_comment(cursor);
                writeln!(out, "{pad_str}unsigned char _pad_{id}[0x{gap:x}];{comment}").unwrap();
                cursor = g_start;
            }

            let group = &members[i..j];
            if group.len() == 1 {
                let m = &group[0];
                if let Some(bf) = m.bitfield {
                    self.emit_bitfield_run(
                        out,
                        &[m.clone()],
                        m.offset,
                        bf.storage_size,
                        indent,
                        &mut used_names,
                        pad_id,
                    );
                } else {
                    self.emit_single_member(
                        out,
                        m,
                        indent,
                        &mut used_names,
                        active_inline,
                        pad_id,
                        true,
                    )?;
                }
                cursor = cursor.max(g_end);
            } else if group.iter().all(|m| {
                m.bitfield.is_some()
                    && m.offset == g_start
                    && m.bitfield.map(|b| b.storage_size)
                        == group[0].bitfield.map(|b| b.storage_size)
            }) && bitfields_non_overlapping(group) {
                // Pure bitfield group sharing one storage unit
                let storage = group[0].bitfield.unwrap().storage_size;
                self.emit_bitfield_run(out, group, g_start, storage, indent, &mut used_names, pad_id);
                cursor = cursor.max(g_start.saturating_add(storage));
            } else {
                // Overlapping members: partition into non-overlapping lanes inside an anonymous union
                let lanes = partition_into_lanes(group);
                let union_comment = self.offset_comment(g_start);
                writeln!(out, "{pad_str}union {{{union_comment}").unwrap();
                for lane in lanes {
                    if lane.len() == 1 {
                        let m = &lane[0];
                        if let Some(bf) = m.bitfield {
                            let inner_pad = "    ".repeat(indent + 1);
                            writeln!(out, "{inner_pad}struct {{").unwrap();
                            self.emit_bitfield_run(
                                out,
                                &[m.clone()],
                                m.offset,
                                bf.storage_size,
                                indent + 2,
                                &mut used_names,
                                pad_id,
                            );
                            writeln!(out, "{inner_pad}}};").unwrap();
                        } else {
                            self.emit_single_member(
                                out,
                                m,
                                indent + 1,
                                &mut used_names,
                                active_inline,
                                pad_id,
                                false,
                            )?;
                        }
                    } else if lane.iter().all(|m| {
                        m.bitfield.is_some()
                            && m.offset == lane[0].offset
                            && m.bitfield.map(|b| b.storage_size)
                                == lane[0].bitfield.map(|b| b.storage_size)
                    }) && bitfields_non_overlapping(&lane) {
                        let inner_pad = "    ".repeat(indent + 1);
                        let storage = lane[0].bitfield.unwrap().storage_size;
                        writeln!(out, "{inner_pad}struct {{").unwrap();
                        self.emit_bitfield_run(
                            out,
                            &lane,
                            lane[0].offset,
                            storage,
                            indent + 2,
                            &mut used_names,
                            pad_id,
                        );
                        writeln!(out, "{inner_pad}}};").unwrap();
                    } else {
                        let inner_pad = "    ".repeat(indent + 1);
                        writeln!(out, "{inner_pad}struct {{").unwrap();
                        let lane_end = self.emit_struct_members(
                            out,
                            &lane,
                            g_start,
                            g_end,
                            indent + 2,
                            active_inline,
                            pad_id,
                        )?;
                        let _ = lane_end;
                        writeln!(out, "{inner_pad}}};").unwrap();
                    }
                }
                writeln!(out, "{pad_str}}};").unwrap();
                cursor = cursor.max(g_end);
            }

            i = j;
        }

        if total_size > base_offset && cursor > total_size {
            // Leave cursor as-is when PDB reports padded/overlapping layout larger than nominal.
        }
        Ok(cursor)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_union_members(
        &mut self,
        out: &mut String,
        members: &[MemberItem],
        total_size: u64,
        indent: usize,
        active_inline: &mut HashSet<TypeIndex>,
        pad_id: &mut usize,
    ) -> Result<()> {
        let mut used_names = HashSet::new();
        let mut max_size = 0u64;
        for m in members {
            max_size = max_size.max(m.size);
            if let Some(bf) = m.bitfield {
                let pad = "    ".repeat(indent);
                writeln!(out, "{pad}struct {{").unwrap();
                self.emit_bitfield_run(
                    out,
                    &[m.clone()],
                    m.offset,
                    bf.storage_size,
                    indent + 1,
                    &mut used_names,
                    pad_id,
                );
                writeln!(out, "{pad}}};").unwrap();
            } else {
                self.emit_single_member(out, m, indent, &mut used_names, active_inline, pad_id, false)?;
            }
        }
        if total_size > max_size {
            let pad = "    ".repeat(indent);
            let id = *pad_id;
            *pad_id += 1;
            writeln!(out, "{pad}unsigned char _pad_{id}[0x{total_size:x}];").unwrap();
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_bitfield_run(
        &mut self,
        out: &mut String,
        group: &[MemberItem],
        offset: u64,
        storage_size: u64,
        indent: usize,
        used_names: &mut HashSet<String>,
        pad_id: &mut usize,
    ) {
        let mut items: Vec<&MemberItem> = group.iter().collect();
        items.sort_by_key(|m| m.bitfield.unwrap().position);

        let pad = "    ".repeat(indent);
        let storage_type = unsigned_int_for_size(storage_size);
        let total_bits = storage_size * 8;
        let mut bit_cursor = 0u64;

        for m in items {
            let bf = m.bitfield.unwrap();
            let pos = u64::from(bf.position);
            let len = u64::from(bf.length);
            if pos > bit_cursor {
                let gap = pos - bit_cursor;
                let id = *pad_id;
                *pad_id += 1;
                writeln!(out, "{pad}{storage_type} _bitpad_{id} : {gap};").unwrap();
            }
            let name = unique_ident(&m.name, used_names, pad_id);
            let comment = if self.opts.include_offsets {
                format!(" /* 0x{offset:x} bit {pos}..{} */", pos + len)
            } else {
                String::new()
            };
            let bf_type = self.bitfield_c_type(bf.underlying_type, storage_size);
            writeln!(out, "{pad}{bf_type} {name} : {len};{comment}").unwrap();
            bit_cursor = bit_cursor.max(pos + len);
        }
        if bit_cursor < total_bits && total_bits <= 64 {
            let rem = total_bits - bit_cursor;
            let id = *pad_id;
            *pad_id += 1;
            writeln!(out, "{pad}{storage_type} _bitpad_{id} : {rem};").unwrap();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_single_member(
        &mut self,
        out: &mut String,
        m: &MemberItem,
        indent: usize,
        used_names: &mut HashSet<String>,
        active_inline: &mut HashSet<TypeIndex>,
        pad_id: &mut usize,
        show_offset: bool,
    ) -> Result<()> {
        let pad = "    ".repeat(indent);
        let comment = if show_offset {
            self.offset_comment(m.offset)
        } else {
            String::new()
        };

        // Check for anonymous nested struct/union that must be inlined
        let unwrapped = self.unwrap_modifiers(m.field_type);
        if let Ok(item) = self.finder.find(unwrapped) {
            match item.parse() {
                Ok(TypeData::Class(c))
                    if is_anonymous_name(&c.name.to_string())
                        && active_inline.insert(unwrapped) =>
                {
                    let members = self.collect_members(c.fields)?;
                    writeln!(out, "{pad}struct {{{comment}").unwrap();
                    self.emit_struct_members(
                        out,
                        &members,
                        0,
                        c.size,
                        indent + 1,
                        active_inline,
                        pad_id,
                    )?;
                    active_inline.remove(&unwrapped);
                    if is_anonymous_name(&m.name) || m.name.is_empty() {
                        writeln!(out, "{pad}}};").unwrap();
                    } else {
                        let name = unique_ident(&m.name, used_names, pad_id);
                        writeln!(out, "{pad}}} {name};").unwrap();
                    }
                    return Ok(());
                }
                Ok(TypeData::Union(u))
                    if is_anonymous_name(&u.name.to_string())
                        && active_inline.insert(unwrapped) =>
                {
                    let members = self.collect_members(Some(u.fields))?;
                    writeln!(out, "{pad}union {{{comment}").unwrap();
                    self.emit_union_members(
                        out,
                        &members,
                        u.size,
                        indent + 1,
                        active_inline,
                        pad_id,
                    )?;
                    active_inline.remove(&unwrapped);
                    if is_anonymous_name(&m.name) || m.name.is_empty() {
                        writeln!(out, "{pad}}};").unwrap();
                    } else {
                        let name = unique_ident(&m.name, used_names, pad_id);
                        writeln!(out, "{pad}}} {name};").unwrap();
                    }
                    return Ok(());
                }
                _ => {}
            }
        }

        let name = unique_ident(&m.name, used_names, pad_id);
        let decl = self.format_declarator(m.field_type, &name);
        writeln!(out, "{pad}{decl};{comment}").unwrap();
        Ok(())
    }

    fn unwrap_modifiers(&self, mut idx: TypeIndex) -> TypeIndex {
        let mut seen = HashSet::new();
        while seen.insert(idx) {
            let Ok(item) = self.finder.find(idx) else {
                break;
            };
            if let Ok(TypeData::Modifier(m)) = item.parse() {
                idx = self.canonicalize(m.underlying_type);
            } else {
                break;
            }
        }
        idx
    }

    fn format_declarator(&mut self, raw_idx: TypeIndex, inner_name: &str) -> String {
        let (base, decl) = self.build_type_and_decl(raw_idx, inner_name.to_string(), false);
        if decl.is_empty() {
            base
        } else {
            format!("{base} {decl}")
        }
    }

    fn build_type_and_decl(
        &mut self,
        raw_idx: TypeIndex,
        inner: String,
        parent_is_ptr: bool,
    ) -> (String, String) {
        let idx = self.canonicalize(raw_idx);
        let Ok(item) = self.finder.find(idx) else {
            return ("void".to_string(), inner);
        };
        let Ok(data) = item.parse() else {
            return ("void".to_string(), inner);
        };

        match data {
            TypeData::Modifier(m) => {
                let mut quals = Vec::new();
                if m.constant {
                    quals.push("const");
                }
                if m.volatile {
                    quals.push("volatile");
                }
                let (base, decl) =
                    self.build_type_and_decl(m.underlying_type, inner, parent_is_ptr);
                if quals.is_empty() {
                    (base, decl)
                } else {
                    (format!("{} {base}", quals.join(" ")), decl)
                }
            }
            TypeData::Pointer(ptr) => {
                if ptr.attributes.pointer_to_member() {
                    return ("void".to_string(), format!("*{inner}"));
                }
                let mut ptr_tok = String::from("*");
                if ptr.attributes.is_const() {
                    ptr_tok.push_str("const ");
                }
                if ptr.attributes.is_volatile() {
                    ptr_tok.push_str("volatile ");
                }
                let new_inner = format!("{ptr_tok}{inner}");
                self.build_type_and_decl(ptr.underlying_type, new_inner, true)
            }
            TypeData::Array(arr) => {
                let elem_size = self.type_size(arr.element_type);
                let mut suffix = String::new();
                if arr.dimensions.is_empty() {
                    suffix.push_str("[0]");
                } else if arr.dimensions.len() == 1 {
                    let count = if elem_size > 0 {
                        u64::from(arr.dimensions[0]) / elem_size
                    } else {
                        0
                    };
                    suffix.push_str(&format!("[{count}]"));
                } else {
                    // Multi-dimensional PDB byte sizes (outer-to-inner or inner-to-outer)
                    for w in arr.dimensions.windows(2) {
                        let count = if w[1] > 0 {
                            u64::from(w[0]) / u64::from(w[1])
                        } else {
                            0
                        };
                        suffix.push_str(&format!("[{count}]"));
                    }
                    let last = *arr.dimensions.last().unwrap();
                    let count = if elem_size > 0 {
                        u64::from(last) / elem_size
                    } else {
                        0
                    };
                    suffix.push_str(&format!("[{count}]"));
                }
                let wrapped = if parent_is_ptr {
                    format!("({inner}){suffix}")
                } else {
                    format!("{inner}{suffix}")
                };
                self.build_type_and_decl(arr.element_type, wrapped, false)
            }
            TypeData::Procedure(proc_ty) => {
                let fn_inner = if inner.is_empty() {
                    String::new()
                } else {
                    format!("({inner})")
                };
                let args = self.format_arg_list(proc_ty.argument_list);
                let combined = format!("{fn_inner}({args})");
                if let Some(ret) = proc_ty.return_type {
                    self.build_type_and_decl(ret, combined, false)
                } else {
                    ("void".to_string(), combined)
                }
            }
            TypeData::Primitive(p) => (primitive_to_c(p).to_string(), inner),
            TypeData::Class(c) => {
                let name = c.name.to_string();
                let safe = if is_anonymous_name(&name) {
                    "void".to_string()
                } else {
                    format!("struct {}", sanitize_ident(&name))
                };
                (safe, inner)
            }
            TypeData::Union(u) => {
                let name = u.name.to_string();
                let safe = if is_anonymous_name(&name) {
                    "void".to_string()
                } else {
                    format!("union {}", sanitize_ident(&name))
                };
                (safe, inner)
            }
            TypeData::Enumeration(e) => {
                let name = sanitize_ident(&e.name.to_string());
                let size = self.type_size(e.underlying_type);
                let base = if size == 4 {
                    format!("enum {name}")
                } else {
                    name
                };
                (base, inner)
            }
            _ => ("void".to_string(), inner),
        }
    }

    fn format_arg_list(&mut self, arg_list_idx: TypeIndex) -> String {
        if arg_list_idx == TypeIndex(0) {
            return "void".to_string();
        }
        let Ok(item) = self.finder.find(arg_list_idx) else {
            return "void".to_string();
        };
        let Ok(TypeData::ArgumentList(list)) = item.parse() else {
            return "void".to_string();
        };
        if list.arguments.is_empty() {
            return "void".to_string();
        }
        let count = list.arguments.len();
        let mut parts = Vec::with_capacity(count);
        for (i, arg) in list.arguments.into_iter().enumerate() {
            // A trailing TypeIndex(0) (T_NOTYPE) marks a variadic function
            if i + 1 == count && arg == TypeIndex(0) {
                parts.push("...".to_string());
            } else {
                parts.push(self.format_declarator(arg, ""));
            }
        }
        parts.join(", ")
    }

    fn base_type_str(&mut self, idx: TypeIndex) -> String {
        self.format_declarator(idx, "")
    }

    fn bitfield_c_type(&self, raw_idx: TypeIndex, storage_size: u64) -> &'static str {
        let idx = self.canonicalize(raw_idx);
        if let Ok(item) = self.finder.find(idx)
            && let Ok(TypeData::Primitive(p)) = item.parse()
        {
            return match p.kind {
                PrimitiveKind::I8 | PrimitiveKind::Char | PrimitiveKind::RChar => "signed char",
                PrimitiveKind::I16 | PrimitiveKind::Short => "short",
                PrimitiveKind::I32 | PrimitiveKind::Long => "int",
                PrimitiveKind::I64 | PrimitiveKind::Quad => "__int64",
                _ => unsigned_int_for_size(storage_size),
            };
        }
        unsigned_int_for_size(storage_size)
    }

    fn offset_comment(&self, offset: u64) -> String {
        if self.opts.include_offsets {
            format!(" /* 0x{offset:04x} */")
        } else {
            String::new()
        }
    }
}

fn bitfields_non_overlapping(group: &[MemberItem]) -> bool {
    let mut spans: Vec<(u8, u8)> = group
        .iter()
        .filter_map(|m| m.bitfield.map(|b| (b.position, b.position.saturating_add(b.length))))
        .collect();
    spans.sort_unstable();
    spans.windows(2).all(|w| w[1].0 >= w[0].1)
}

fn partition_into_lanes(group: &[MemberItem]) -> Vec<Vec<MemberItem>> {
    struct Lane {
        byte_end: u64,
        /// Active bitfield storage unit if the lane's last member(s) are bitfields:
        /// (offset, storage_size, occupied_bit_mask)
        active_bf: Option<(u64, u64, u128)>,
        items: Vec<MemberItem>,
    }

    let mut lanes: Vec<Lane> = Vec::new();
    for m in group {
        let end = m.offset.saturating_add(m.size);
        let mut placed = false;

        if let Some(bf) = m.bitfield {
            let bit_mask = bit_range_mask(bf.position, bf.length);
            // First try to pack into an existing lane sharing the same (offset, storage_size)
            // with NO bit overlap.
            for lane in &mut lanes {
                if let Some((bf_off, bf_sz, used_mask)) = lane.active_bf
                    && bf_off == m.offset
                    && bf_sz == bf.storage_size
                    && (used_mask & bit_mask) == 0
                {
                    lane.active_bf = Some((bf_off, bf_sz, used_mask | bit_mask));
                    lane.byte_end = lane.byte_end.max(m.offset.saturating_add(bf.storage_size));
                    lane.items.push(m.clone());
                    placed = true;
                    break;
                }
            }
            if !placed {
                // Otherwise place in any lane that ends at or before this member's byte offset.
                for lane in &mut lanes {
                    if m.offset >= lane.byte_end {
                        lane.active_bf = Some((m.offset, bf.storage_size, bit_mask));
                        lane.byte_end = m.offset.saturating_add(bf.storage_size);
                        lane.items.push(m.clone());
                        placed = true;
                        break;
                    }
                }
            }
            if !placed {
                lanes.push(Lane {
                    byte_end: m.offset.saturating_add(bf.storage_size),
                    active_bf: Some((m.offset, bf.storage_size, bit_mask)),
                    items: vec![m.clone()],
                });
            }
        } else {
            for lane in &mut lanes {
                if m.offset >= lane.byte_end {
                    lane.active_bf = None;
                    lane.byte_end = end;
                    lane.items.push(m.clone());
                    placed = true;
                    break;
                }
            }
            if !placed {
                lanes.push(Lane {
                    byte_end: end,
                    active_bf: None,
                    items: vec![m.clone()],
                });
            }
        }
    }
    lanes.into_iter().map(|l| l.items).collect()
}

fn bit_range_mask(pos: u8, len: u8) -> u128 {
    if len == 0 {
        return 0;
    }
    let width = u32::from(len).min(128);
    let shift = u32::from(pos).min(127);
    let ones = if width == 128 {
        u128::MAX
    } else {
        (1u128 << width) - 1
    };
    ones.checked_shl(shift).unwrap_or(0)
}

fn primitive_size(p: PrimitiveType, arch: Arch) -> u64 {
    if let Some(ind) = p.indirection {
        return match ind {
            Indirection::Near32 | Indirection::Far32 => 4,
            Indirection::Near64 => 8,
            Indirection::Near16 | Indirection::Far16 => 2,
            _ => arch.pointer_size(),
        };
    }
    match p.kind {
        PrimitiveKind::Void | PrimitiveKind::NoType => 0,
        PrimitiveKind::I8
        | PrimitiveKind::U8
        | PrimitiveKind::Char
        | PrimitiveKind::RChar
        | PrimitiveKind::UChar
        | PrimitiveKind::Bool8 => 1,
        PrimitiveKind::I16
        | PrimitiveKind::U16
        | PrimitiveKind::Short
        | PrimitiveKind::UShort
        | PrimitiveKind::WChar
        | PrimitiveKind::RChar16
        | PrimitiveKind::Bool16 => 2,
        PrimitiveKind::I32
        | PrimitiveKind::U32
        | PrimitiveKind::Long
        | PrimitiveKind::ULong
        | PrimitiveKind::F32
        | PrimitiveKind::HRESULT
        | PrimitiveKind::RChar32
        | PrimitiveKind::Bool32 => 4,
        PrimitiveKind::I64
        | PrimitiveKind::U64
        | PrimitiveKind::Quad
        | PrimitiveKind::UQuad
        | PrimitiveKind::F64
        | PrimitiveKind::Bool64 => 8,
        PrimitiveKind::Octa
        | PrimitiveKind::UOcta
        | PrimitiveKind::I128
        | PrimitiveKind::U128 => 16,
        _ => arch.pointer_size(),
    }
}

fn primitive_to_c(p: PrimitiveType) -> &'static str {
    if p.indirection.is_some() {
        return match p.kind {
            PrimitiveKind::Void | PrimitiveKind::NoType => "void*",
            PrimitiveKind::Char | PrimitiveKind::RChar => "char*",
            PrimitiveKind::UChar | PrimitiveKind::U8 => "unsigned char*",
            PrimitiveKind::I8 => "signed char*",
            PrimitiveKind::WChar | PrimitiveKind::U16 | PrimitiveKind::UShort => "unsigned short*",
            PrimitiveKind::I16 | PrimitiveKind::Short => "short*",
            PrimitiveKind::U32 | PrimitiveKind::ULong => "unsigned int*",
            PrimitiveKind::I32 | PrimitiveKind::Long | PrimitiveKind::HRESULT => "int*",
            PrimitiveKind::U64 | PrimitiveKind::UQuad => "unsigned __int64*",
            PrimitiveKind::I64 | PrimitiveKind::Quad => "__int64*",
            PrimitiveKind::F32 => "float*",
            PrimitiveKind::F64 => "double*",
            _ => "void*",
        };
    }
    match p.kind {
        PrimitiveKind::Void | PrimitiveKind::NoType => "void",
        PrimitiveKind::Char | PrimitiveKind::RChar => "char",
        PrimitiveKind::I8 => "signed char",
        PrimitiveKind::U8 | PrimitiveKind::UChar | PrimitiveKind::Bool8 => "unsigned char",
        PrimitiveKind::I16 | PrimitiveKind::Short => "short",
        PrimitiveKind::U16
        | PrimitiveKind::UShort
        | PrimitiveKind::WChar
        | PrimitiveKind::RChar16
        | PrimitiveKind::Bool16 => "unsigned short",
        PrimitiveKind::I32 | PrimitiveKind::Long | PrimitiveKind::HRESULT => "int",
        PrimitiveKind::U32 | PrimitiveKind::ULong | PrimitiveKind::RChar32 | PrimitiveKind::Bool32 => {
            "unsigned int"
        }
        PrimitiveKind::I64 | PrimitiveKind::Quad => "__int64",
        PrimitiveKind::U64 | PrimitiveKind::UQuad | PrimitiveKind::Bool64 => "unsigned __int64",
        PrimitiveKind::F32 => "float",
        PrimitiveKind::F64 => "double",
        PrimitiveKind::Octa
        | PrimitiveKind::UOcta
        | PrimitiveKind::I128
        | PrimitiveKind::U128 => "struct _QUICKHEADER_UINT128",
        _ => "void",
    }
}

fn unsigned_int_for_size(size: u64) -> &'static str {
    match size {
        1 => "unsigned char",
        2 => "unsigned short",
        4 => "unsigned int",
        8 => "unsigned __int64",
        _ => "unsigned int",
    }
}

fn is_anonymous_name(name: &str) -> bool {
    name.is_empty()
        || name.contains("<anonymous")
        || name.contains("<unnamed")
        || name.contains("__unnamed")
        || name == "__"
}

fn sanitize_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        return "_unnamed".to_string();
    }
    if out.as_bytes()[0].is_ascii_digit() {
        out.insert(0, '_');
    }
    if is_c_keyword(&out) {
        out.push('_');
    }
    out
}

fn unique_ident(raw: &str, used: &mut HashSet<String>, pad_id: &mut usize) -> String {
    let base = if raw.is_empty() || is_anonymous_name(raw) {
        let id = *pad_id;
        *pad_id += 1;
        format!("_anon_{id}")
    } else {
        sanitize_ident(raw)
    };
    if used.insert(base.clone()) {
        return base;
    }
    let mut n = 1usize;
    loop {
        let cand = format!("{base}_{n}");
        if used.insert(cand.clone()) {
            return cand;
        }
        n += 1;
    }
}

fn is_c_keyword(s: &str) -> bool {
    matches!(
        s,
        "auto"
            | "break"
            | "case"
            | "char"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extern"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "inline"
            | "int"
            | "long"
            | "register"
            | "restrict"
            | "return"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "struct"
            | "switch"
            | "typedef"
            | "union"
            | "unsigned"
            | "void"
            | "volatile"
            | "while"
    )
}

fn format_variant(v: Variant) -> String {
    match v {
        Variant::U8(x) => x.to_string(),
        Variant::U16(x) => x.to_string(),
        Variant::U32(x) => format!("0x{x:x}"),
        Variant::U64(x) => format!("0x{x:x}ULL"),
        Variant::I8(x) => x.to_string(),
        Variant::I16(x) => x.to_string(),
        Variant::I32(x) => x.to_string(),
        Variant::I64(x) => format!("{x}LL"),
    }
}

#[allow(dead_code)]
fn _assert_field_attributes(_: FieldAttributes) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_idents_handles_keywords_and_cpp() {
        assert_eq!(sanitize_ident("_EPROCESS"), "_EPROCESS");
        assert_eq!(sanitize_ident("default"), "default_");
        assert_eq!(sanitize_ident("restrict"), "restrict_");
        assert_eq!(sanitize_ident("std::vector<int>"), "std__vector_int_");
        assert_eq!(sanitize_ident("123abc"), "_123abc");
    }

    #[test]
    fn anonymous_names_detected() {
        assert!(is_anonymous_name(""));
        assert!(is_anonymous_name("<anonymous-tag>"));
        assert!(is_anonymous_name("_EPROCESS::<unnamed-tag>"));
        assert!(is_anonymous_name("__unnamed"));
        assert!(!is_anonymous_name("_LIST_ENTRY"));
    }

    #[test]
    fn lane_partitioning_separates_overlapping_fields() {
        let g = vec![
            MemberItem {
                offset: 0,
                name: "All".into(),
                field_type: TypeIndex(0),
                size: 4,
                align: 4,
                bitfield: None,
            },
            MemberItem {
                offset: 0,
                name: "Low".into(),
                field_type: TypeIndex(0),
                size: 2,
                align: 2,
                bitfield: None,
            },
            MemberItem {
                offset: 2,
                name: "High".into(),
                field_type: TypeIndex(0),
                size: 2,
                align: 2,
                bitfield: None,
            },
        ];
        let lanes = partition_into_lanes(&g);
        assert_eq!(lanes.len(), 2);
        assert_eq!(lanes[0].len(), 1);
        assert_eq!(lanes[0][0].name, "All");
        assert_eq!(lanes[1].len(), 2);
        assert_eq!(lanes[1][0].name, "Low");
        assert_eq!(lanes[1][1].name, "High");
    }

    #[test]
    fn lane_partitioning_separates_overlapping_bitfields() {
        let bf = |pos: u8, len: u8| {
            Some(BitfieldInfo {
                underlying_type: TypeIndex(0),
                length: len,
                position: pos,
                storage_size: 1,
            })
        };
        let g = vec![
            MemberItem {
                offset: 1,
                name: "Absolute".into(),
                field_type: TypeIndex(0),
                size: 1,
                align: 1,
                bitfield: bf(0, 1),
            },
            MemberItem {
                offset: 1,
                name: "Abandoned".into(),
                field_type: TypeIndex(0),
                size: 1,
                align: 1,
                bitfield: bf(0, 1),
            },
            MemberItem {
                offset: 1,
                name: "Wake".into(),
                field_type: TypeIndex(0),
                size: 1,
                align: 1,
                bitfield: bf(1, 1),
            },
        ];
        assert!(!bitfields_non_overlapping(&g));
        let lanes = partition_into_lanes(&g);
        assert_eq!(lanes.len(), 2);
        assert!(bitfields_non_overlapping(&lanes[0]));
        assert!(bitfields_non_overlapping(&lanes[1]));
    }
}
