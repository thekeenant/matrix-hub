//! Runs a Rhai script someone sent. The whole script runs once per frame,
//! onto a black screen. It finds these variables:
//!
//! - `t`: seconds since it started, `dt`: seconds since the last frame
//! - `state`: a map that keeps its contents between frames
//! - `weather`: `temperature`, `high`, `low`, `summary`, `sky`, `is_day` and
//!   `is_wet`, or `()` while there is no forecast
//! - `trains`: a list of `route`, `direction`, `destination` and `minutes`
//!
//! and the drawing functions in [`register_drawing`]. It can't reach anything
//! else, and a script that runs too long is stopped.

use crate::apps::formula::Formula;
use crate::apps::message::{draw_line, plain, text_width};
use crate::apps::mta::MtaApp;
use crate::apps::mta::render::resolve_destination;
use crate::apps::{App, Frame};
use crate::buffer::Framebuffer;
use crate::config::{HEIGHT, WIDTH};
use crate::control::parse_color;
use anyhow::{Result, anyhow, ensure};
use embedded_graphics::mono_font::MonoFont;
use embedded_graphics::mono_font::ascii::{FONT_5X8, FONT_7X13, FONT_10X20};
use embedded_graphics::pixelcolor::Rgb888;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{
    Circle, Line, PrimitiveStyle, Rectangle, StyledDrawable,
};
use rhai::packages::{
    ArithmeticPackage, BasicArrayPackage, BasicMapPackage, BasicMathPackage,
    LogicPackage, MoreStringPackage, Package,
};
use rhai::{AST, Array, Dynamic, Engine, EvalAltResult, Map, Scope};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const MAX_SOURCE_BYTES: usize = 16 * 1024;
/// A frame that takes longer than this ends the script. Buttons and remote
/// control wait for it, and the watchdog reboots the sign after 10 seconds.
const LONGEST_FRAME: Duration = Duration::from_millis(500);
/// How often to look at the clock, in script operations
const CLOCK_CHECK: u64 = 128;
/// How often scripts get fresh train and weather values
const DATA_INTERVAL_MS: f32 = 1000.0;
/// Shapes further out than this are cut off, so a huge one costs nothing
const FAR: i32 = 256;

type Canvas = Rc<RefCell<Framebuffer>>;
type Outcome<T = ()> = std::result::Result<T, Box<EvalAltResult>>;

/// Clones share the compiled script, but start over.
#[derive(Clone)]
struct Program {
    engine: Rc<Engine>,
    ast: AST,
    canvas: Canvas,
    deadline: Rc<Cell<Instant>>,
    new_trains: Option<fn() -> MtaApp>,
}

pub struct Script {
    program: Program,
    scope: Scope<'static>,
    /// Fetches the trains and the weather, if the script uses them
    trains: Option<MtaApp>,
    data_age_ms: f32,
    elapsed_ms: f32,
    /// Why it stopped
    error: Option<String>,
}

impl std::fmt::Debug for Script {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Script({:?})", self.program.ast.source())
    }
}

impl Script {
    /// Compile a script and run its first frame, so whoever sent it hears
    /// about mistakes. `new_trains` supplies the trains and the weather.
    pub fn start(source: &str, new_trains: fn() -> MtaApp) -> Result<Self> {
        ensure!(
            source.len() <= MAX_SOURCE_BYTES,
            "The script is longer than {MAX_SOURCE_BYTES} bytes"
        );
        let canvas = Canvas::default();
        let deadline = Rc::new(Cell::new(Instant::now()));
        let engine = engine(&canvas, &deadline);
        let ast = engine.compile(source).map_err(|e| anyhow!("{e}"))?;
        // Fetching takes memory and network, so only for scripts that ask
        let uses_data = source.contains("weather") || source.contains("trains");
        let mut script = Self::new(Program {
            engine: Rc::new(engine),
            ast,
            canvas,
            deadline,
            new_trains: uses_data.then_some(new_trains),
        });
        script.run(0.0);
        match script.error {
            Some(error) => Err(anyhow!(error)),
            None => Ok(script),
        }
    }

