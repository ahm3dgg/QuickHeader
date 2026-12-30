use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use quickheader::cache;
use quickheader::symserver;
use quickheader::winbindex::Arch;
use quickheader::{GenerateRequest, SourceSpec, run_generate};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ArchArg {
    X64,
    X86,
    Arm64,
}

impl From<ArchArg> for Arch {
    fn from(a: ArchArg) -> Self {
        match a {
            ArchArg::X64 => Arch::X64,
            ArchArg::X86 => Arch::X86,
            ArchArg::Arm64 => Arch::Arm64,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "quickheader",
    version,
    about = "Generate self-contained C headers for Windows types from Microsoft Symbol Server PDBs",
    after_help = "Examples:\n  quickheader 26100 _EPROCESS\n  quickheader 26100 _EPROCESS _ETHREAD -o kernel.h\n  quickheader --pe C:\\Windows\\System32\\ntoskrnl.exe _EPROCESS _PEB -o kernel.h\n  quickheader --pdb ntkrnlmp.pdb _EPROCESS -o eprocess.h"
)]
struct Cli {
    /// Windows build followed by one or more types, or just types when using --pe / --pdb
    #[arg(value_name = "ARGS", required = true, num_args = 1..)]
    args: Vec<String>,

    /// Target Windows binary used to resolve the PDB on Winbindex / Symbol Server
    #[arg(short, long, default_value = "ntoskrnl.exe")]
    module: String,

    /// Target architecture (auto-detected when using --pe; defaults to x64 otherwise)
    #[arg(short, long, value_enum)]
    arch: Option<ArchArg>,

    /// Output header path (prints to stdout if omitted)
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Extract the PDB signature directly from a local PE image (e.g. ntoskrnl.exe, ntdll.dll)
    #[arg(short, long, conflicts_with = "pdb")]
    pe: Option<PathBuf>,

    /// Use a local PDB file directly (skips Winbindex lookup and symbol server download)
    #[arg(long, conflicts_with = "pe")]
    pdb: Option<PathBuf>,

    /// Microsoft Symbol Server base URL
    #[arg(long, default_value = symserver::DEFAULT_SYMBOL_SERVER)]
    symbol_server: String,

    /// Cache directory for Winbindex metadata and downloaded PDB files
    #[arg(long)]
    cache_dir: Option<PathBuf>,

    /// Ignore cached Winbindex metadata and PDB files
    #[arg(long)]
    no_cache: bool,

    /// Recursively emit full definitions for pointer-referenced types instead of forward declarations
    #[arg(long)]
    follow_pointers: bool,

    /// Omit /* 0x... */ field offset comments
    #[arg(long)]
    no_offsets: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let cache_dir = cli.cache_dir.unwrap_or_else(cache::default_cache_dir);

    let (source, raw_types) = if let Some(path) = cli.pdb {
        (SourceSpec::LocalPdb { path }, cli.args)
    } else if let Some(path) = cli.pe {
        (SourceSpec::LocalPe { path }, cli.args)
    } else {
        if cli.args.len() < 2 {
            bail!("missing TYPE argument(s); usage: quickheader <BUILD> <TYPE>...");
        }
        (
            SourceSpec::Winbindex {
                build: cli.args[0].clone(),
                module: cli.module,
            },
            cli.args[1..].to_vec(),
        )
    };

    let req = GenerateRequest {
        source,
        raw_types,
        arch: cli.arch.map(Into::into),
        symbol_server: cli.symbol_server,
        cache_dir,
        use_cache: !cli.no_cache,
        follow_pointers: cli.follow_pointers,
        include_offsets: !cli.no_offsets,
    };

    let out = run_generate(&req, |msg| eprintln!("[*] {msg}"))?;

    if let Some(out_path) = cli.output {
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create output directory {}", parent.display()))?;
        }
        fs::write(&out_path, &out.header)
            .with_context(|| format!("failed to write header to {}", out_path.display()))?;
        if out.resolved_names.len() == 1 {
            eprintln!(
                "[*] Wrote {} ({} bytes) -> {}",
                out.resolved_names[0],
                out.header.len(),
                out_path.display()
            );
        } else {
            eprintln!(
                "[*] Wrote {} types ({}; {} bytes) -> {}",
                out.resolved_names.len(),
                out.resolved_names.join(", "),
                out.header.len(),
                out_path.display()
            );
        }
    } else {
        print!("{}", out.header);
    }

    Ok(())
}
