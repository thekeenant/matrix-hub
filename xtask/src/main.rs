//! Repo tooling for Matrix Hub, run as `cargo xtask <command>`.
//!
//! Everything a developer (or the Docker image) does besides plain `cargo`:
//! building the web UI and firmware together, updating a device over WiFi,
//! flashing over USB, watching a device's health, and decoding coredumps.

mod coredump;
mod firmware;
mod monitor;
mod ota;
mod repo;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(about = "Matrix Hub repo tooling")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Build the web UI and the release firmware.
    Build,
    /// Build, then update a device over WiFi. It rolls back on its own if
    /// the new firmware doesn't come up healthy.
    Deploy {
        /// Device IP (default: `MATRIX_HUB_IP` from the environment or .env)
        ip: Option<String>,
    },
    /// Flash a board over USB: bootloader, partition table and app (also
    /// the cargo runner, so `cargo run --release` ends up here).
    FlashUsb {
        /// Firmware ELF (default: the release build)
        elf: Option<PathBuf>,
    },
    /// Watch a device over WiFi and log its health, e.g. overnight.
    Monitor {
        /// Device IP (default: `MATRIX_HUB_IP` from the environment or .env)
        ip: Option<String>,
        /// Seconds between polls
        #[arg(long, default_value_t = 30)]
        interval: u64,
        /// Firmware ELF flashed on the device, saved next to any coredump
        /// (default: the release build)
        #[arg(long)]
        elf: Option<PathBuf>,
        /// Where logs and coredumps go (default: logs/)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Decode a coredump from `http://<device>/api/coredump` into per-task
    /// backtraces.
    DecodeCoredump {
        /// The coredump file
        core: PathBuf,
        /// The exact firmware ELF that was running (default: the release build)
        elf: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Build => firmware::build(),
        Command::Deploy { ip } => {
            firmware::build()?;
            ota::deploy(&repo::device_ip(ip)?)
        }
        Command::FlashUsb { elf } => {
            firmware::flash_usb(&elf.unwrap_or_else(repo::release_elf))
        }
        Command::Monitor {
            ip,
            interval,
            elf,
            out,
        } => monitor::run(&monitor::Options {
            ip: repo::device_ip(ip)?,
            interval: Duration::from_secs(interval),
            elf: elf.unwrap_or_else(repo::release_elf),
            out: out.unwrap_or_else(repo::logs_dir),
        }),
        Command::DecodeCoredump { core, elf } => {
            coredump::decode(&core, &elf.unwrap_or_else(repo::release_elf))
        }
    }
}
