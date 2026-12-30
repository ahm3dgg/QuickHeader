use anyhow::{Context, Result, bail};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::winbindex::Arch;

const IMAGE_DOS_SIGNATURE: u16 = 0x5A4D; // "MZ"
const IMAGE_NT_SIGNATURE: u32 = 0x0000_4550; // "PE\0\0"
const IMAGE_NT_OPTIONAL_HDR32_MAGIC: u16 = 0x010B;
const IMAGE_NT_OPTIONAL_HDR64_MAGIC: u16 = 0x020B;
const IMAGE_DIRECTORY_ENTRY_DEBUG: usize = 6;
const IMAGE_DEBUG_TYPE_CODEVIEW: u32 = 2;
const CV_SIGNATURE_RSDS: u32 = 0x5344_5352; // "RSDS"

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdbSignature {
    pub pdb_name: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPeInfo {
    pub signature: PdbSignature,
    pub arch: Option<Arch>,
    pub timestamp: u32,
    pub size_of_image: u32,
}

#[derive(Debug, Clone, Copy)]
struct SectionHeader {
    virtual_address: u32,
    virtual_size: u32,
    pointer_to_raw_data: u32,
    size_of_raw_data: u32,
}

#[derive(Debug, Clone)]
struct PeDebugInfo {
    machine: u16,
    timestamp: u32,
    size_of_image: u32,
    debug_rva: u32,
    debug_size: u32,
    sections: Vec<SectionHeader>,
}

/// Extracts CodeView RSDS PDB metadata and architecture from a local PE file using minimal
/// seek/read calls (typically a few KB total, regardless of binary size).
pub fn extract_info_from_file(path: &Path) -> Result<LocalPeInfo> {
    let mut file = File::open(path)
        .with_context(|| format!("failed to open PE file {}", path.display()))?;

    let mut dos = [0u8; 0x40];
    file.read_exact(&mut dos)
        .with_context(|| format!("failed to read DOS header from {}", path.display()))?;
    let e_lfanew = read_dos_lfanew(&dos)?;

    // Read COFF header (sig + IMAGE_FILE_HEADER = 24 bytes) to learn header span.
    file.seek(SeekFrom::Start(e_lfanew as u64))?;
    let mut nt_prefix = [0u8; 24];
    file.read_exact(&mut nt_prefix)
        .with_context(|| format!("failed to read NT header from {}", path.display()))?;
    if read_u32(&nt_prefix, 0)? != IMAGE_NT_SIGNATURE {
        bail!("invalid PE signature in {}", path.display());
    }
    let num_sections = usize::from(read_u16(&nt_prefix, 6)?);
    let size_of_opt = usize::from(read_u16(&nt_prefix, 20)?);
    let header_end = e_lfanew
        .checked_add(24 + size_of_opt + num_sections * 40)
        .context("PE header size overflow")?;

    let mut headers = vec![0u8; header_end];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut headers)
        .with_context(|| format!("failed to read PE headers from {}", path.display()))?;

    let info = parse_pe_debug_info(&headers)?;
    if info.debug_rva == 0 || info.debug_size == 0 {
        bail!("PE {} has no debug directory", path.display());
    }
    let debug_offset = rva_to_file_offset(&info.sections, info.debug_rva)
        .context("failed to map PE debug directory RVA to file offset")?;

    let mut debug_bytes = vec![0u8; info.debug_size as usize];
    file.seek(SeekFrom::Start(u64::from(debug_offset)))?;
    file.read_exact(&mut debug_bytes)
        .with_context(|| format!("failed to read debug directory from {}", path.display()))?;

    let (cv_offset, cv_size) = find_codeview_entry(&debug_bytes)?;
    if cv_offset == 0 || cv_size == 0 {
        bail!("PE CodeView debug entry has zero offset/size in {}", path.display());
    }

    let mut cv_bytes = vec![0u8; cv_size as usize];
    file.seek(SeekFrom::Start(u64::from(cv_offset)))?;
    file.read_exact(&mut cv_bytes)
        .with_context(|| format!("failed to read CodeView RSDS record from {}", path.display()))?;

    let signature = parse_rsds(&cv_bytes)?;
    let arch = match info.machine {
        0x8664 => Some(Arch::X64),
        0x014c => Some(Arch::X86),
        0xaa64 => Some(Arch::Arm64),
        _ => None,
    };

    Ok(LocalPeInfo {
        signature,
        arch,
        timestamp: info.timestamp,
        size_of_image: info.size_of_image,
    })
}

