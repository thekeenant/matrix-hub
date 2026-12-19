//! Paths, settings and process helpers shared by the commands.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

/// The repository root (this crate lives in `xtask/`).
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from(".."), Path::to_path_buf)
}

pub fn release_elf() -> PathBuf {
    root().join("target/xtensa-esp32s3-espidf/release/matrix-hub")
}

pub fn logs_dir() -> PathBuf {
    root().join("logs")
}

/// A value from the environment, or else from the repo's `.env`.
pub fn setting(key: &str) -> Option<String> {
    if let Ok(value) = std::env::var(key) {
        return Some(value).filter(|v| !v.is_empty());
    }
    dotenvy::from_path_iter(root().join(".env"))
        .ok()?
        .filter_map(Result::ok)
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
}

pub fn device_ip(arg: Option<String>) -> Result<String> {
    arg.or_else(|| setting("MATRIX_HUB_IP")).context(
        "no device IP: pass one, or set MATRIX_HUB_IP in .env \
         (the IP is shown on the device's Settings screen)",
    )
}

/// The firmware version string, as the device reports it.
pub fn version() -> Result<String> {
    let out = Command::new("git")
        .args(["describe", "--always", "--dirty"])
        .current_dir(root())
        .output()
        .context("failed to run git")?;
    if !out.status.success() {
        bail!(
            "git describe failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Keep a copy of a flashed ELF: coredumps can only be decoded against the
/// exact build that was running.
pub fn keep_elf(elf: &Path) -> Result<PathBuf> {
    let dir = logs_dir();
    std::fs::create_dir_all(&dir)?;
    let copy = dir.join(format!("firmware-{}.elf", version()?));
    std::fs::copy(elf, &copy)
        .with_context(|| format!("failed to copy {}", elf.display()))?;
    Ok(copy)
}

/// Run a command to completion, failing if it fails.
pub fn run(cmd: &mut Command) -> Result<()> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let status = cmd.status().with_context(|| {
        format!("failed to start {name} (is it installed?)")
    })?;
    if !status.success() {
        bail!("{name} failed ({status})");
    }
    Ok(())
}