    fn new(program: Program) -> Self {
        let mut scope = Scope::new();
        scope
            .push("t", 0.0f32)
            .push("dt", 0.0f32)
            .push("state", Map::new())
            .push_dynamic("weather", Dynamic::UNIT)
            .push("trains", Array::new());
        Self {
            trains: program.new_trains.map(|new| new()),
            program,
            scope,
            data_age_ms: DATA_INTERVAL_MS,
            elapsed_ms: 0.0,
            error: None,
        }
    }

    /// The same script from its beginning.
    pub fn restarted(&self) -> Self {
        Self::new(self.program.clone())
    }

    fn run(&mut self, dt_ms: f32) {
        self.elapsed_ms += dt_ms;
        self.scope.set_value("t", self.elapsed_ms / 1000.0);
        self.scope.set_value("dt", dt_ms / 1000.0);
        self.program.canvas.borrow_mut().clear();
        self.program.deadline.set(Instant::now() + LONGEST_FRAME);
        let variables = self.scope.len();
        let outcome = self
            .program
            .engine
            .run_ast_with_scope(&mut self.scope, &self.program.ast);
        // What the script declared itself is gone in the next frame
        self.scope.rewind(variables);
        self.error = outcome.err().map(|e| describe(&e));
    }

    fn refresh_data(&mut self, frame: &Frame) {
        let Some(trains) = &mut self.trains else {
            return;
        };
        trains.update(frame);
        self.data_age_ms += frame.dt_ms;
        if self.data_age_ms >= DATA_INTERVAL_MS {
            self.data_age_ms = 0.0;
            self.scope.set_value("weather", weather(trains));
            self.scope.set_value("trains", arrivals(trains));
        }
    }
}

fn describe(error: &EvalAltResult) -> String {
    match error {
        EvalAltResult::ErrorTerminated(..) => format!(
            "The script took longer than {} ms for one frame",
            LONGEST_FRAME.as_millis()
        ),
        _ => error.to_string(),
    }
}

impl App for Script {
    fn update(&mut self, frame: &Frame) {
        if self.error.is_some() {
            return;
        }
        self.refresh_data(frame);
        self.run(frame.dt_ms);
        if let Some(error) = &self.error {
            log::warn!("Script stopped: {error}");
        }
    }

    fn draw(&self, fb: &mut Framebuffer) {
        if self.error.is_some() {
            let middle = Point::new(0, HEIGHT as i32 / 2);
            draw_line(fb, "Script stopped", &FONT_7X13, middle, Rgb888::RED);
            return;
        }
        fb.pixels
            .copy_from_slice(&self.program.canvas.borrow().pixels);
    }
}

fn weather(trains: &MtaApp) -> Dynamic {
    trains.weather().map_or(Dynamic::UNIT, |forecast| {
        Dynamic::from_map(Map::from([
            ("temperature".into(), forecast.temperature.into()),
            ("high".into(), forecast.high.into()),
            ("low".into(), forecast.low.into()),
            ("summary".into(), forecast.summary.clone().into()),
            ("sky".into(), forecast.sky.name().into()),
            ("is_day".into(), forecast.is_day.into()),
            ("is_wet".into(), forecast.is_wet.into()),
        ]))
    })
}

fn arrivals(trains: &MtaApp) -> Array {
    let platforms = trains.stations().iter().flat_map(|s| s.state.platforms());
    platforms
        .flat_map(|platform| {
            platform.trains.iter().map(|train| {
                let destination =
                    resolve_destination(train, &platform.direction);
                let minutes = (train.arrives_in_secs / 60) as i32;
                Dynamic::from_map(Map::from([
                    ("route".into(), train.route.clone().into()),
                    ("direction".into(), platform.direction.clone().into()),
                    ("destination".into(), destination.into()),
                    ("minutes".into(), minutes.into()),
                ]))
            })
        })
        .collect()
}

