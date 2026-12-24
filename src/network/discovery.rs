//! Announces the sign on the local network over mDNS, as `matrix-hub.local`
//! and as a `_matrix-hub._tcp` service, so nothing needs its IP address.

use anyhow::{Context, Result};
use esp_idf_svc::mdns::EspMdns;

const NAME: &str = "matrix-hub";

/// The sign is announced until the returned handle is dropped.
pub fn announce() -> Result<EspMdns> {
    let mut mdns = EspMdns::take().context("Failed to start mDNS")?;
    mdns.set_hostname(NAME)?;
    mdns.set_instance_name("Matrix Hub")?;
    mdns.add_service(Some(NAME), "_matrix-hub", "_tcp", 80, &[])?;
    Ok(mdns)
}
