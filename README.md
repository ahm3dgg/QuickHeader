# QuickHeader

> [!WARNING]
> **Disclaimer:** This project is vibe coded with Antigravity using Gemini Helium (high effort).

Pulls Windows type definitions out of Microsoft Symbol Server PDBs by build number and spits out a single self-contained C header.
No `#include`s, no SDK headers needed. Works anywhere you can feed C types (debuggers, disassemblers, MSVC, Clang, C parsers).

<img width="1312" height="963" alt="quickheader-gui_FLOmkE664s" src="https://github.com/user-attachments/assets/6a79dd4c-871b-4ac5-a736-170a75230fe7" />

## Build

```sh
# CLI only
cargo build --release

# GUI (builds target/release/quickheader-gui.exe too)
cargo build --release --features gui
```

CLI ends up at `target/release/quickheader.exe` (or `target/release/quickheader`). With `--features gui`, the desktop app ends up at `target/release/quickheader-gui.exe` (same Build / PE image / Local PDB modes, live preview, filter, copy, and save).

## Usage

```sh
# single type to stdout
quickheader 26100 _EPROCESS

# write to a file, exact UBR
quickheader 26100.10248 _EPROCESS -o eprocess.h

# multiple types at once (space- or comma-separated)
quickheader 26100 _EPROCESS _ETHREAD _KTHREAD _PEB -o kernel.h
quickheader 26100 "_EPROCESS, _ETHREAD, _PEB" -o kernel.h

# different module or arch
quickheader 22621 _PEB -m ntdll.dll -a x64 -o peb.h
quickheader 19045 _TEB -m ntdll.dll -a x86 -o teb32.h

# from a local PE image (ntoskrnl.exe, ntdll.dll, etc.) instead of Winbindex
quickheader --pe C:\Windows\System32\ntoskrnl.exe _EPROCESS _ETHREAD -o kernel.h

# already have the PDB
quickheader --pdb ntkrnlmp.pdb _KTHREAD -o kthread.h

# expand pointer-referenced structs instead of forward-declaring them
quickheader 26100 _EPROCESS --follow-pointers -o eprocess_full.h
```

Default module is `ntoskrnl.exe` and default arch is `x64`. If you give just a build number like `26100`, it picks the newest matching UBR in Winbindex.

## Options

- `-m, --module <MODULE>` - PE filename to resolve via Winbindex (default: `ntoskrnl.exe`)
- `-a, --arch <ARCH>` - `x64`, `x86`, or `arm64` (auto-detected with `--pe`, defaults to `x64` otherwise)
- `-o, --output <FILE>` - output path (stdout if omitted)
- `-p, --pe <PATH>` - extract PDB ID directly from a local PE image instead of using Winbindex
- `--pdb <PATH>` - use a local PDB, skip all lookups/downloads
- `--symbol-server <URL>` - alternate symbol server URL
- `--cache-dir <DIR>` - override cache location
- `--no-cache` - bypass cached index, RSDS, and PDB files
- `--follow-pointers` - emit full definitions for pointer targets instead of forward declarations
- `--no-offsets` - drop `/* 0x... */` offset comments

## How it works

1. Either resolves the PE from Winbindex (cached locally as a small flat binary `.idx` file) and fetches its CodeView RSDS record over HTTP range requests, or reads the RSDS record straight from `--pe` with a few small seeks.
2. Downloads the PDB from the Microsoft Symbol Server (cached).
3. Scans only UDT records in the TPI stream, resolves dependencies once across all requested types, handles overlapping unions/bitfields and packing, and writes out the header.

Cache lives in `%LOCALAPPDATA%\quickheader` on Windows or `$XDG_CACHE_HOME/quickheader` (`~/.cache/quickheader`) on Unix.

After the first run for a build, lookups are completely offline and take ~20 ms for a full `ntkrnlmp.pdb` header (including multiple types at once).

## Tests

```sh
cargo test
```