fn engine(canvas: &Canvas, deadline: &Rc<Cell<Instant>>) -> Engine {
    let mut engine = Engine::new_raw();
    engine
        .register_global_module(ArithmeticPackage::new().as_shared_module())
        .register_global_module(LogicPackage::new().as_shared_module())
        .register_global_module(BasicMathPackage::new().as_shared_module())
        .register_global_module(BasicArrayPackage::new().as_shared_module())
        .register_global_module(BasicMapPackage::new().as_shared_module())
        .register_global_module(MoreStringPackage::new().as_shared_module());
    // The main loop's stack and the sign's memory are small
    engine
        .set_max_expr_depths(24, 16)
        .set_max_call_levels(6)
        .set_max_variables(64)
        .set_max_functions(32)
        .set_max_string_size(1024)
        .set_max_array_size(2048)
        .set_max_map_size(256);
    let deadline = Rc::clone(deadline);
    engine.on_progress(move |operations| {
        let late =
            operations % CLOCK_CHECK == 0 && Instant::now() > deadline.get();
        late.then_some(Dynamic::UNIT)
    });
    register_drawing(&mut engine, canvas);
    engine
}

/// Everything a script can draw with. Positions are pixels from the top left,
/// whole or not; colors are `"#rrggbb"`, `rgb(r, g, b)` from 0 to 255 or
/// `hsv(h, s, v)` from 0 to 1.
fn register_drawing(engine: &mut Engine, canvas: &Canvas) {
    engine.register_fn("rgb", |r: Dynamic, g: Dynamic, b: Dynamic| {
        let part =
            |v: &Dynamic| Outcome::Ok(number(v)?.clamp(0.0, 255.0) as u8);
        Outcome::Ok(packed(Rgb888::new(part(&r)?, part(&g)?, part(&b)?)))
    });
    engine.register_fn("hsv", |h: Dynamic, s: Dynamic, v: Dynamic| {
        Outcome::Ok(packed(hsv(number(&h)?, number(&s)?, number(&v)?)))
    });
    engine.register_fn("text_width", |text: &str| text_width(text, &FONT_5X8));

    let fb = Rc::clone(canvas);
    engine.register_fn("fill", move |c: Dynamic| {
        let color = color(&c)?;
        fb.borrow_mut().pixels.fill(color);
        Outcome::Ok(())
    });
    let fb = Rc::clone(canvas);
    engine.register_fn("pixel", move |x: Dynamic, y: Dynamic, c: Dynamic| {
        let pixel = Pixel(point(&x, &y)?, color(&c)?);
        let _ = pixel.draw(&mut *fb.borrow_mut());
        Outcome::Ok(())
    });
    for (name, font) in [
        ("text", &FONT_5X8),
        ("medium_text", &FONT_7X13),
        ("big_text", &FONT_10X20),
    ] {
        register_text(engine, canvas, name, font);
    }
    register_shapes(engine, canvas);
    let fb = Rc::clone(canvas);
    engine.register_fn(
        "paint",
        move |t: Dynamic, h: &str, s: &str, v: &str| {
            paint(&mut fb.borrow_mut(), number(&t)?, [h, s, v])
                .map_err(|e| format!("{e:#}").into())
                .and_then(|()| Outcome::Ok(()))
        },
    );
}

/// `text(x, y, text, color)`, with its top left corner at `x`, `y`.
fn register_text(
    engine: &mut Engine,
    canvas: &Canvas,
    name: &str,
    font: &'static MonoFont<'static>,
) {
    let fb = Rc::clone(canvas);
    let draw = move |x: Dynamic, y: Dynamic, text: Dynamic, c: Dynamic| {
        let middle = Point::new(0, font.character_size.height as i32 / 2);
        let start = point(&x, &y)? + middle;
        let text = plain(&text.to_string());
        draw_line(&mut fb.borrow_mut(), &text, font, start, color(&c)?);
        Outcome::Ok(())
    };
    engine.register_fn(name, draw);
}

