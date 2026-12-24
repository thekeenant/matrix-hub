//! Remote control: what a request may ask the sign to do.
//!
//! `POST /api/control` takes one JSON [`Command`]; `POST /api/picture` takes
//! raw frames and `POST /api/script` a script. All are checked here, on the server's thread, so the sender
//! hears about a mistake; the main loop then carries them out
//! ([`crate::apps::manager::AppManager::control`]).

use crate::apps::message::Message;
use crate::apps::mta;
use crate::apps::picture::Picture;
use crate::apps::script::{Platform, Script};
use anyhow::{Context, Result, bail, ensure};
use embedded_graphics::pixelcolor::Rgb888;
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, PoisonError};

/// Longest accepted JSON command
pub const MAX_COMMAND_BYTES: usize = 2048;
/// Longest accepted message, in characters
const MAX_MESSAGE_CHARS: usize = 200;
/// Longest time a request can hold the screen: a day
const MAX_SECONDS: u32 = 24 * 60 * 60;

/// The screen name of a picture that was sent
pub const PICTURE: &str = "picture";
/// The screen name of a script that was sent
pub const SCRIPT: &str = "script";

/// The built-in apps, by the names requests use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppId {
    Trains,
    Plasma,
    Particles,
    Settings,
}

impl AppId {
    const ALL: [Self; 4] =
        [Self::Trains, Self::Plasma, Self::Particles, Self::Settings];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Trains => "trains",
            Self::Plasma => "plasma",
            Self::Particles => "particles",
            Self::Settings => "settings",
        }
    }
}

/// One screen of the trains app, held still.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pin {
    Weather,
    Route(&'static str),
}

#[derive(Debug)]
pub enum Show {
    App(AppId),
    Pinned(Pin),
    Message(Message),
    /// A new picture, which joins the rotation
    Picture(Picture),
    /// A new script, which joins the rotation too
    Script(Script),
    /// The picture or script in the rotation, by its name
    Latest(&'static str),
}

impl Show {
    /// What to call it in [`Status`].
    pub fn name(&self) -> &'static str {
        match self {
            Self::App(app) => app.name(),
            Self::Pinned(Pin::Weather) => "weather",
            Self::Pinned(Pin::Route(route)) => route,
            Self::Message(_) => "message",
            Self::Picture(_) => PICTURE,
            Self::Script(_) => SCRIPT,
            Self::Latest(name) => name,
        }
    }
}

#[derive(Debug)]
pub enum Command {
    /// Show something for a while, or until told otherwise
    Show { show: Show, seconds: Option<u32> },
    /// Go back to whatever the sign was doing
    Normal,
    /// LED brightness, saved like the one in the web UI
    Brightness(u8),
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Screen {
        name: String,
        seconds: Option<u32>,
    },
    Message {
        text: String,
        color: Option<String>,
        seconds: Option<u32>,
    },
    Brightness {
        level: u8,
    },
    Normal,
}

impl Command {
    /// `sent`: the name of the picture or script to go back to, if any.
    pub fn parse(body: &[u8], sent: Option<&'static str>) -> Result<Self> {
        let request =
            serde_json::from_slice(body).context("Not a valid command")?;
        Ok(match request {
            Request::Screen { name, seconds } => Self::Show {
                show: screen(&name, sent)?,
                seconds: check_seconds(seconds)?,
            },
            Request::Message {
                text,
                color,
                seconds,
            } => Self::Show {
                show: Show::Message(message(&text, color.as_deref())?),
                seconds: check_seconds(seconds)?,
            },
            Request::Brightness { level } => {
                ensure!(level > 0, "Brightness goes from 1 to 255");
                Self::Brightness(level)
            }
            Request::Normal => Self::Normal,
        })
    }

    /// A script from `/api/script?seconds=60`.
    pub fn parse_script(
        uri: &str,
        source: &[u8],
        platform: Platform,
    ) -> Result<Self> {
        let seconds = parse_seconds(uri)?;
        let source = std::str::from_utf8(source).context("Not text")?;
        let show = Show::Script(Script::check(source, platform)?);
        Ok(Self::Show { show, seconds })
    }

    /// Raw frames for `/api/picture?frame_ms=200&seconds=60`.
    pub fn parse_picture(uri: &str, frames: Vec<u8>) -> Result<Self> {
        let frame_ms = query(uri, "frame_ms")?.unwrap_or(200);
        Ok(Self::Show {
            show: Show::Picture(Picture::new(frames, frame_ms)?),
            seconds: parse_seconds(uri)?,
        })
    }
}

/// `?seconds=60`: how long a picture or script stays on.
fn parse_seconds(uri: &str) -> Result<Option<u32>> {
    check_seconds(query(uri, "seconds")?)
}

