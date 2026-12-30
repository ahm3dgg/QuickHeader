use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

struct IcoEntry {
    dir_prefix: [u8; 12],
    data: Vec<u8>,
}

fn main() {
    println!("cargo:rerun-if-changed=assets/quickhdr.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let ico_path = Path::new("assets/quickhdr.ico");
    let ico_bytes = match fs::read(ico_path) {
        Ok(b) => b,
        Err(err) => {
            println!("cargo:warning=could not read {}: {err}", ico_path.display());
            return;
        }
    };

    let entries = match parse_ico(&ico_bytes) {
        Ok(e) => e,
        Err(msg) => {
            println!("cargo:warning=invalid {}: {msg}", ico_path.display());
            return;
        }
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();

    let artifact = if target_env == "msvc" {
        let res_path = out_dir.join("quickhdr.res");
        let res_bytes = build_res_file(&entries);
        fs::write(&res_path, res_bytes).expect("failed to write quickhdr.res");
        res_path
    } else {
        let Some(obj_bytes) = build_coff_rsrc_obj(&entries, &target_arch) else {
            println!(
                "cargo:warning=unsupported Windows target arch '{target_arch}' for icon embedding"
            );
            return;
        };
        let obj_path = out_dir.join("quickhdr_icon.o");
        fs::write(&obj_path, obj_bytes).expect("failed to write quickhdr_icon.o");
        obj_path
    };

    println!("cargo:rustc-link-arg-bins={}", artifact.display());
}

fn parse_ico(bytes: &[u8]) -> Result<Vec<IcoEntry>, &'static str> {
    if bytes.len() < 6 {
        return Err("file too short");
    }
    let reserved = u16::from_le_bytes([bytes[0], bytes[1]]);
    let ico_type = u16::from_le_bytes([bytes[2], bytes[3]]);
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 {
        return Err("not a valid ICO header");
    }
    let dir_end = 6 + count * 16;
    if bytes.len() < dir_end {
        return Err("truncated ICO directory");
    }

    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let off = 6 + i * 16;
        let mut dir_prefix = [0u8; 12];
        dir_prefix.copy_from_slice(&bytes[off..off + 12]);
        let size = u32::from_le_bytes([
            bytes[off + 8],
            bytes[off + 9],
            bytes[off + 10],
            bytes[off + 11],
        ]) as usize;
        let data_off = u32::from_le_bytes([
            bytes[off + 12],
            bytes[off + 13],
            bytes[off + 14],
            bytes[off + 15],
        ]) as usize;
        let data_end = data_off.checked_add(size).ok_or("ICO entry overflow")?;
        if data_end > bytes.len() {
            return Err("truncated ICO image data");
        }
        entries.push(IcoEntry {
            dir_prefix,
            data: bytes[data_off..data_end].to_vec(),
        });
    }
    Ok(entries)
}

fn build_group_icon_data(entries: &[IcoEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + entries.len() * 14);
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = icon
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (i, entry) in entries.iter().enumerate() {
        out.extend_from_slice(&entry.dir_prefix);
        out.extend_from_slice(&((i + 1) as u16).to_le_bytes()); // RT_ICON id
    }
    out
}

