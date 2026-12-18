use std::io::Write;
use std::process::Command;

/// Test build label file at the repository root. Empty means no label.
const LABEL_FILE: &str = "../build-label.txt";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Use the Cargo dependency as the single source for runtime compatibility.
    let text = std::fs::read_to_string("Cargo.toml")?;
    let manifest: toml::Value = toml::from_str(&text)?;
    let required = manifest
        .get("dependencies")
        .and_then(|deps| deps.get("synapt-core"))
        .and_then(|core| core.get("version"))
        .and_then(toml::Value::as_str)
        .ok_or("synapt-core must declare its required version")?;
    let mut out = std::io::stdout();
    writeln!(out, "cargo:rerun-if-changed=Cargo.toml")?;
    writeln!(out, "cargo:rustc-env=SYNAPT_CORE_REQUIREMENT={required}")?;
    emit_build_label(&mut out)?;
    emit_git_commit(&mut out)?;
    tauri_build::build();
    Ok(())
}

/// Emit the test build label as BUILD_LABEL, or nothing when the file is
/// missing or blank. Only the first line is used.
fn emit_build_label(out: &mut impl Write) -> std::io::Result<()> {
    writeln!(out, "cargo:rerun-if-changed={LABEL_FILE}")?;
    let text = std::fs::read_to_string(LABEL_FILE).unwrap_or_default();
    let label = text.trim().lines().next().unwrap_or_default().trim();
    if !label.is_empty() {
        writeln!(out, "cargo:rustc-env=BUILD_LABEL={label}")?;
    }
    Ok(())
}

/// Emit the short commit hash as BUILD_COMMIT and, when the working tree has
/// uncommitted changes, BUILD_DIRTY=1. Emits nothing when git is missing or
/// this is not a repository; the build never fails over it.
fn emit_git_commit(out: &mut impl Write) -> std::io::Result<()> {
    let Some(commit) = git(&["rev-parse", "--short", "HEAD"]) else {
        return Ok(());
    };
    writeln!(out, "cargo:rustc-env=BUILD_COMMIT={commit}")?;
    let dirty = git(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
    if dirty {
        writeln!(out, "cargo:rustc-env=BUILD_DIRTY=1")?;
    }

    // Rerun when HEAD moves (checkout, commit, reset), when the index changes
    // (staging), and when the sources change, so the hash and dirty flag stay
    // current. Edits to other files are only seen on the next rerun.
    let mut watched = Vec::new();
    for name in ["HEAD", "index", "packed-refs"] {
        watched.extend(git(&["rev-parse", "--git-path", name]));
    }
    if let Some(head_ref) = git(&["rev-parse", "--symbolic-full-name", "HEAD"]).filter(|r| r.starts_with("refs/")) {
        watched.extend(git(&["rev-parse", "--git-path", &head_ref]));
    }
    watched.push("src".to_string());
    watched.push("../src".to_string());
    for path in watched {
        writeln!(out, "cargo:rerun-if-changed={path}")?;
    }
    Ok(())
}

/// Run git with `args` and return its trimmed output, or None on any failure
/// or empty output.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        // Keep `git status` from refreshing the index, which would bump its
        // mtime and make cargo rerun this script on every build.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}
