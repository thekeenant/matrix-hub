//! Updating a device over WiFi (`POST /api/ota`).

use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::repo;

/// How long to wait for the device to come back on the new version
const COME_BACK_TIMEOUT: Duration = Duration::from_secs(120);

/// Upload the release build. The device installs it into its spare slot
/// and restarts into it; if it doesn't come up healthy (WiFi + 60s
/// running), the device rolls back to the previous firmware on its own.
pub fn deploy(ip: &str) -> Result<()> {
    let password = repo::setting("OTA_PASSWORD")
        .context("no OTA_PASSWORD in the environment or .env")?;
    let version = repo::version()?;
    let elf = repo::release_elf();

    let image = std::env::temp_dir().join(format!("matrix-hub-{version}.bin"));
    repo::run(
        Command::new("espflash")
            .args(["save-image", "--chip", "esp32s3", "--flash-size", "8mb"])
            .arg(&elf)
            .arg(&image),
    )?;
    let bytes = std::fs::read(&image)?;
    let _ = std::fs::remove_file(&image);
    repo::keep_elf(&elf)?;

    println!("Uploading {version} ({} bytes) to {ip}...", bytes.len());
    let agent = agent(Duration::from_secs(300));
    let mut response = agent
        .post(&format!("http://{ip}/api/ota"))
        .header("Authorization", &format!("Bearer {password}"))
        .header("Content-Type", "application/octet-stream")
        .send(&bytes[..])
        .with_context(|| format!("couldn't reach the device at {ip}"))?;
    let body = response.body_mut().read_to_string().unwrap_or_default();
    if !response.status().is_success() {
        bail!(
            "the device refused the update ({}): {body}",
            response.status()
        );
    }
    println!("{}", body.trim());

    println!("Waiting for the device to come back...");
    wait_for_version(ip, &version)
}

fn wait_for_version(ip: &str, version: &str) -> Result<()> {
    let agent = agent(Duration::from_secs(3));
    let started = Instant::now();
    while started.elapsed() < COME_BACK_TIMEOUT {
        std::thread::sleep(Duration::from_secs(2));
        let Ok(debug) = fetch_debug(&agent, ip) else {
            continue;
        };
        let firmware = &debug["firmware"];
        let running = firmware["git"].as_str().unwrap_or("?");
        println!(
            "Running {running} from {} ({})",
            firmware["running_slot"].as_str().unwrap_or("?"),
            firmware["state"].as_str().unwrap_or("?"),
        );
        if running == version {
            println!(
                "Done. It confirms itself after 60s healthy; otherwise it rolls back."
            );
            return Ok(());
        }
    }
    bail!("the device didn't report {version}; check http://{ip}/api/debug")
}

/// An HTTP client that reports error statuses as responses, not errors.
pub fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .new_agent()
}

/// The device's `/api/debug` snapshot.
pub fn fetch_debug(agent: &ureq::Agent, ip: &str) -> Result<serde_json::Value> {
    let text = agent
        .get(&format!("http://{ip}/api/debug"))
        .call()?
        .body_mut()
        .read_to_string()?;
    Ok(serde_json::from_str(&text)?)
}