/// Builds a standard 32-bit Windows `.res` file in pure Rust (no `rc.exe` / Windows SDK required).
fn build_res_file(entries: &[IcoEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    // Mandatory 32-byte null sentinel resource header
    push_res_entry(&mut out, 0, 0, 0, 0, &[]);

    for (i, entry) in entries.iter().enumerate() {
        push_res_entry(&mut out, RT_ICON, (i + 1) as u16, 0x0030, 0x0000, &entry.data);
    }

    let group = build_group_icon_data(entries);
    push_res_entry(&mut out, RT_GROUP_ICON, 1, 0x0030, 0x0000, &group);
    out
}

fn push_res_entry(
    out: &mut Vec<u8>,
    res_type: u16,
    res_id: u16,
    memory_flags: u16,
    language_id: u16,
    data: &[u8],
) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // TYPE ordinal flag
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // NAME ordinal flag
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&memory_flags.to_le_bytes());
    out.extend_from_slice(&language_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

/// Builds a minimal COFF object file containing a `.rsrc` section with `RT_ICON` and
/// `RT_GROUP_ICON` resources plus RVA relocations for GNU/MinGW and cross-compilers.
fn build_coff_rsrc_obj(entries: &[IcoEntry], target_arch: &str) -> Option<Vec<u8>> {
    let (machine, reloc_type): (u16, u16) = match target_arch {
        "x86_64" => (0x8664, 0x0003),  // IMAGE_REL_AMD64_ADDR32NB
        "x86" => (0x014c, 0x0007),     // IMAGE_REL_I386_DIR32NB
        "aarch64" => (0xaa64, 0x0002), // IMAGE_REL_ARM64_ADDR32NB
        _ => return None,
    };

    let n = entries.len();
    let group_data = build_group_icon_data(entries);
    let total_leaves = n + 1;

    // Resource directory layout inside `.rsrc`:
    //   Root dir:            16 + 2 * 8 = 32 bytes (types: RT_ICON=3, RT_GROUP_ICON=14)
    //   RT_ICON name dir:    16 + n * 8
    //   RT_GROUP_ICON dir:   16 + 1 * 8 = 24 bytes
    //   Language dirs:       total_leaves * (16 + 8) bytes
    //   Data entries:        total_leaves * 16 bytes
    //   Raw resource data:   each padded to 8 bytes
    let root_off = 0usize;
    let icon_names_off = root_off + 16 + 2 * 8;
    let group_names_off = icon_names_off + 16 + n * 8;
    let lang_dirs_off = group_names_off + 16 + 8;
    let data_entries_off = lang_dirs_off + total_leaves * 24;
    let raw_data_off = data_entries_off + total_leaves * 16;

    let mut rsrc = vec![0u8; raw_data_off];
    let mut relocs: Vec<(u32, u32, u16)> = Vec::with_capacity(total_leaves);

    let write_u16 = |buf: &mut [u8], off: usize, v: u16| {
        buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
    };
    let write_u32 = |buf: &mut [u8], off: usize, v: u32| {
        buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    };
    let write_dir_hdr = |buf: &mut [u8], off: usize, id_entries: u16| {
        write_u16(buf, off + 14, id_entries);
    };
    let write_dir_entry = |buf: &mut [u8], off: usize, id: u32, target: u32, is_subdir: bool| {
        write_u32(buf, off, id);
        let val = if is_subdir {
            0x8000_0000 | target
        } else {
            target
        };
        write_u32(buf, off + 4, val);
    };

    // Root directory (sorted by ID: RT_ICON=3, RT_GROUP_ICON=14)
    write_dir_hdr(&mut rsrc, root_off, 2);
    write_dir_entry(&mut rsrc, root_off + 16, RT_ICON as u32, icon_names_off as u32, true);
    write_dir_entry(
        &mut rsrc,
        root_off + 24,
        RT_GROUP_ICON as u32,
        group_names_off as u32,
        true,
    );

    // RT_ICON name directory
    write_dir_hdr(&mut rsrc, icon_names_off, n as u16);
    for i in 0..n {
        let lang_off = lang_dirs_off + i * 24;
        write_dir_entry(&mut rsrc, icon_names_off + 16 + i * 8, (i + 1) as u32, lang_off as u32, true);
    }

    // RT_GROUP_ICON name directory
    write_dir_hdr(&mut rsrc, group_names_off, 1);
    let group_lang_off = lang_dirs_off + n * 24;
    write_dir_entry(&mut rsrc, group_names_off + 16, 1, group_lang_off as u32, true);

    // Language directories + data entries + payload data
    let mut payloads: Vec<&[u8]> = entries.iter().map(|e| e.data.as_slice()).collect();
    payloads.push(&group_data);

    for (leaf_idx, payload) in payloads.into_iter().enumerate() {
        let lang_off = lang_dirs_off + leaf_idx * 24;
        let de_off = data_entries_off + leaf_idx * 16;
        write_dir_hdr(&mut rsrc, lang_off, 1);
        write_dir_entry(&mut rsrc, lang_off + 16, 0x0000, de_off as u32, false);

        let payload_rva_in_sec = rsrc.len() as u32;
        rsrc.extend_from_slice(payload);
        while rsrc.len() % 8 != 0 {
            rsrc.push(0);
        }

        // IMAGE_RESOURCE_DATA_ENTRY: OffsetToData (relocated via symbol 0 = .rsrc start), Size, CodePage, Reserved
        write_u32(&mut rsrc, de_off, payload_rva_in_sec);
        write_u32(&mut rsrc, de_off + 4, payload.len() as u32);
        relocs.push((de_off as u32, 0, reloc_type));
    }

    // Assemble COFF object:
    //   20-byte file header + 40-byte section header + rsrc bytes + relocs + 1 symbol + 4-byte string table
    let header_size = 20u32;
    let sec_hdr_size = 40u32;
    let raw_ptr = header_size + sec_hdr_size;
    let reloc_ptr = raw_ptr + rsrc.len() as u32;
    let sym_ptr = reloc_ptr + (relocs.len() as u32) * 10;

    let mut obj = Vec::with_capacity(sym_ptr as usize + 18 + 4);
    // COFF file header
    obj.extend_from_slice(&machine.to_le_bytes());
    obj.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    obj.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    obj.extend_from_slice(&sym_ptr.to_le_bytes()); // PointerToSymbolTable
    obj.extend_from_slice(&1u32.to_le_bytes()); // NumberOfSymbols
    obj.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    obj.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // Section header: ".rsrc"
    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    obj.extend_from_slice(&(rsrc.len() as u32).to_le_bytes()); // SizeOfRawData
    obj.extend_from_slice(&raw_ptr.to_le_bytes()); // PointerToRawData
    obj.extend_from_slice(&reloc_ptr.to_le_bytes()); // PointerToRelocations
    obj.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    obj.extend_from_slice(&(relocs.len() as u16).to_le_bytes()); // NumberOfRelocations
    obj.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    obj.extend_from_slice(&0x4000_0040u32.to_le_bytes()); // IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ

    // Section data
    obj.extend_from_slice(&rsrc);

    // Relocations
    for (va, sym_idx, rtype) in relocs {
        obj.extend_from_slice(&va.to_le_bytes());
        obj.extend_from_slice(&sym_idx.to_le_bytes());
        obj.extend_from_slice(&rtype.to_le_bytes());
    }

    // Symbol 0: section symbol ".rsrc" (static, section 1)
    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes()); // Value
    obj.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber (1-based)
    obj.extend_from_slice(&0u16.to_le_bytes()); // Type
    obj.push(3); // IMAGE_SYM_CLASS_STATIC
    obj.push(0); // NumberOfAuxSymbols

    // Empty string table (length = 4)
    obj.extend_from_slice(&4u32.to_le_bytes());

    Some(obj)
}
