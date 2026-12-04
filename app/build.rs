//! Embed the Edgar application icon in the executable so Explorer, shortcuts and the
//! taskbar use it before the window sets its own copy at runtime.
//!
//! It also records the exact source revision the binary was built from. Release
//! packaging sets `EDGAR_GIT_COMMIT` and `EDGAR_GIT_TAG` from the checked-out tag;
//! a developer build falls back to `git` in the checkout. The About screen and the
//! copied Diagnostics report print the result.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Run `git` in the crate directory and return its trimmed stdout.
///
/// Only accept the repository that actually contains this checkout. A source
/// archive extracted inside some unrelated git repository would otherwise inherit
/// that repository's commit and tag and mislabel the binary.
fn git(args: &[&str]) -> Option<String> {
    let dir = env::var("CARGO_MANIFEST_DIR").ok()?;
    let expected_root = Path::new(&dir).parent()?;

    let top = Command::new("git")
        .current_dir(&dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !top.status.success() {
        return None;
    }
    let top = String::from_utf8_lossy(&top.stdout).trim().to_string();
    let top = fs::canonicalize(top).ok()?;
    let expected = fs::canonicalize(expected_root).ok()?;
    if top != expected {
        return None;
    }

    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

/// Bake the source revision into the executable.
fn embed_source_identity() {
    println!("cargo:rerun-if-env-changed=EDGAR_GIT_COMMIT");
    println!("cargo:rerun-if-env-changed=EDGAR_GIT_TAG");
    println!("cargo:rerun-if-env-changed=EDGAR_GIT_DIRTY");

    let commit = env::var("EDGAR_GIT_COMMIT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| git(&["rev-parse", "HEAD"]))
        .unwrap_or_else(|| "unknown".to_string());
    let tag = env::var("EDGAR_GIT_TAG")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| git(&["describe", "--tags", "--exact-match", "HEAD"]))
        .unwrap_or_else(|| "untagged".to_string());
    let dirty = match env::var("EDGAR_GIT_DIRTY").ok().as_deref() {
        Some("0") => false,
        Some("1") => true,
        _ => git(&["status", "--porcelain"]).is_some_and(|status| !status.is_empty()),
    };

    println!("cargo:rustc-env=EDGAR_GIT_COMMIT={commit}");
    println!("cargo:rustc-env=EDGAR_GIT_TAG={tag}");
    println!(
        "cargo:rustc-env=EDGAR_GIT_DIRTY={}",
        if dirty { "1" } else { "0" }
    );
}

fn find_rc() -> Option<PathBuf> {
    let kits = Path::new(&env::var("ProgramFiles(x86)").ok()?)
        .join("Windows Kits")
        .join("10")
        .join("bin");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };
    let mut candidates = Vec::new();
    for entry in fs::read_dir(kits).ok()? {
        let Ok(entry) = entry else { continue };
        let candidate = entry.path().join(arch).join("rc.exe");
        if candidate.is_file() {
            candidates.push(candidate);
        }
    }
    candidates.sort();
    candidates.pop()
}

fn main() {
    embed_source_identity();
    println!("cargo:rerun-if-changed=assets/app.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found; executable icon not embedded");
        return;
    };
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let ico = Path::new(&env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("app.ico");
    if !ico.is_file() {
        println!("cargo:warning=assets/app.ico missing; executable icon not embedded");
        return;
    }
    let rc_file = out.join("app.rc");
    let res_file = out.join("app.res");
    let escaped = ico.display().to_string().replace('\\', "\\\\");
    if let Err(error) = fs::write(&rc_file, format!("1 ICON \"{escaped}\"\n")) {
        println!("cargo:warning=writing app.rc failed: {error}");
        return;
    }
    match Command::new(rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status()
    {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg-bins={}", res_file.display());
        }
        Ok(status) => {
            println!("cargo:warning=rc.exe exited with {status}; executable icon not embedded")
        }
        Err(error) => {
            println!("cargo:warning=could not run rc.exe: {error}; executable icon not embedded")
        }
    }
}