/// Fetches only the minimal byte ranges needed from a PE on the Microsoft Symbol Server
/// to extract its CodeView RSDS PDB filename, GUID, and age.
/// Falls back seamlessly if the server returns 200 OK instead of 206 Partial Content.
pub fn fetch_rsds_from_pe_url(agent: &ureq::Agent, url: &str) -> Result<PdbSignature> {
    let (header_bytes, is_full) = fetch_range(agent, url, 0, 4096)
        .with_context(|| format!("failed to fetch PE header from {url}"))?;

    if is_full {
        return extract_rsds_from_bytes(&header_bytes);
    }

    let min_headers = pe_size_of_headers(&header_bytes)?;
    let headers = if min_headers > header_bytes.len() {
        let (more, full) = fetch_range(agent, url, 0, min_headers as u64)?;
        if full {
            return extract_rsds_from_bytes(&more);
        }
        more
    } else {
        header_bytes
    };

    let info = parse_pe_debug_info(&headers)?;
    if info.debug_rva == 0 || info.debug_size == 0 {
        bail!("PE has no debug directory");
    }
    let debug_offset = rva_to_file_offset(&info.sections, info.debug_rva)
        .context("failed to map PE debug directory RVA to file offset")?;

    let (debug_bytes, _) = fetch_range(
        agent,
        url,
        u64::from(debug_offset),
        u64::from(info.debug_size),
    )
    .context("failed to fetch PE debug directory")?;

    let (cv_offset, cv_size) = find_codeview_entry(&debug_bytes)?;
    if cv_offset == 0 || cv_size == 0 {
        bail!("PE CodeView debug entry has zero offset/size");
    }

    let (cv_bytes, _) = fetch_range(agent, url, u64::from(cv_offset), u64::from(cv_size))
        .context("failed to fetch CodeView RSDS record")?;

    parse_rsds(&cv_bytes)
}

fn fetch_range(agent: &ureq::Agent, url: &str, start: u64, len: u64) -> Result<(Vec<u8>, bool)> {
    if len == 0 {
        return Ok((Vec::new(), false));
    }
    let end = start.saturating_add(len - 1);
    let range = format!("bytes={start}-{end}");
    let resp = agent
        .get(url)
        .header("User-Agent", "Microsoft-Symbol-Server/10.0.10011.16384")
        .header("Range", &range)
        .call()?;

    let status = resp.status().as_u16();
    let mut buf = Vec::new();
    let mut reader = resp.into_body().into_reader();
    reader.read_to_end(&mut buf)?;

    if status == 206 {
        Ok((buf, false))
    } else if status == 200 {
        Ok((buf, true))
    } else {
        bail!("unexpected HTTP status {status} fetching {url} ({range})");
    }
}

pub fn extract_rsds_from_bytes(data: &[u8]) -> Result<PdbSignature> {
    let info = parse_pe_debug_info(data)?;
    if info.debug_rva == 0 || info.debug_size == 0 {
        bail!("PE has no debug directory");
    }
    let debug_offset = rva_to_file_offset(&info.sections, info.debug_rva)
        .context("failed to map PE debug directory RVA to file offset")? as usize;
    let debug_end = debug_offset
        .checked_add(info.debug_size as usize)
        .context("debug directory overflow")?;
    let debug_bytes = data
        .get(debug_offset..debug_end)
        .context("PE debug directory out of bounds")?;

    let (cv_offset, cv_size) = find_codeview_entry(debug_bytes)?;
    let start = cv_offset as usize;
    let end = start
        .checked_add(cv_size as usize)
        .context("CodeView entry overflow")?;
    let cv_bytes = data
        .get(start..end)
        .context("CodeView RSDS entry out of bounds")?;
    parse_rsds(cv_bytes)
}

