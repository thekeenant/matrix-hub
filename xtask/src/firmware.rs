//! Building the firmware (with the web UI it embeds) and flashing it over USB.

use std::path::Path;
use std::process::Command;

use anyhow::{Result, bail};

use crate::repo;

/// Install the web UI's dependencies if needed, then build the release
/// firmware. The firmware's build script builds the web UI into it.
pub fn build() -> Result<()> {
    let root = repo::root();
    if !root.join(".env").exists() {
        bail!(
            "no .env: copy .env.example to .env and fill in your WiFi and \
             OTA password (they are compiled into the firmware)"
        );
    }

    let frontend = root.join("frontend");
    if needs_npm_install(&frontend) {
        println!("Installing web UI dependencies...");
        repo::run(
            Command::new("npm")
                .args(["ci", "--no-audit", "--no-fund"])
                .current_dir(&frontend),
        )?;
    }

    println!("Building firmware {}...", repo::version()?);
    repo::run(
        Command::new("cargo")
            .args(["build", "--release"])
            .current_dir(&root),
    )
}

/// `npm ci` is needed when `node_modules` is missing or older than the lockfile.
fn needs_npm_install(frontend: &Path) -> bool {
    let modified =
        |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (
        modified(&frontend.join("node_modules/.package-lock.json")),
        modified(&frontend.join("package-lock.json")),
    ) {
        (Some(installed), Some(lock)) => installed < lock,
        _ => true,
    }
}

/// Flash over USB: bootloader (built by ESP-IDF, with OTA rollback
/// support), partition table, and app into the first OTA slot. Resets the
/// OTA slot choice so the board boots what was just flashed.
pub fn flash_usb(elf: &Path) -> Result<()> {
    let kept = repo::keep_elf(elf)?;
    println!("Kept a copy for decoding coredumps: {}", kept.display());

    let bootloader = elf.with_file_name("bootloader.bin");
    let partitions = repo::root().join("partitions.csv");
    let mut cmd = Command::new("espflash");
    cmd.arg("flash")
        .arg("--bootloader")
        .arg(&bootloader)
        .arg("--partition-table")
        .arg(&partitions)
        .args(["--erase-parts", "otadata"])
        .args(["--target-app-partition", "ota_0"])
        .args(["--flash-size", "8mb", "--non-interactive"])
        .arg(elf);
    if std::env::var_os("DRY_RUN").is_some() {
        println!("{cmd:?}");
        return Ok(());
    }
    repo::run(&mut cmd)
}
