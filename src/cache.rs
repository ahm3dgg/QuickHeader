use anyhow::{Context, Result};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const IO_BUF_SIZE: usize = 64 * 1024;

pub fn default_cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(dir).join("quickheader");
    }
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(dir).join("quickheader");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".cache").join("quickheader");
    }
    std::env::temp_dir().join("quickheader")
}

pub fn winbindex_cache_path(cache_dir: &Path, module: &str) -> PathBuf {
    let lower = sanitize_filename(&module.to_ascii_lowercase());
    cache_dir.join("winbindex").join(format!("{lower}.json.gz"))
}

pub fn winbindex_fast_index_path(cache_dir: &Path, module: &str) -> PathBuf {
    let lower = sanitize_filename(&module.to_ascii_lowercase());
    cache_dir.join("winbindex").join(format!("{lower}.idx"))
}

pub fn rsds_cache_path(cache_dir: &Path, module: &str, pe_id: &str) -> PathBuf {
    let lower = sanitize_filename(&module.to_ascii_lowercase());
    let id = sanitize_filename(pe_id);
    cache_dir.join("rsds").join(format!("{lower}_{id}.txt"))
}

pub fn pdb_cache_path(cache_dir: &Path, pdb_name: &str, signature: &str) -> PathBuf {
    let name = sanitize_filename(pdb_name);
    let sig = sanitize_filename(signature);
    cache_dir.join("pdbs").join(sig).join(name)
}

pub fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn atomic_write_bytes(dest: &Path, data: &[u8]) -> Result<()> {
    atomic_write_reader(dest, std::io::Cursor::new(data)).map(|_| ())
}

pub fn atomic_write_reader<R: Read>(dest: &Path, mut reader: R) -> Result<u64> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create cache directory {}", parent.display()))?;
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dest.with_extension(format!(
        "{}.tmp.{}.{}",
        dest.extension().and_then(|e| e.to_str()).unwrap_or("bin"),
        std::process::id(),
        nonce
    ));

    let copy_res = (|| -> Result<u64> {
        let mut file = fs::File::create(&tmp)
            .with_context(|| format!("failed to create temp file {}", tmp.display()))?;
        let mut buf = vec![0u8; IO_BUF_SIZE];
        let mut total = 0u64;
        loop {
            let n = reader
                .read(&mut buf)
                .with_context(|| format!("failed reading stream for {}", dest.display()))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])
                .with_context(|| format!("failed to write temp file {}", tmp.display()))?;
            total += n as u64;
        }
        file.flush()
            .with_context(|| format!("failed to flush temp file {}", tmp.display()))?;
        Ok(total)
    })();

    match copy_res {
        Ok(written) => {
            if let Err(err) = fs::rename(&tmp, dest) {
                let _ = fs::remove_file(dest);
                fs::rename(&tmp, dest).with_context(|| {
                    format!(
                        "failed to move {} to {} (first error: {err})",
                        tmp.display(),
                        dest.display()
                    )
                })?;
            }
            Ok(written)
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}