fn pe_size_of_headers(data: &[u8]) -> Result<usize> {
    let e_lfanew = read_dos_lfanew(data)?;
    let sig = read_u32(data, e_lfanew)?;
    if sig != IMAGE_NT_SIGNATURE {
        bail!("invalid PE signature");
    }
    let file_hdr = e_lfanew + 4;
    let num_sections = usize::from(read_u16(data, file_hdr + 2)?);
    let size_of_opt = usize::from(read_u16(data, file_hdr + 16)?);
    let section_table_end = file_hdr + 20 + size_of_opt + num_sections * 40;
    Ok(section_table_end)
}

fn parse_pe_debug_info(data: &[u8]) -> Result<PeDebugInfo> {
    let e_lfanew = read_dos_lfanew(data)?;
    let sig = read_u32(data, e_lfanew)?;
    if sig != IMAGE_NT_SIGNATURE {
        bail!("invalid PE signature");
    }
    let file_hdr = e_lfanew + 4;
    let machine = read_u16(data, file_hdr)?;
    let timestamp = read_u32(data, file_hdr + 4)?;
    let num_sections = usize::from(read_u16(data, file_hdr + 2)?);
    let size_of_opt = usize::from(read_u16(data, file_hdr + 16)?);
    let opt_hdr = file_hdr + 20;
    let magic = read_u16(data, opt_hdr)?;
    let size_of_image = read_u32(data, opt_hdr + 56)?;

    let (data_dir_off, num_rva_off) = match magic {
        IMAGE_NT_OPTIONAL_HDR32_MAGIC => (opt_hdr + 96, opt_hdr + 92),
        IMAGE_NT_OPTIONAL_HDR64_MAGIC => (opt_hdr + 112, opt_hdr + 108),
        other => bail!("unsupported PE optional header magic: {other:#x}"),
    };

    let num_dirs = read_u32(data, num_rva_off)? as usize;
    let (debug_rva, debug_size) = if num_dirs > IMAGE_DIRECTORY_ENTRY_DEBUG {
        let entry = data_dir_off + IMAGE_DIRECTORY_ENTRY_DEBUG * 8;
        (read_u32(data, entry)?, read_u32(data, entry + 4)?)
    } else {
        (0, 0)
    };

    let sec_table = opt_hdr + size_of_opt;
    let mut sections = Vec::with_capacity(num_sections);
    for i in 0..num_sections {
        let off = sec_table + i * 40;
        sections.push(SectionHeader {
            virtual_size: read_u32(data, off + 8)?,
            virtual_address: read_u32(data, off + 12)?,
            size_of_raw_data: read_u32(data, off + 16)?,
            pointer_to_raw_data: read_u32(data, off + 20)?,
        });
    }

    Ok(PeDebugInfo {
        machine,
        timestamp,
        size_of_image,
        debug_rva,
        debug_size,
        sections,
    })
}

fn read_dos_lfanew(data: &[u8]) -> Result<usize> {
    if read_u16(data, 0)? != IMAGE_DOS_SIGNATURE {
        bail!("invalid DOS MZ signature");
    }
    Ok(read_u32(data, 0x3C)? as usize)
}

fn rva_to_file_offset(sections: &[SectionHeader], rva: u32) -> Option<u32> {
    for sec in sections {
        let span = sec.virtual_size.max(sec.size_of_raw_data);
        if rva >= sec.virtual_address && rva < sec.virtual_address.saturating_add(span) {
            let delta = rva - sec.virtual_address;
            if delta < sec.size_of_raw_data {
                return Some(sec.pointer_to_raw_data.checked_add(delta)?);
            }
        }
    }
    // Fallback if RVA resides in headers before first section
    Some(rva)
}

fn find_codeview_entry(debug_bytes: &[u8]) -> Result<(u32, u32)> {
    const ENTRY_SIZE: usize = 28;
    let count = debug_bytes.len() / ENTRY_SIZE;
    for i in 0..count {
        let off = i * ENTRY_SIZE;
        let debug_type = read_u32(debug_bytes, off + 12)?;
        if debug_type == IMAGE_DEBUG_TYPE_CODEVIEW {
            let size_of_data = read_u32(debug_bytes, off + 16)?;
            let pointer_to_raw_data = read_u32(debug_bytes, off + 24)?;
            return Ok((pointer_to_raw_data, size_of_data));
        }
    }
    bail!("no CodeView debug directory entry found in PE")
}

