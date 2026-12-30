use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::fmt;
use std::fs;
use std::io::{BufReader, Read};
use std::path::Path;

use crate::cache;

const WINBINDEX_BASE: &str = "https://winbindex.m417z.com/data/by_filename_compressed";
const IDX_MAGIC: &[u8; 8] = b"QKHDR001";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X64,
    X86,
    Arm64,
}

impl Arch {
    pub fn machine_type(self) -> u16 {
        match self {
            Arch::X64 => 0x8664,   // 34404
            Arch::X86 => 0x014c,   // 332
            Arch::Arm64 => 0xaa64, // 43620
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Arch::X64 => "x64",
            Arch::X86 => "x86",
            Arch::Arm64 => "arm64",
        }
    }

    pub fn pointer_size(self) -> u64 {
        match self {
            Arch::X64 | Arch::Arm64 => 8,
            Arch::X86 => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub ubr: u32,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}.{}", self.major, self.minor, self.build, self.ubr)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildQuery {
    pub major: Option<u32>,
    pub minor: Option<u32>,
    pub build: u32,
    pub ubr: Option<u32>,
}

impl BuildQuery {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        let parts: Vec<&str> = trimmed.split('.').collect();
        let nums: Vec<u32> = parts
            .iter()
            .map(|p| {
                p.parse::<u32>()
                    .with_context(|| format!("invalid build number component '{p}' in '{raw}'"))
            })
            .collect::<Result<_>>()?;

        match nums.as_slice() {
            [build] => Ok(Self {
                major: None,
                minor: None,
                build: *build,
                ubr: None,
            }),
            [build, ubr] => Ok(Self {
                major: None,
                minor: None,
                build: *build,
                ubr: Some(*ubr),
            }),
            [major, minor, build] => Ok(Self {
                major: Some(*major),
                minor: Some(*minor),
                build: *build,
                ubr: None,
            }),
            [major, minor, build, ubr] => Ok(Self {
                major: Some(*major),
                minor: Some(*minor),
                build: *build,
                ubr: Some(*ubr),
            }),
            _ => bail!(
                "invalid Windows build '{raw}'; expected formats like '26100', '22621.4169', or '10.0.19045.5131'"
            ),
        }
    }

    pub fn matches(self, version: Version) -> bool {
        if let Some(maj) = self.major
            && version.major != maj
        {
            return false;
        }
        if let Some(min) = self.minor
            && version.minor != min
        {
            return false;
        }
        if version.build != self.build {
            return false;
        }
        if let Some(ubr) = self.ubr
            && version.ubr != ubr
        {
            return false;
        }
        true
    }
}

pub fn parse_pe_version(raw: &str) -> Option<Version> {
    let head = raw.split_whitespace().next()?;
    let mut parts = head.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let build = parts.next()?.parse().ok()?;
    let ubr = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    Some(Version {
        major,
        minor,
        build,
        ubr,
    })
}

#[derive(Debug, Clone)]
pub struct ResolvedBinary {
    pub module: String,
    pub version: Version,
    pub timestamp: u32,
    pub virtual_size: u32,
    pub pdb_name: Option<String>,
    pub pdb_sig: Option<String>,
}

impl ResolvedBinary {
    pub fn symbol_server_pe_id(&self) -> String {
        format!("{:08X}{:x}", self.timestamp, self.virtual_size)
    }
}

#[derive(Debug, Clone)]
struct CompactEntry {
    machine_type: u16,
    version: Version,
    timestamp: u32,
    virtual_size: u32,
    pdb_name: Option<String>,
    pdb_sig: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WinbindexEntry {
    #[serde(rename = "fileInfo")]
    file_info: Option<WinbindexFileInfo>,
}

#[derive(Debug, Deserialize)]
struct WinbindexFileInfo {
    #[serde(rename = "machineType")]
    machine_type: Option<u32>,
    timestamp: Option<u32>,
    #[serde(rename = "virtualSize")]
    virtual_size: Option<u32>,
    version: Option<String>,
    pdb: Option<WinbindexPdbInfo>,
}

#[derive(Debug, Deserialize)]
struct WinbindexPdbInfo {
    #[serde(rename = "pdbFileName")]
    pdb_file_name: Option<String>,
    #[serde(rename = "pdbName")]
    pdb_name: Option<String>,
    #[serde(rename = "pdbSig")]
    pdb_sig: Option<String>,
    guid: Option<String>,
    age: Option<u32>,
}

/// Streaming serde wrapper that skips `HashMap` allocation and discards unused fields.
struct StreamingEntries(Vec<CompactEntry>);

impl<'de> Deserialize<'de> for StreamingEntries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct RootVisitor;

