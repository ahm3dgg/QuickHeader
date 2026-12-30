use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::cache;
use crate::pe::{self, PdbSignature};
use crate::winbindex::ResolvedBinary;

pub const DEFAULT_SYMBOL_SERVER: &str = "https://msdl.microsoft.com/download/symbols";
const SYMSRV_USER_AGENT: &str = "Microsoft-Symbol-Server/10.0.10011.16384";

pub fn make_http_agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(180)))
        .build();
    config.into()
}

pub fn get_or_init_agent(slot: &mut Option<ureq::Agent>) -> &ureq::Agent {
    slot.get_or_insert_with(make_http_agent)
}

pub fn resolve_and_download_pdb(
    agent: &mut Option<ureq::Agent>,
    symbol_server: &str,
    cache_dir: &Path,
    binary: &ResolvedBinary,
    use_cache: bool,
) -> Result<(PathBuf, PdbSignature)> {
    let base = symbol_server.trim_end_matches('/');

    let sig = if let (Some(pdb_name), Some(pdb_sig)) = (&binary.pdb_name, &binary.pdb_sig) {
        PdbSignature {
            pdb_name: pdb_name.clone(),
            signature: pdb_sig.clone(),
        }
    } else {
        let pe_id = binary.symbol_server_pe_id();
        let rsds_path = cache::rsds_cache_path(cache_dir, &binary.module, &pe_id);
        if use_cache
            && let Ok(text) = fs::read_to_string(&rsds_path)
            && let Some(cached_sig) = parse_rsds_cache(&text)
        {
            cached_sig
        } else {
            let pe_url = format!("{base}/{}/{pe_id}/{}", binary.module, binary.module);
            eprintln!(
                "[*] Resolving PDB signature from {} ({})...",
                binary.module, binary.version
            );
            let http = get_or_init_agent(agent);
            let fetched = pe::fetch_rsds_from_pe_url(http, &pe_url).with_context(|| {
                format!(
                    "failed to resolve CodeView RSDS signature from {pe_url}. \
                     The binary may not be published on the symbol server."
                )
            })?;
            if use_cache {
                let content = format!("{}\n{}\n", fetched.pdb_name, fetched.signature);
                let _ = cache::atomic_write_bytes(&rsds_path, content.as_bytes());
            }
            fetched
        }
    };

    let pdb_path = download_pdb(agent, base, cache_dir, &sig, use_cache)?;
    Ok((pdb_path, sig))
}

fn parse_rsds_cache(text: &str) -> Option<PdbSignature> {
    let mut lines = text.lines();
    let pdb_name = lines.next()?.trim();
    let signature = lines.next()?.trim();
    if pdb_name.is_empty() || signature.is_empty() {
        return None;
    }
    Some(PdbSignature {
        pdb_name: pdb_name.to_string(),
        signature: signature.to_string(),
    })
}

pub fn download_pdb(
    agent: &mut Option<ureq::Agent>,
    symbol_server: &str,
    cache_dir: &Path,
    sig: &PdbSignature,
    use_cache: bool,
) -> Result<PathBuf> {
    let base = symbol_server.trim_end_matches('/');
    let dest = cache::pdb_cache_path(cache_dir, &sig.pdb_name, &sig.signature);

    if use_cache && dest.is_file() {
        eprintln!("[*] Using cached PDB: {}", dest.display());
        return Ok(dest);
    }

    let url = format!("{base}/{}/{}/{}", sig.pdb_name, sig.signature, sig.pdb_name);
    eprintln!("[*] Downloading {} ({})...", sig.pdb_name, sig.signature);
    let http = get_or_init_agent(agent);
    let resp = match http
        .get(&url)
        .header("User-Agent", SYMSRV_USER_AGENT)
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(404)) => {
            bail!(
                "PDB not found on symbol server (HTTP 404): {url}\n\
                 Microsoft may only host a compressed (.pd_) or stripped symbol for this build."
            );
        }
        Err(err) => {
            return Err(err).with_context(|| format!("failed to download PDB from {url}"));
        }
    };

    let reader = resp.into_body().into_reader();
    let bytes = cache::atomic_write_reader(&dest, reader)?;
    eprintln!(
        "[*] Downloaded {} ({:.2} MB) -> {}",
        sig.pdb_name,
        bytes as f64 / (1024.0 * 1024.0),
        dest.display()
    );
    Ok(dest)
}
