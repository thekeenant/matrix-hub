//! Watching a device over WiFi, e.g. overnight.
//!
//! Polls `/api/debug`, appends each snapshot to a JSONL log, and prints a
//! one-line summary. It flags the main loop, display thread or fetcher no
//! longer making progress, a reboot (uptime went backwards) and its reset
//! reason, and a stored coredump, which it downloads together with a copy
//! of the firmware ELF so it can be decoded later.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::ota;

pub struct Options {
    pub ip: String,
    pub interval: Duration,
    /// The firmware flashed on the device. Pass the exact build, so
    /// building other code in the meantime can't mismatch it.
    pub elf: PathBuf,
    pub out: PathBuf,
}

pub fn run(opts: &Options) -> Result<()> {
    if !opts.elf.exists() {
        bail!("ELF not found: {}", opts.elf.display());
    }
    std::fs::create_dir_all(&opts.out)?;
    let stamp = jiff::Zoned::now().strftime("%Y%m%d-%H%M%S").to_string();
    let log_path = opts.out.join(format!("monitor-{stamp}.jsonl"));
    println!("Logging to {}  (Ctrl+C to stop)", log_path.display());

    let agent = ota::agent(Duration::from_secs(10));
    let mut prev: Option<Value> = None;
    let mut dumped_boot: Option<u64> = None;

    loop {
        let ts = jiff::Zoned::now().strftime("%Y-%m-%dT%H:%M:%S").to_string();
        match ota::fetch_debug(&agent, &opts.ip) {
            Err(e) => {
                append(
                    &log_path,
                    &json!({"t": ts, "ok": false, "err": e.to_string()}),
                )?;
                println!("{ts}  UNREACHABLE: {e}");
            }
            Ok(d) => {
                append(&log_path, &json!({"t": ts, "ok": true, "d": d}))?;
                println!("{ts}  {}", summary(&d, prev.as_ref()));

                let boot = d["now"]["boot_count"].as_u64();
                if d["coredump"]["present"].as_bool() == Some(true)
                    && dumped_boot != boot
                {
                    let name =
                        format!("coredump-{stamp}-boot{}", boot.unwrap_or(0));
                    match save_coredump(opts, &name) {
                        Ok(dump) => {
                            println!(
                                "{ts}  !! Saved coredump to {}",
                                dump.display()
                            );
                            println!("     summary: {}", d["coredump"]);
                            println!("     previous boot: {}", d["prev_boot"]);
                            println!(
                                "     decode: cargo xtask decode-coredump {} {}",
                                dump.display(),
                                dump.with_extension("elf").display()
                            );
                            dumped_boot = boot;
                        }
                        Err(e) => {
                            println!("{ts}  coredump download failed: {e}");
                        }
                    }
                }
                prev = Some(d);
            }
        }
        std::thread::sleep(opts.interval);
    }
}

fn append(path: &Path, entry: &Value) -> Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{entry}")?;
    Ok(())
}

/// The one-line status, with warnings compared to the previous snapshot.
fn summary(d: &Value, prev: Option<&Value>) -> String {
    let now = &d["now"];
    let heap = &d["heap"];
    let mut notes = Vec::new();

    if let Some(p) = prev {
        if d["uptime_ms"].as_u64() < p["uptime_ms"].as_u64() {
            notes.push(format!(
                "REBOOTED (reason {})",
                plain(&d["reset_reason"])
            ));
        } else {
            if now["main_frames"] == p["now"]["main_frames"] {
                notes.push(format!(
                    "MAIN LOOP STALLED in {}",
                    plain(&now["main_stage"])
                ));
            }
            if now["display_frames"] == p["now"]["display_frames"] {
                notes.push(format!(
                    "DISPLAY STALLED in {}",
                    plain(&now["display_stage"])
                ));
            }
        }
    }
    let uptime_s = now["uptime_s"].as_u64().unwrap_or(0);
    let fetch_age =
        uptime_s.saturating_sub(now["last_fetch_end_s"].as_u64().unwrap_or(0));
    if now["fetch_started"].as_u64().unwrap_or(0) > 0 && fetch_age > 300 {
        notes.push(format!(
            "NO FETCH FOR {fetch_age}s (in {})",
            plain(&now["worker_stage"])
        ));
    }

    let wifi = if now["wifi_connected"].as_u64() == Some(1) {
        "up"
    } else {
        "DOWN"
    };
    let mut line = format!(
        "up {}m  frames main={} disp={}  fetch ok={} err={} last={}/{}ms  wifi={wifi}  \
         int free={} big={}  psram free={} big={}",
        d["uptime_ms"].as_u64().unwrap_or(0) / 60_000,
        now["main_frames"],
        now["display_frames"],
        now["fetch_ok"],
        now["fetch_err"],
        kb(&now["last_fetch_bytes"]),
        now["last_fetch_ms"],
        kb(&heap["internal_free"]),
        kb(&heap["internal_largest"]),
        kb(&heap["psram_free"]),
        kb(&heap["psram_largest"]),
    );
    if !notes.is_empty() {
        line.push_str("  !! ");
        line.push_str(&notes.join("; "));
    }
    line
}

/// A JSON string without its quotes; other values as JSON.
fn plain(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

fn kb(v: &Value) -> String {
    v.as_f64()
        .map_or_else(|| "?".into(), |n| format!("{:.0}K", n / 1024.0))
}

/// Download the device's coredump, with a copy of the ELF beside it.
fn save_coredump(opts: &Options, name: &str) -> Result<PathBuf> {
    let dump = opts.out.join(format!("{name}.bin"));
    let mut response = ota::agent(Duration::from_secs(60))
        .get(&format!("http://{}/api/coredump", opts.ip))
        .call()?;
    if !response.status().is_success() {
        bail!("HTTP {}", response.status());
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_vec()?;
    std::fs::write(&dump, bytes)?;
    std::fs::copy(&opts.elf, dump.with_extension("elf"))
        .context("couldn't copy the ELF next to the coredump")?;
    Ok(dump)
}