        impl<'de> Visitor<'de> for RootVisitor {
            type Value = StreamingEntries;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a Winbindex object mapping SHA-256 hashes to file entries")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut entries = Vec::with_capacity(512);
                while let Some(_key) = map.next_key::<IgnoredAny>()? {
                    let entry: WinbindexEntry = map.next_value()?;
                    let Some(info) = entry.file_info else {
                        continue;
                    };
                    let (Some(mt), Some(ver_str), Some(timestamp), Some(virtual_size)) = (
                        info.machine_type,
                        info.version.as_deref(),
                        info.timestamp,
                        info.virtual_size,
                    ) else {
                        continue;
                    };
                    let Ok(machine_type) = u16::try_from(mt) else {
                        continue;
                    };
                    let Some(version) = parse_pe_version(ver_str) else {
                        continue;
                    };
                    let (pdb_name, pdb_sig) = extract_winbindex_pdb(info.pdb);
                    entries.push(CompactEntry {
                        machine_type,
                        version,
                        timestamp,
                        virtual_size,
                        pdb_name,
                        pdb_sig,
                    });
                }
                Ok(StreamingEntries(entries))
            }
        }

        deserializer.deserialize_map(RootVisitor)
    }
}

pub fn resolve_from_winbindex(
    agent: &mut Option<ureq::Agent>,
    cache_dir: &Path,
    module: &str,
    query: BuildQuery,
    arch: Arch,
    use_cache: bool,
) -> Result<ResolvedBinary> {
    let lower = module.to_ascii_lowercase();
    let idx_path = cache::winbindex_fast_index_path(cache_dir, &lower);
    let gz_path = cache::winbindex_cache_path(cache_dir, &lower);

    // Fastest path: flat binary cache (sub-millisecond load, zero gzip/JSON)
    if use_cache
        && let Ok(bytes) = fs::read(&idx_path)
        && let Some(entries) = decode_compact_index(&bytes)
    {
        return pick_best_entry(&entries, &lower, query, arch);
    }

    // Second path: cached .json.gz -> stream-parse once and write .idx
    let entries = if use_cache && gz_path.is_file() {
        eprintln!(
            "[*] Indexing cached Winbindex metadata for {}...",
            lower
        );
        let file = fs::File::open(&gz_path)
            .with_context(|| format!("failed to open {}", gz_path.display()))?;
        let entries = parse_gzip_stream(BufReader::with_capacity(64 * 1024, file))
            .with_context(|| format!("failed to parse {}", gz_path.display()))?;
        let encoded = encode_compact_index(&entries);
        let _ = cache::atomic_write_bytes(&idx_path, &encoded);
        entries
    } else {
        let url = format!("{WINBINDEX_BASE}/{lower}.json.gz");
        eprintln!("[*] Fetching Winbindex index for {lower}...");
        let http = crate::symserver::get_or_init_agent(agent);
        let resp = http
            .get(&url)
            .header("User-Agent", "quickheader/0.1")
            .call()
            .with_context(|| format!("failed to fetch Winbindex index from {url}"))?;

        if use_cache {
            let reader = resp.into_body().into_reader();
            cache::atomic_write_reader(&gz_path, reader)?;
            let file = fs::File::open(&gz_path)
                .with_context(|| format!("failed to reopen {}", gz_path.display()))?;
            let entries = parse_gzip_stream(BufReader::with_capacity(64 * 1024, file))
                .with_context(|| format!("failed to parse {}", gz_path.display()))?;
            let encoded = encode_compact_index(&entries);
            let _ = cache::atomic_write_bytes(&idx_path, &encoded);
            entries
        } else {
            let reader = resp.into_body().into_reader();
            parse_gzip_stream(BufReader::with_capacity(64 * 1024, reader))
                .with_context(|| format!("failed to parse Winbindex index from {url}"))?
        }
    };

    pick_best_entry(&entries, &lower, query, arch)
}

fn parse_gzip_stream<R: Read>(reader: R) -> Result<Vec<CompactEntry>> {
    let decoder = GzDecoder::new(reader);
    let buffered = BufReader::with_capacity(64 * 1024, decoder);
    let parsed: StreamingEntries =
        serde_json::from_reader(buffered).context("failed to stream-parse Winbindex JSON")?;
    Ok(parsed.0)
}

fn encode_compact_index(entries: &[CompactEntry]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(12 + entries.len() * 32);
    buf.extend_from_slice(IDX_MAGIC);
    buf.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        buf.extend_from_slice(&e.machine_type.to_le_bytes());
        buf.extend_from_slice(&e.version.major.to_le_bytes());
        buf.extend_from_slice(&e.version.minor.to_le_bytes());
        buf.extend_from_slice(&e.version.build.to_le_bytes());
        buf.extend_from_slice(&e.version.ubr.to_le_bytes());
        buf.extend_from_slice(&e.timestamp.to_le_bytes());
        buf.extend_from_slice(&e.virtual_size.to_le_bytes());
        write_opt_str(&mut buf, e.pdb_name.as_deref());
        write_opt_str(&mut buf, e.pdb_sig.as_deref());
    }
    buf
}

