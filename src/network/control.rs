//! Remote control endpoints: `/api/control`, `/api/picture` and `/api/script`. What they
//! accept is defined in [`matrix_hub_core::control`].

use anyhow::{anyhow, Context, Result};
use esp_idf_svc::http::server::{EspHttpConnection, EspHttpServer, Request};
use esp_idf_svc::http::Method;
use esp_idf_svc::io::Write;
use matrix_hub_core::apps::{picture, script};
use matrix_hub_core::control::{
    self, Command, ScriptRequest, StatusBoard, MAX_COMMAND_BYTES,
};
use matrix_hub_core::net::auth::bearer_matches;
use matrix_hub_core::net::body::BodyCollector;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::Duration;

/// Must be presented as `Authorization: Bearer <token>`. Separate from the
/// OTA password, so whoever controls the screen can't replace the firmware.
const CONTROL_TOKEN: &str = dotenvy_macro::dotenv!("CONTROL_TOKEN");

/// The main loop starts a script within a frame or two
const SCRIPT_START_TIMEOUT: Duration = Duration::from_secs(5);

pub fn register(
    server: &mut EspHttpServer<'static>,
    commands: Sender<Command>,
    status: Arc<StatusBoard>,
) -> Result<()> {
    let board = Arc::clone(&status);
    server.fn_handler("/api/control", Method::Get, move |request| {
        let body = board.to_json(crate::storage::brightness())?;
        let headers = [
            ("Content-Type", "application/json"),
            ("Cache-Control", "no-store"),
        ];
        request
            .into_response(200, None, &headers)?
            .write_all(&body)?;
        Ok::<(), anyhow::Error>(())
    })?;

    let pictures = commands.clone();
    let scripts = commands.clone();
    server.fn_handler("/api/control", Method::Post, move |request| {
        handle(request, MAX_COMMAND_BYTES, |_, body| {
            let command = Command::parse(&body, status.latest().sent)?;
            carry_out(command, &commands)
        })
    })?;
    server.fn_handler("/api/picture", Method::Post, move |request| {
        handle(request, picture::MAX_BYTES, |uri, body| {
            carry_out(Command::parse_picture(uri, body)?, &pictures)
        })
    })?;
    server.fn_handler("/api/script", Method::Post, move |request| {
        handle(request, script::MAX_SOURCE_BYTES, |uri, body| {
            let (reply, answer) = mpsc::channel();
            let request = ScriptRequest {
                source: String::from_utf8(body)?,
                seconds: control::parse_seconds(uri)?,
                reply,
            };
            carry_out(Command::Script(request), &scripts)?;
            answer
                .recv_timeout(SCRIPT_START_TIMEOUT)
                .context("The script didn't start")?
        })
    })?;
    Ok(())
}

/// Check the token, read the request and `run` it. The answer says what was wrong if it isn't valid.
fn handle(
    mut request: Request<&mut EspHttpConnection>,
    max_bytes: usize,
    run: impl FnOnce(&str, Vec<u8>) -> Result<()>,
) -> Result<()> {
    let (status, answer) =
        if bearer_matches(request.header("Authorization"), CONTROL_TOKEN) {
            let uri = request.uri().to_string();
            let outcome = read_body(&mut request, max_bytes)
                .and_then(|body| run(&uri, body));
            match outcome {
                Ok(()) => (200, "OK".to_string()),
                Err(e) => (400, format!("{e:#}")),
            }
        } else {
            (401, "Unauthorized".to_string())
        };
    request
        .into_status_response(status)?
        .write_all(answer.as_bytes())?;
    Ok(())
}

fn read_body(
    request: &mut Request<&mut EspHttpConnection>,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    let length = request
        .header("Content-Length")
        .and_then(|len| len.parse().ok());
    let mut body = BodyCollector::new(length, max_bytes)?;
    let mut buf = [0u8; 1024];
    loop {
        let n = request
            .read(&mut buf)
            .map_err(|e| anyhow!("Read failed: {e:?}"))?;
        if n == 0 {
            return body.finish();
        }
        body.push(&buf[..n])?;
    }
}

fn carry_out(command: Command, commands: &Sender<Command>) -> Result<()> {
    if let Command::Brightness(level) = command {
        // The display thread picks the new level up from the config
        return crate::storage::update_config(|config| {
            config.brightness = level.into();
        });
    }
    commands
        .send(command)
        .map_err(|_| anyhow!("The main loop is gone"))
}