/// Every name a "screen" request accepts.
pub fn screen_names(sent: Option<&'static str>) -> Vec<&'static str> {
    let apps = AppId::ALL.iter().map(|app| app.name());
    apps.chain(["weather"])
        .chain(mta::routes_shown())
        .chain(sent)
        .collect()
}

fn screen(name: &str, sent: Option<&'static str>) -> Result<Show> {
    let same = |known: &str| known.eq_ignore_ascii_case(name);
    if let Some(app) = AppId::ALL.into_iter().find(|app| same(app.name())) {
        return Ok(Show::App(app));
    }
    if same("weather") {
        return Ok(Show::Pinned(Pin::Weather));
    }
    if let Some(sent) = sent.filter(|sent| same(sent)) {
        return Ok(Show::Latest(sent));
    }
    match mta::routes_shown().find(|route| same(route)) {
        Some(route) => Ok(Show::Pinned(Pin::Route(route))),
        None => bail!(
            "No screen named {name:?}; there are {}",
            screen_names(sent).join(", ")
        ),
    }
}

fn message(text: &str, color: Option<&str>) -> Result<Message> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(!text.is_empty(), "The message is empty");
    ensure!(
        text.chars().count() <= MAX_MESSAGE_CHARS,
        "The message is longer than {MAX_MESSAGE_CHARS} characters"
    );
    let color = color.map_or(Ok(Rgb888::new(255, 255, 255)), parse_color)?;
    Ok(Message::new(&text, color))
}

/// "#rrggbb"
pub(crate) fn parse_color(color: &str) -> Result<Rgb888> {
    let value = color
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6)
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .with_context(|| format!("Bad color {color:?}, use #rrggbb"))?;
    let [_, r, g, b] = value.to_be_bytes();
    Ok(Rgb888::new(r, g, b))
}

fn check_seconds(seconds: Option<u32>) -> Result<Option<u32>> {
    let fits = seconds.is_none_or(|s| (1..=MAX_SECONDS).contains(&s));
    ensure!(fits, "seconds goes from 1 to {MAX_SECONDS}");
    Ok(seconds)
}

/// A number from the query string, if it's there.
fn query(uri: &str, key: &str) -> Result<Option<u32>> {
    let params = uri.split_once('?').map_or("", |(_, params)| params);
    params
        .split('&')
        .filter_map(|param| param.split_once('='))
        .find(|(name, _)| *name == key)
        .map(|(_, value)| {
            value
                .parse()
                .with_context(|| format!("Bad {key}: {value:?}"))
        })
        .transpose()
}

/// How the script on screen is doing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScriptReport {
    /// Frames it drew in the last second
    pub fps: u32,
    /// Why it stopped
    pub error: Option<String>,
}

/// What the sign is showing, for `GET /api/control`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Showing {
    /// A screen name or "message"
    pub showing: &'static str,
    /// Whether it covers the app the sign was on, which comes back after it
    pub requested: bool,
    /// Seconds until the sign moves on by itself
    pub seconds_left: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script: Option<ScriptReport>,
    /// The screen name of the picture or script in the rotation
    #[serde(skip)]
    pub sent: Option<&'static str>,
}

#[derive(Serialize)]
struct Status {
    #[serde(flatten)]
    showing: Showing,
    brightness: u8,
    screens: Vec<&'static str>,
}

/// The latest [`Showing`], written by the main loop for the server.
#[derive(Debug, Default)]
pub struct StatusBoard(Mutex<Showing>);