fn write_opt_str(buf: &mut Vec<u8>, s: Option<&str>) {
    match s {
        Some(v) if v.len() <= u16::MAX as usize => {
            buf.extend_from_slice(&(v.len() as u16).to_le_bytes());
            buf.extend_from_slice(v.as_bytes());
        }
        _ => buf.extend_from_slice(&0u16.to_le_bytes()),
    }
}

fn decode_compact_index(data: &[u8]) -> Option<Vec<CompactEntry>> {
    if data.len() < 12 || &data[0..8] != IDX_MAGIC {
        return None;
    }
    let count = u32::from_le_bytes(data[8..12].try_into().ok()?) as usize;
    let mut pos = 12usize;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let machine_type = read_u16_le(data, &mut pos)?;
        let major = read_u32_le(data, &mut pos)?;
        let minor = read_u32_le(data, &mut pos)?;
        let build = read_u32_le(data, &mut pos)?;
        let ubr = read_u32_le(data, &mut pos)?;
        let timestamp = read_u32_le(data, &mut pos)?;
        let virtual_size = read_u32_le(data, &mut pos)?;
        let pdb_name = read_opt_str(data, &mut pos)?;
        let pdb_sig = read_opt_str(data, &mut pos)?;
        entries.push(CompactEntry {
            machine_type,
            version: Version {
                major,
                minor,
                build,
                ubr,
            },
            timestamp,
            virtual_size,
            pdb_name,
            pdb_sig,
        });
    }
    if pos != data.len() {
        return None;
    }
    Some(entries)
}

fn read_u16_le(data: &[u8], pos: &mut usize) -> Option<u16> {
    let end = pos.checked_add(2)?;
    let val = u16::from_le_bytes(data.get(*pos..end)?.try_into().ok()?);
    *pos = end;
    Some(val)
}

fn read_u32_le(data: &[u8], pos: &mut usize) -> Option<u32> {
    let end = pos.checked_add(4)?;
    let val = u32::from_le_bytes(data.get(*pos..end)?.try_into().ok()?);
    *pos = end;
    Some(val)
}

fn read_opt_str(data: &[u8], pos: &mut usize) -> Option<Option<String>> {
    let len = read_u16_le(data, pos)? as usize;
    if len == 0 {
        return Some(None);
    }
    let end = pos.checked_add(len)?;
    let s = std::str::from_utf8(data.get(*pos..end)?).ok()?.to_string();
    *pos = end;
    Some(Some(s))
}

#[cfg(test)]
pub fn resolve_binary(json: &str, module: &str, query: BuildQuery, arch: Arch) -> Result<ResolvedBinary> {
    let parsed: StreamingEntries =
        serde_json::from_str(json).context("failed to parse Winbindex JSON")?;
    pick_best_entry(&parsed.0, &module.to_ascii_lowercase(), query, arch)
}

