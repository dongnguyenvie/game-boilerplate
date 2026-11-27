//! T2: the `contract.fingerprint` rule table (docs/specs/client.md §4.6), run through the binary
//! against temp files, and the snapshot of the generated `layout.ts`.

// Helpers outside `#[test]` functions are test code too.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rb_sim_contract::{CONTRACT_FINGERPRINT, RENDER_CONTRACT_VERSION};

/// A fresh directory per test under cargo's own temp folder.
fn dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, mode: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rb_bin_contract_gen"))
        .arg("--out-ts")
        .arg(dir.join("ts"))
        .arg("--fingerprint")
        .arg(dir.join("contract.fingerprint"))
        .arg(mode)
        .output()
        .unwrap()
}

fn record(version: u32, fingerprint: u64) -> String {
    format!("version {version}\nfingerprint 0x{fingerprint:016x}\n")
}

/// `--check` and `--write` against one recorded file. `check` is the expected error, if any;
/// `write` is whether `--write` succeeds.
fn case(name: &str, recorded: Option<String>, check: Option<&str>, write: bool) {
    let dir = dir(name);
    let file = dir.join("contract.fingerprint");
    if let Some(text) = &recorded {
        fs::write(&file, text).unwrap();
    }
    let out = run(&dir, "--check");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    match check {
        None => assert!(out.status.success(), "{stderr}"),
        Some(want) => {
            assert!(!out.status.success());
            assert!(stderr.contains(want), "{stderr}");
        }
    }
    assert_eq!(
        fs::read_to_string(&file).ok(),
        recorded,
        "--check never writes"
    );

    assert_eq!(run(&dir, "--write").status.success(), write);
    let after = fs::read_to_string(&file).ok();
    if write {
        let want = record(RENDER_CONTRACT_VERSION, CONTRACT_FINGERPRINT);
        assert!(after.unwrap().ends_with(&want));
        assert!(run(&dir, "--check").status.success());
    } else {
        assert_eq!(after, recorded, "a refused --write keeps the file");
    }
}

#[test]
fn same_contract_passes() {
    let file = record(RENDER_CONTRACT_VERSION, CONTRACT_FINGERPRINT);
    case("same", Some(file), None, true);
}

#[test]
fn missing_file_fails_check_and_is_written() {
    case(
        "missing",
        None,
        Some("contract.fingerprint is missing"),
        true,
    );
}

#[test]
fn layout_change_without_a_bump_is_refused() {
    let file = record(RENDER_CONTRACT_VERSION, CONTRACT_FINGERPRINT ^ 1);
    case(
        "changed",
        Some(file),
        Some("render contract layout changed"),
        false,
    );
}

#[test]
fn a_version_bump_must_be_recorded() {
    let file = record(RENDER_CONTRACT_VERSION - 1, CONTRACT_FINGERPRINT ^ 1);
    case(
        "bumped",
        Some(file),
        Some("run pnpm generate:contract to record version"),
        true,
    );
}

#[test]
fn a_version_going_back_is_refused() {
    let file = record(RENDER_CONTRACT_VERSION + 1, CONTRACT_FINGERPRINT);
    case("back", Some(file), Some("went backwards"), false);
}

#[test]
fn a_garbled_file_is_an_error() {
    case(
        "garbled",
        Some("nonsense\n".to_owned()),
        Some("expected `version N`"),
        false,
    );
}

/// `UPDATE_GOLDEN=1 cargo test -p rb_bin_contract_gen` rewrites the snapshot.
#[test]
fn layout_ts_matches_the_snapshot() {
    let dir = dir("snapshot");
    assert!(run(&dir, "--write").status.success());
    let got = fs::read_to_string(dir.join("ts/layout.ts")).unwrap();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/layout.ts");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        fs::write(&path, &got).unwrap();
    }
    assert_eq!(got, fs::read_to_string(path).unwrap());
}
