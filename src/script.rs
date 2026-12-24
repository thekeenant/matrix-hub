//! Threads for scripts. See [`matrix_hub_core::apps::script`].

use anyhow::{Context, Result};
use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::task::thread::{MallocCap, ThreadSpawnConfiguration};
use matrix_hub_core::apps::script::Platform;

/// Scripts nest deeply: 16KB was not enough for a loop in a loop
const STACK_BYTES: usize = 64 * 1024;

pub const PLATFORM: Platform = Platform {
    new_trains: crate::mta::new_app,
    spawn,
};

/// On the core the main loop doesn't use, below the display thread, with a
/// stack in PSRAM: internal RAM doesn't have this much to spare.
fn spawn(job: Box<dyn FnOnce() + Send>) -> Result<()> {
    ThreadSpawnConfiguration {
        pin_to_core: Some(Core::Core1),
        priority: 4,
        stack_alloc_caps: MallocCap::Spiram | MallocCap::Cap8bit,
        ..Default::default()
    }
    .set()
    .context("Failed to configure the script's thread")?;
    let spawned = std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(job);
    ThreadSpawnConfiguration::default()
        .set()
        .context("Failed to reset thread config")?;
    spawned.context("No memory for another script")?;
    Ok(())
}
