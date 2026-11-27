//! Writes `@repo/contract`'s generated layout and guards the committed `contract.fingerprint`.
//!
//! `rb_bin_contract_gen --out-ts <dir> --fingerprint <file> [--write | --check]`
//!
//! `--write` (the default) records the fingerprint, unless the layout changed without a version
//! bump. `--check` never touches the fingerprint file. Both write `<dir>/layout.ts` (gitignored).

mod fp;
mod ts;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rb_sim_contract::REGISTRY;

const USAGE: &str =
    "usage: rb_bin_contract_gen --out-ts <dir> --fingerprint <file> [--write | --check]";

struct Args {
    out_ts: PathBuf,
    fingerprint: PathBuf,
    check: bool,
}

fn parse_args(mut argv: impl Iterator<Item = String>) -> Result<Args, String> {
    let (mut out_ts, mut fingerprint, mut check) = (None, None, false);
    while let Some(arg) = argv.next() {
        match arg.as_str() {
            "--out-ts" => out_ts = argv.next().map(PathBuf::from),
            "--fingerprint" => fingerprint = argv.next().map(PathBuf::from),
            // The last mode wins, so a script can set one and a caller append the other.
            "--check" => check = true,
            "--write" => check = false,
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    match (out_ts, fingerprint) {
        (Some(out_ts), Some(fingerprint)) => Ok(Args {
            out_ts,
            fingerprint,
            check,
        }),
        _ => Err(USAGE.to_owned()),
    }
}

/// Writes only when the bytes differ, so watchers and incremental builds stay quiet.
fn write_if_changed(path: &Path, text: &str) -> Result<(), String> {
    if fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn run() -> Result<(), String> {
    let args = parse_args(std::env::args().skip(1))?;
    write_if_changed(
        &args.out_ts.join("layout.ts"),
        &ts::emit_layout_ts(&REGISTRY),
    )?;

    let recorded = fp::read(&args.fingerprint)?;
    let computed = fp::Recorded {
        version: REGISTRY.version,
        fingerprint: REGISTRY.fingerprint,
    };
    let verdict = fp::judge(computed, recorded);
    if args.check {
        return verdict.check();
    }
    if verdict.writable()? {
        write_if_changed(&args.fingerprint, &fp::format(computed))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("check-contract: {message}");
            ExitCode::FAILURE
        }
    }
}
