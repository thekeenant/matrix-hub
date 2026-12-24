//! Runs a Rhai script someone sent. The whole script runs once per frame,
//! onto a black screen. It finds these variables:
//!
//! - `t`: seconds since it started, `dt`: seconds since the last frame
//! - `state`: a map that keeps its contents between frames
//! - `weather`: `temperature`, `high`, `low`, `summary`, `sky`, `is_day` and
//!   `is_wet`, or `()` while there is no forecast
//! - `trains`: a list of `route`, `direction`, `destination` and `minutes`
//!
//! and the drawing functions in [`drawing::register`]. It can't reach anything
//! else. It has a thread of its own: a slow script only slows itself down, and
//! one that runs too long is stopped.

pub mod drawing;
pub mod program;

use crate::apps::message::draw_line;
use crate::apps::mta::MtaApp;
use crate::apps::{App, Frame};
use crate::buffer::Framebuffer;
use crate::config::HEIGHT;
use crate::control::ScriptReport;
use anyhow::{Context, Result, ensure};
use embedded_graphics::mono_font::ascii::FONT_7X13;
use embedded_graphics::pixelcolor::Rgb888;
use embedded_graphics::prelude::*;
use program::{Data, Input, Program};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub const MAX_SOURCE_BYTES: usize = 16 * 1024;
/// How long to wait for the first frame of a new script
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// How often scripts get fresh train and weather values
const DATA_INTERVAL_MS: f32 = 1000.0;
/// How often the frame rate is counted
const RATE_INTERVAL_MS: f32 = 1000.0;

/// What scripts need from the platform.
#[derive(Clone, Copy, Debug)]
pub struct Platform {
    /// Supplies the trains and the weather
    pub new_trains: fn() -> MtaApp,
    /// Runs a job on a new thread. Scripts need about 32KB of stack.
    pub spawn: fn(Box<dyn FnOnce() + Send>) -> Result<()>,
}

/// A script that has been checked.
#[derive(Clone, Debug)]
pub struct Script {
    source: Arc<str>,
    platform: Platform,
}

impl Script {
    /// Run the first frame, so whoever sent the script hears about mistakes.
    pub fn check(source: &str, platform: Platform) -> Result<Self> {
        ensure!(
            source.len() <= MAX_SOURCE_BYTES,
            "The script is longer than {MAX_SOURCE_BYTES} bytes"
        );
        let script = Self {
            source: source.into(),
            platform,
        };
        let (done, outcome) = mpsc::channel();
        let source = Arc::clone(&script.source);
        (platform.spawn)(Box::new(move || {
            let first = |mut p: Program| p.run(Input::default());
            // Nobody listens any more if it took too long
            let _ = done.send(Program::compile(&source).and_then(first));
        }))?;
        outcome
            .recv_timeout(START_TIMEOUT)
            .context("The script didn't start")??;
        Ok(script)
    }

    /// Run it from the start.
    pub fn open(&self) -> RunningScript {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (input, inputs) = mpsc::sync_channel(1);
        let source = Arc::clone(&self.source);
        let output = Arc::clone(&shared);
        let job = Box::new(move || {
            if let Err(e) = draw_frames(&source, &inputs, &output) {
                lock(&output).error = Some(format!("{e:#}"));
            }
        });
        if let Err(e) = (self.platform.spawn)(job) {
            lock(&shared).error = Some(format!("{e:#}"));
        }
        // Fetching takes memory and network, so only for scripts that ask
        let uses_data = ["weather", "trains"]
            .iter()
            .any(|name| self.source.contains(name));
        RunningScript {
            shared,
            input,
            trains: uses_data.then(self.platform.new_trains),
            waiting_ms: 0.0,
            data_age_ms: DATA_INTERVAL_MS,
            rate_age_ms: 0.0,
            fps: 0,
        }
    }
}

/// The script's thread: a frame for every input, until the app is closed.
fn draw_frames(
    source: &str,
    inputs: &Receiver<Input>,
    output: &Mutex<Shared>,
) -> Result<()> {
    let mut program = Program::compile(source)?;
    for input in inputs {
        program.run(input)?;
        let mut canvas = program.canvas.borrow_mut();
        let mut shared = lock(output);
        std::mem::swap(&mut canvas.pixels, &mut shared.frame.pixels);
        shared.frames += 1;
    }
    Ok(())
}

/// What a script's thread hands to the main loop.
#[derive(Default)]
struct Shared {
    frame: Framebuffer,
    /// Frames drawn since they were last counted
    frames: u32,
    /// Why the script stopped
    error: Option<String>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct RunningScript {
    shared: Arc<Mutex<Shared>>,
    /// Dropping it ends the thread
    input: SyncSender<Input>,
    /// Fetches the trains and the weather, if the script uses them
    trains: Option<MtaApp>,
    /// Time since the script last took an input
    waiting_ms: f32,
    data_age_ms: f32,
    rate_age_ms: f32,
    fps: u32,
}

impl RunningScript {
    fn fresh_data(&self) -> Option<Data> {
        let trains = self.trains.as_ref()?;
        (self.data_age_ms >= DATA_INTERVAL_MS).then(|| Data {
            weather: trains.weather().cloned(),
            stations: trains.stations().to_vec(),
        })
    }

    fn count_frames(&mut self, dt_ms: f32) {
        self.rate_age_ms += dt_ms;
        if self.rate_age_ms >= RATE_INTERVAL_MS {
            let frames = std::mem::take(&mut lock(&self.shared).frames);
            let rate = frames as f32 * 1000.0 / self.rate_age_ms;
            self.fps = rate.round() as u32;
            self.rate_age_ms = 0.0;
        }
    }
}

impl App for RunningScript {
    fn update(&mut self, frame: &Frame) {
        if let Some(trains) = &mut self.trains {
            trains.update(frame);
        }
        self.count_frames(frame.dt_ms);
        self.waiting_ms += frame.dt_ms;
        self.data_age_ms += frame.dt_ms;
        let input = Input {
            dt_ms: self.waiting_ms,
            data: self.fresh_data(),
        };
        let has_data = input.data.is_some();
        // If it is still busy with the last one, it gets this time later
        if self.input.try_send(input).is_ok() {
            self.waiting_ms = 0.0;
            if has_data {
                self.data_age_ms = 0.0;
            }
        }
    }

    fn draw(&self, fb: &mut Framebuffer) {
        let shared = lock(&self.shared);
        if shared.error.is_some() {
            let middle = Point::new(0, HEIGHT as i32 / 2);
            draw_line(fb, "Script stopped", &FONT_7X13, middle, Rgb888::RED);
        } else {
            fb.pixels.copy_from_slice(&shared.frame.pixels);
        }
    }

    fn script_report(&self) -> Option<ScriptReport> {
        Some(ScriptReport {
            fps: self.fps,
            error: lock(&self.shared).error.clone(),
        })
    }
}

#[cfg(test)]
pub mod tests;