fn pick_best_entry(
    entries: &[CompactEntry],
    module: &str,
    query: BuildQuery,
    arch: Arch,
) -> Result<ResolvedBinary> {
    let target_machine = arch.machine_type();
    let mut best: Option<&CompactEntry> = None;

    for e in entries {
        if e.machine_type != target_machine || !query.matches(e.version) {
            continue;
        }
        let replace = match best {
            None => true,
            Some(cur) => {
                let e_has_pdb = e.pdb_name.is_some() && e.pdb_sig.is_some();
                let c_has_pdb = cur.pdb_name.is_some() && cur.pdb_sig.is_some();
                (e.version, e_has_pdb, e.timestamp) > (cur.version, c_has_pdb, cur.timestamp)
            }
        };
        if replace {
            best = Some(e);
        }
    }

    if let Some(e) = best {
        return Ok(ResolvedBinary {
            module: module.to_string(),
            version: e.version,
            timestamp: e.timestamp,
            virtual_size: e.virtual_size,
            pdb_name: e.pdb_name.clone(),
            pdb_sig: e.pdb_sig.clone(),
        });
    }

    let mut nearby: Vec<u32> = entries
        .iter()
        .filter(|e| e.machine_type == target_machine && e.version.build.abs_diff(query.build) <= 2000)
        .map(|e| e.version.build)
        .collect();
    nearby.sort_unstable();
    nearby.dedup();
    nearby.truncate(12);
    let hint = if nearby.is_empty() {
        String::new()
    } else {
        format!(
            " Nearby builds in index: {}",
            nearby
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    bail!(
        "no matching {} binary found for build {} ({}).{}",
        module,
        format_query(query),
        arch.label(),
        hint
    );
}

fn extract_winbindex_pdb(pdb: Option<WinbindexPdbInfo>) -> (Option<String>, Option<String>) {
    let Some(pdb) = pdb else {
        return (None, None);
    };
    let name = pdb
        .pdb_file_name
        .or(pdb.pdb_name)
        .map(|s| basename(&s).to_string());
    let sig = if let Some(s) = pdb.pdb_sig {
        if !s.is_empty() { Some(s) } else { None }
    } else if let (Some(guid), Some(age)) = (pdb.guid, pdb.age) {
        let clean: String = guid
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect::<String>()
            .to_ascii_uppercase();
        if clean.len() == 32 {
            Some(format!("{clean}{age:X}"))
        } else {
            None
        }
    } else {
        None
    };
    (name, sig)
}

fn basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn format_query(q: BuildQuery) -> String {
    match (q.major, q.minor, q.ubr) {
        (Some(ma), Some(mi), Some(u)) => format!("{ma}.{mi}.{}.{u}", q.build),
        (Some(ma), Some(mi), None) => format!("{ma}.{mi}.{}", q.build),
        (None, None, Some(u)) => format!("{}.{u}", q.build),
        _ => q.build.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_build_queries() {
        let q1 = BuildQuery::parse("26100").unwrap();
        assert_eq!(q1.build, 26100);
        assert_eq!(q1.ubr, None);
        assert!(q1.matches(Version { major: 10, minor: 0, build: 26100, ubr: 1742 }));
        assert!(!q1.matches(Version { major: 10, minor: 0, build: 22621, ubr: 1742 }));

        let q2 = BuildQuery::parse("22621.4169").unwrap();
        assert!(q2.matches(Version { major: 10, minor: 0, build: 22621, ubr: 4169 }));
        assert!(!q2.matches(Version { major: 10, minor: 0, build: 22621, ubr: 1 }));

        let q3 = BuildQuery::parse("10.0.19045.5131").unwrap();
        assert!(q3.matches(Version { major: 10, minor: 0, build: 19045, ubr: 5131 }));
        assert!(!q3.matches(Version { major: 10, minor: 0, build: 19045, ubr: 5000 }));
    }

    #[test]
    fn parse_pe_version_strips_suffix() {
        let v = parse_pe_version("10.0.22621.1485 (WinBuild.160101.0800)").unwrap();
        assert_eq!(
            v,
            Version {
                major: 10,
                minor: 0,
                build: 22621,
                ubr: 1485
            }
        );
    }

    #[test]
    fn resolve_picks_latest_matching_ubr() {
        let json = r#"{
            "a": {
                "fileInfo": {
                    "machineType": 34404,
                    "timestamp": 100,
                    "virtualSize": 4096,
                    "version": "10.0.26100.1 (WinBuild.160101.0800)"
                },
                "windowsVersions": { "11-24H2": { "KB1": {} } }
            },
            "b": {
                "fileInfo": {
                    "machineType": 34404,
                    "timestamp": 200,
                    "virtualSize": 8192,
                    "version": "10.0.26100.1742 (WinBuild.160101.0800)"
                }
            },
            "c": {
                "fileInfo": {
                    "machineType": 332,
                    "timestamp": 300,
                    "virtualSize": 8192,
                    "version": "10.0.26100.9999 (WinBuild.160101.0800)"
                }
            }
        }"#;
        let q = BuildQuery::parse("26100").unwrap();
        let resolved = resolve_binary(json, "ntoskrnl.exe", q, Arch::X64).unwrap();
        assert_eq!(resolved.version.ubr, 1742);
        assert_eq!(resolved.symbol_server_pe_id(), "000000C82000");
    }

    #[test]
    fn compact_index_roundtrip() {
        let entries = vec![
            CompactEntry {
                machine_type: 0x8664,
                version: Version {
                    major: 10,
                    minor: 0,
                    build: 26100,
                    ubr: 1742,
                },
                timestamp: 0x3011_8B44,
                virtual_size: 0x1450_000,
                pdb_name: Some("ntkrnlmp.pdb".into()),
                pdb_sig: Some("21A72870B43DE2BD731DCBDAA3A5643F1".into()),
            },
            CompactEntry {
                machine_type: 0x014c,
                version: Version {
                    major: 10,
                    minor: 0,
                    build: 19045,
                    ubr: 5131,
                },
                timestamp: 1234,
                virtual_size: 5678,
                pdb_name: None,
                pdb_sig: None,
            },
        ];
        let encoded = encode_compact_index(&entries);
        let decoded = decode_compact_index(&encoded).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].pdb_name.as_deref(), Some("ntkrnlmp.pdb"));
        assert_eq!(decoded[0].version.ubr, 1742);
        assert_eq!(decoded[1].pdb_name, None);
        assert_eq!(decoded[1].machine_type, 0x014c);
    }
}