/// `line(x1, y1, x2, y2, color)`, and filled `rect(x, y, width, height,
/// color)` and `circle(center_x, center_y, radius, color)`.
fn register_shapes(engine: &mut Engine, canvas: &Canvas) {
    let fb = Rc::clone(canvas);
    engine.register_fn(
        "line",
        move |x1: Dynamic,
              y1: Dynamic,
              x2: Dynamic,
              y2: Dynamic,
              c: Dynamic| {
            let line = Line::new(point(&x1, &y1)?, point(&x2, &y2)?);
            let style = PrimitiveStyle::with_stroke(color(&c)?, 1);
            let _ = line.draw_styled(&style, &mut *fb.borrow_mut());
            Outcome::Ok(())
        },
    );
    let fb = Rc::clone(canvas);
    engine.register_fn(
        "rect",
        move |x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic, c: Dynamic| {
            let size = Size::new(length(&w)?, length(&h)?);
            let style = PrimitiveStyle::with_fill(color(&c)?);
            let _ = Rectangle::new(point(&x, &y)?, size)
                .draw_styled(&style, &mut *fb.borrow_mut());
            Outcome::Ok(())
        },
    );
    let fb = Rc::clone(canvas);
    engine.register_fn(
        "circle",
        move |x: Dynamic, y: Dynamic, r: Dynamic, c: Dynamic| {
            let diameter = (number(&r)? * 2.0).clamp(0.0, FAR as f32) as u32;
            let style = PrimitiveStyle::with_fill(color(&c)?);
            let _ = Circle::with_center(point(&x, &y)?, diameter)
                .draw_styled(&style, &mut *fb.borrow_mut());
            Outcome::Ok(())
        },
    );
}

/// `paint(t, hue, saturation, value)` colors every pixel from three formulas
/// of `x`, `y` and `t`, each giving 0 to 1. Hues wrap around.
fn paint(fb: &mut Framebuffer, t: f32, formulas: [&str; 3]) -> Result<()> {
    let [h, s, v] = formulas.map(|text| Formula::parse(text, t));
    let (h, s, v) = (h?, s?, v?);
    let mut stack = Vec::new();
    for (row, y) in fb.pixels.chunks_exact_mut(WIDTH as usize).zip(0u8..) {
        let y = f32::from(y);
        let [h, s, v] = [&h, &s, &v].map(|f| f.row(y, &mut stack));
        for (pixel, ((h, s), v)) in row.iter_mut().zip(h.iter().zip(s).zip(v)) {
            *pixel = hsv(*h, s, v);
        }
    }
    Ok(())
}

fn number(value: &Dynamic) -> Outcome<f32> {
    let whole = value.as_int().map(|v| v as f32);
    whole
        .or_else(|_| value.as_float())
        .map_err(|kind| format!("Expected a number, not {kind}").into())
}

fn coordinate(value: &Dynamic) -> Outcome<i32> {
    Ok((number(value)?.floor() as i32).clamp(-FAR * 8, FAR * 8))
}

fn length(value: &Dynamic) -> Outcome<u32> {
    Ok(coordinate(value)?.clamp(0, FAR) as u32)
}

fn point(x: &Dynamic, y: &Dynamic) -> Outcome<Point> {
    Ok(Point::new(coordinate(x)?, coordinate(y)?))
}

fn color(value: &Dynamic) -> Outcome<Rgb888> {
    if let Ok(packed) = value.as_int() {
        let [_, r, g, b] = packed.to_be_bytes();
        return Ok(Rgb888::new(r, g, b));
    }
    parse_color(&value.to_string()).map_err(|e| e.to_string().into())
}

/// The number scripts pass around as a color.
fn packed(color: Rgb888) -> i32 {
    i32::from_be_bytes([0, color.r(), color.g(), color.b()])
}

fn hsv(hue: f32, saturation: f32, value: f32) -> Rgb888 {
    let s = saturation.clamp(0.0, 1.0);
    let v = value.clamp(0.0, 1.0) * 255.0;
    let sixths = (hue - hue.floor()) * 6.0;
    // How far each channel is from the hue, from 0 to 1
    let channel = |offset: f32| {
        let k = offset + sixths;
        let k = if k >= 6.0 { k - 6.0 } else { k };
        (v * s.mul_add(-k.min(4.0 - k).clamp(0.0, 1.0), 1.0)) as u8
    };
    Rgb888::new(channel(5.0), channel(3.0), channel(1.0))
}

#[cfg(test)]
mod tests;