impl StatusBoard {
    pub fn publish(&self, showing: Showing) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = showing;
    }

    pub fn latest(&self) -> Showing {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn to_json(&self, brightness: u8) -> Result<Vec<u8>> {
        let showing = self.latest();
        Ok(serde_json::to_vec(&Status {
            brightness,
            screens: screen_names(showing.sent),
            showing,
        })?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::picture::FRAME_BYTES;
    use crate::apps::script::tests::PLATFORM;
    use googletest::prelude::*;

    /// A command as "name seconds", or the error
    fn parse(json: &str) -> String {
        describe(Command::parse(json.as_bytes(), None))
    }

    fn describe(command: anyhow::Result<Command>) -> String {
        match command {
            Ok(Command::Show { show, seconds }) => {
                format!("{} {seconds:?}", show.name())
            }
            Ok(other) => format!("{other:?}"),
            Err(e) => format!("error: {e:#}"),
        }
    }

    #[gtest]
    fn shows_any_screen_by_name() {
        for name in screen_names(None) {
            let json = format!(r#"{{"action":"screen","name":"{name}"}}"#);
            expect_that!(parse(&json), eq(&format!("{name} None")));
        }
        expect_that!(
            parse(r#"{"action":"screen","name":"Weather","seconds":60}"#),
            eq("weather Some(60)")
        );
        expect_that!(parse(r#"{"action":"screen","name":"g"}"#), eq("G None"));
        expect_that!(
            parse(r#"{"action":"screen","name":"Q"}"#),
            eq("error: No screen named \"Q\"; there are trains, plasma, \
                particles, settings, weather, E, G, 7")
        );
    }

    #[gtest]
    fn knows_the_picture_only_once_there_is_one() {
        let json = r#"{"action":"screen","name":"Picture"}"#;
        expect_that!(parse(json), starts_with("error: No screen named"));
        expect_that!(
            describe(Command::parse(json.as_bytes(), Some("picture"))),
            eq("picture None")
        );
        expect_that!(screen_names(Some("script")), contains(eq(&"script")));
    }

    #[gtest]
    fn shows_messages() {
        expect_that!(
            parse(
                r##"{"action":"message","text":"Dinner's ready","color":"#ffaa00","seconds":600}"##
            ),
            eq("message Some(600)")
        );
        expect_that!(
            parse(r#"{"action":"message","text":"hi"}"#),
            eq("message None")
        );
        let long = "x".repeat(MAX_MESSAGE_CHARS + 1);
        for bad in [
            r#"{"action":"message","text":" "}"#.to_string(),
            format!(r#"{{"action":"message","text":"{long}"}}"#),
            r#"{"action":"message","text":"hi","color":"red"}"#.to_string(),
            r##"{"action":"message","text":"hi","color":"#fff"}"##.to_string(),
            r##"{"action":"message","text":"hi","color":"#gggggg"}"##
                .to_string(),
        ] {
            expect_that!(parse(&bad), starts_with("error"), "{bad}");
        }
    }

    #[gtest]
    fn colors_are_red_green_blue() {
        expect_that!(parse_color("#ff8001"), ok(eq(&Rgb888::new(255, 128, 1))));
    }

    #[gtest]
    fn sets_brightness_and_returns_to_normal() {
        expect_that!(
            parse(r#"{"action":"brightness","level":20}"#),
            eq("Brightness(20)")
        );
        expect_that!(parse(r#"{"action":"normal"}"#), eq("Normal"));
        expect_that!(
            parse(r#"{"action":"brightness","level":0}"#),
            starts_with("error")
        );
    }

    #[gtest]
    fn refuses_anything_else() {
        for bad in [
            "",
            "[]",
            r#"{"action":"reboot"}"#,
            r#"{"action":"screen","name":"weather","second":5}"#,
            r#"{"action":"screen","name":"weather","seconds":0}"#,
            r#"{"action":"screen","name":"weather","seconds":86401}"#,
        ] {
            expect_that!(parse(bad), starts_with("error"), "{bad}");
        }
    }

    #[gtest]
    fn reads_picture_settings_from_the_address() {
        let picture = |uri: &str| {
            describe(Command::parse_picture(uri, vec![0; FRAME_BYTES]))
        };
        expect_that!(picture("/api/picture"), eq("picture None"));
        expect_that!(
            picture("/api/picture?frame_ms=100&seconds=30"),
            eq("picture Some(30)")
        );
        expect_that!(
            picture("/api/picture?seconds=soon"),
            starts_with("error: Bad seconds")
        );
        expect_that!(
            describe(Command::parse_picture("/api/picture", vec![0; 5])),
            starts_with("error")
        );
    }

    #[gtest]
    fn reads_scripts() {
        let script = |uri: &str, source: &[u8]| {
            describe(Command::parse_script(uri, source, PLATFORM))
        };
        expect_that!(
            script("/api/script?seconds=9", b"fill(1)"),
            eq("script Some(9)")
        );
        expect_that!(
            script("/api/script", b"\xff"),
            eq("error: Not text: \
            invalid utf-8 sequence of 1 bytes from index 0")
        );
        expect_that!(
            script("/api/script", b"nope()"),
            contains_substring("nope")
        );
    }

    #[gtest]
    fn reports_status_as_json() {
        let board = StatusBoard::default();
        board.publish(Showing {
            showing: "weather",
            requested: true,
            seconds_left: Some(42),
            script: None,
            sent: None,
        });
        expect_that!(
            String::from_utf8(board.to_json(50).unwrap()).unwrap(),
            eq(
                r#"{"showing":"weather","requested":true,"seconds_left":42,"brightness":50,"screens":["trains","plasma","particles","settings","weather","E","G","7"]}"#
            )
        );
    }
}