fn parse_rsds(cv: &[u8]) -> Result<PdbSignature> {
    if cv.len() < 25 {
        bail!("CodeView record too short ({} bytes)", cv.len());
    }
    let sig = read_u32(cv, 0)?;
    if sig != CV_SIGNATURE_RSDS {
        bail!("unsupported CodeView signature: {sig:#010x} (expected RSDS)");
    }

    let d1 = read_u32(cv, 4)?;
    let d2 = read_u16(cv, 8)?;
    let d3 = read_u16(cv, 10)?;
    let d4 = &cv[12..20];
    let age = read_u32(cv, 20)?;

    let raw_name = &cv[24..];
    let end = raw_name.iter().position(|&b| b == 0).unwrap_or(raw_name.len());
    let full_name = std::str::from_utf8(&raw_name[..end])
        .context("PDB filename in RSDS record is not valid UTF-8")?;
    let pdb_name = full_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(full_name)
        .to_string();

    if pdb_name.is_empty() {
        bail!("empty PDB filename in RSDS record");
    }

    let signature = format!(
        "{d1:08X}{d2:04X}{d3:04X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{age:X}",
        d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]
    );

    Ok(PdbSignature {
        pdb_name,
        signature,
    })
}

fn read_u16(data: &[u8], off: usize) -> Result<u16> {
    let bytes: [u8; 2] = data
        .get(off..off + 2)
        .context("unexpected EOF reading u16")?
        .try_into()
        .unwrap();
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32(data: &[u8], off: usize) -> Result<u32> {
    let bytes: [u8; 4] = data
        .get(off..off + 4)
        .context("unexpected EOF reading u32")?
        .try_into()
        .unwrap();
    Ok(u32::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_rsds_from_synthetic_pe64() {
        let mut pe = vec![0u8; 0x600];
        // DOS header
        pe[0..2].copy_from_slice(&IMAGE_DOS_SIGNATURE.to_le_bytes());
        pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());

        // PE signature + COFF header (1 section, opt hdr 0xF0 bytes)
        let nt = 0x80;
        pe[nt..nt + 4].copy_from_slice(&IMAGE_NT_SIGNATURE.to_le_bytes());
        let fh = nt + 4;
        pe[fh + 2..fh + 4].copy_from_slice(&1u16.to_le_bytes());
        pe[fh + 16..fh + 18].copy_from_slice(&0xF0u16.to_le_bytes());

        // Optional header PE32+
        let opt = fh + 20;
        pe[opt..opt + 2].copy_from_slice(&IMAGE_NT_OPTIONAL_HDR64_MAGIC.to_le_bytes());
        pe[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        let dbg_dir_entry = opt + 112 + IMAGE_DIRECTORY_ENTRY_DEBUG * 8;
        pe[dbg_dir_entry..dbg_dir_entry + 4].copy_from_slice(&0x2000u32.to_le_bytes()); // RVA
        pe[dbg_dir_entry + 4..dbg_dir_entry + 8].copy_from_slice(&28u32.to_le_bytes()); // size

        // Section header: VA=0x2000, VSize=0x200, RawOff=0x400, RawSize=0x200
        let sh = opt + 0xF0;
        pe[sh + 8..sh + 12].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sh + 12..sh + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[sh + 16..sh + 20].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sh + 20..sh + 24].copy_from_slice(&0x400u32.to_le_bytes());

        // Debug directory entry at file offset 0x400
        let dd = 0x400;
        pe[dd + 12..dd + 16].copy_from_slice(&IMAGE_DEBUG_TYPE_CODEVIEW.to_le_bytes());
        let name = b"C:\\build\\ntkrnlmp.pdb\0";
        let cv_size = (24 + name.len()) as u32;
        pe[dd + 16..dd + 20].copy_from_slice(&cv_size.to_le_bytes()); // size_of_data
        pe[dd + 24..dd + 28].copy_from_slice(&0x440u32.to_le_bytes()); // pointer_to_raw_data

        // RSDS entry at file offset 0x440
        let cv = 0x440;
        pe[cv..cv + 4].copy_from_slice(&CV_SIGNATURE_RSDS.to_le_bytes());
        pe[cv + 4..cv + 8].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        pe[cv + 8..cv + 10].copy_from_slice(&0xABCDu16.to_le_bytes());
        pe[cv + 10..cv + 12].copy_from_slice(&0xEF01u16.to_le_bytes());
        pe[cv + 12..cv + 20].copy_from_slice(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
        pe[cv + 20..cv + 24].copy_from_slice(&1u32.to_le_bytes());
        pe[cv + 24..cv + 24 + name.len()].copy_from_slice(name);

        let parsed = extract_rsds_from_bytes(&pe).unwrap();
        assert_eq!(parsed.pdb_name, "ntkrnlmp.pdb");
        assert_eq!(parsed.signature, "12345678ABCDEF0111223344556677881");
    }

    #[test]
    fn extract_info_from_pe_file_reads_arch_and_rsds() {
        let mut pe = vec![0u8; 0x600];
        pe[0..2].copy_from_slice(&IMAGE_DOS_SIGNATURE.to_le_bytes());
        pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let nt = 0x80;
        pe[nt..nt + 4].copy_from_slice(&IMAGE_NT_SIGNATURE.to_le_bytes());
        let fh = nt + 4;
        pe[fh..fh + 2].copy_from_slice(&0x8664u16.to_le_bytes()); // x64
        pe[fh + 2..fh + 4].copy_from_slice(&1u16.to_le_bytes());
        pe[fh + 4..fh + 8].copy_from_slice(&0x3011_8B44u32.to_le_bytes());
        pe[fh + 16..fh + 18].copy_from_slice(&0xF0u16.to_le_bytes());
        let opt = fh + 20;
        pe[opt..opt + 2].copy_from_slice(&IMAGE_NT_OPTIONAL_HDR64_MAGIC.to_le_bytes());
        pe[opt + 56..opt + 60].copy_from_slice(&0x1450_000u32.to_le_bytes());
        pe[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        let dbg_dir_entry = opt + 112 + IMAGE_DIRECTORY_ENTRY_DEBUG * 8;
        pe[dbg_dir_entry..dbg_dir_entry + 4].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[dbg_dir_entry + 4..dbg_dir_entry + 8].copy_from_slice(&28u32.to_le_bytes());
        let sh = opt + 0xF0;
        pe[sh + 8..sh + 12].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sh + 12..sh + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[sh + 16..sh + 20].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sh + 20..sh + 24].copy_from_slice(&0x400u32.to_le_bytes());
        let dd = 0x400;
        pe[dd + 12..dd + 16].copy_from_slice(&IMAGE_DEBUG_TYPE_CODEVIEW.to_le_bytes());
        let name = b"ntkrnlmp.pdb\0";
        let cv_size = (24 + name.len()) as u32;
        pe[dd + 16..dd + 20].copy_from_slice(&cv_size.to_le_bytes());
        pe[dd + 24..dd + 28].copy_from_slice(&0x440u32.to_le_bytes());
        let cv = 0x440;
        pe[cv..cv + 4].copy_from_slice(&CV_SIGNATURE_RSDS.to_le_bytes());
        pe[cv + 4..cv + 8].copy_from_slice(&0xAABB_CCDDu32.to_le_bytes());
        pe[cv + 20..cv + 24].copy_from_slice(&2u32.to_le_bytes());
        pe[cv + 24..cv + 24 + name.len()].copy_from_slice(name);

        let tmp = std::env::temp_dir().join(format!("quickheader_test_{}.exe", std::process::id()));
        std::fs::write(&tmp, &pe).unwrap();
        let info = extract_info_from_file(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(info.arch, Some(Arch::X64));
        assert_eq!(info.timestamp, 0x3011_8B44);
        assert_eq!(info.size_of_image, 0x1450_000);
        assert_eq!(info.signature.pdb_name, "ntkrnlmp.pdb");
        assert!(info.signature.signature.starts_with("AABBCCDD"));
        assert!(info.signature.signature.ends_with('2'));
    }
}
