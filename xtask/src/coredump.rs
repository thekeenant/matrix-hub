//! Decoding a coredump into per-task backtraces (which function every
//! thread was in when it died), using ESP-IDF's `esp_coredump` and GDB from
//! the `.embuild` toolchain the firmware build installs.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::repo;

const IDF_VERSION: &str = "v5.5.3";

/// `esp_coredump` refuses dumps whose embedded app ELF SHA256 doesn't match
/// the ELF file. Cargo/ldproxy does the final link outside ESP-IDF, so the
/// device always reports an all-zero SHA and the check can never pass.
/// Bypass it by making the loader see an all-zero SHA for the ELF too.
/// (Keep each dump with the ELF that was running; `monitor` saves them side
/// by side.)
const ZERO_SHA_SHIM: &str = r#"
import sys
import esp_coredump.corefile.loader as loader
from esp_coredump.__main__ import main

class ZeroShaElfFile(loader.ElfFile):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.sha256 = bytes(32)

loader.ElfFile = ZeroShaElfFile
sys.argv[0] = "esp_coredump"
main()
"#;

pub fn decode(core: &Path, elf: &Path) -> Result<()> {
    let tools = repo::root().join(".embuild/espressif");
    let idf = tools.join("esp-idf").join(IDF_VERSION);
    let python = first_match(&tools.join("python_env"), |p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("idf5.5_py") && n.ends_with("_env"))
    })
    .map(|env| env.join("bin/python"))
    .context("no ESP-IDF Python environment: build the firmware once first")?;

    let find_gdb = || find_file(&tools.join("tools"), "xtensa-esp32s3-elf-gdb");
    if find_gdb().is_none() {
        println!(
            "Installing xtensa-esp-elf-gdb into {} (one time)...",
            tools.display()
        );
        repo::run(
            Command::new(&python)
                .arg(idf.join("tools/idf_tools.py"))
                .args(["install", "xtensa-esp-elf-gdb"])
                .env("IDF_TOOLS_PATH", &tools)
                .env("IDF_PATH", &idf),
        )?;
    }
    let gdb = find_gdb().context("GDB missing after installing it")?;
    // ROM symbols, so frames inside the chip's ROM aren't shown as "??"
    let rom_elf =
        find_file(&tools.join("tools/esp-rom-elfs"), "esp32s3_rev0_rom.elf")
            .context("no esp32s3 ROM ELF in the ESP-IDF tools")?;

    repo::run(
        Command::new(&python)
            .args(["-c", ZERO_SHA_SHIM, "--chip", "esp32s3", "info_corefile"])
            .arg("--gdb")
            .arg(&gdb)
            .arg("--rom-elf")
            .arg(&rom_elf)
            .arg("--core")
            .arg(core)
            .args(["--core-format", "raw"])
            .arg(elf)
            .env("IDF_TOOLS_PATH", &tools),
    )
}

/// The first entry of `dir` matching `pred`.
fn first_match(dir: &Path, pred: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| pred(p))
        .collect();
    entries.sort();
    entries.into_iter().next()
}

/// A file named `name` anywhere under `dir`.
fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
    }
    None
}
