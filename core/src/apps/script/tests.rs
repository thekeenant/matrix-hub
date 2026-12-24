use super::drawing::Canvas;
use super::*;
use crate::apps::mta::data::{Platform as TrainPlatform, StationData};
use crate::apps::mta::data::{StationState, Train};
use crate::apps::mta::render::ScrollMode;
use crate::apps::mta::{FeedSource, Fetcher};
use crate::input::Accel;
use crate::net::NetworkStatus;
use anyhow::anyhow;
use googletest::prelude::*;
use std::net::Ipv4Addr;

const RED: Rgb888 = Rgb888::RED;
const BLACK: Rgb888 = Rgb888::BLACK;

/// Answers every request with the same weather, so trains stay unknown.
struct Sunny;

impl FeedSource for Sunny {
    fn fetch(&mut self, url: &str) -> anyhow::Result<Vec<u8>> {
        ensure!(url.contains("open-meteo"), "no trains");
        Ok(br#"{
            "current": {"temperature_2m": 71.6, "weather_code": 0, "is_day": 1},
            "hourly": {"time": [], "temperature_2m": [],
                "precipitation_probability": [], "weather_code": []},
            "daily": {"temperature_2m_max": [80], "temperature_2m_min": [60]}
        }"#
        .to_vec())
    }

    fn min_minutes(&self) -> u32 {
        0
    }
}

fn fetch_now(mut fetcher: Fetcher) -> Box<dyn Send> {
    fetcher.run(&mut Sunny);
    Box::new(())
}

fn trains() -> MtaApp {
    MtaApp::new(fetch_now, ScrollMode::default)
}

fn frame(dt_ms: f32) -> Frame {
    Frame {
        dt_ms,
        network: NetworkStatus::Connected(Ipv4Addr::LOCALHOST),
        accel: Accel::default(),
    }
}

/// Runs scripts on ordinary threads.
pub const PLATFORM: Platform = Platform {
    new_trains: trains,
    spawn: |job| {
        std::thread::spawn(job);
        Ok(())
    },
};

const NO_THREADS: Platform = Platform {
    new_trains: trains,
    spawn: |_| Err(anyhow!("no memory")),
};

/// A script after its first frame.
fn start(source: &str) -> Program {
    let mut program = Program::compile(source).unwrap();
    program.run(Input::default()).unwrap();
    program
}

fn next(program: &mut Program, dt_ms: f32, data: Option<Data>) {
    program.run(Input { dt_ms, data }).unwrap();
}

fn problem(source: &str) -> String {
    format!("{:#}", Script::check(source, PLATFORM).unwrap_err())
}

fn lit_pixels(canvas: &Canvas) -> Vec<Pixel<Rgb888>> {
    canvas.borrow().lit_pixels().collect()
}

fn color_at(source: &str, x: u32, y: u32) -> Rgb888 {
    start(source).canvas.borrow().pixels[Framebuffer::index(x, y)]
}

fn lit(source: &str) -> usize {
    lit_pixels(&start(source).canvas).len()
}

/// Run an open script until its screen or report is as wanted.
fn run_until(
    app: &mut RunningScript,
    wanted: impl Fn(&RunningScript, &Framebuffer) -> bool,
) {
    for _ in 0..500 {
        app.update(&frame(20.0));
        let mut fb = Framebuffer::new();
        app.draw(&mut fb);
        if wanted(app, &fb) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("it never happened: {:?}", app.script_report());
}

#[gtest]
fn draws_shapes() {
    let red = r##""#ff0000""##;
    for (shape, pixels) in [
        (format!("fill({red})"), 128 * 32),
        (format!("pixel(3, 4.7, {red})"), 1),
        (format!("pixel(-1, 0, {red})"), 0),
        (format!("line(0, 0, 9, 0, {red})"), 10),
        (format!("rect(1, 1, 4, 3, {red})"), 12),
        (format!("rect(1, 1, -4, 3, {red})"), 0),
        (format!("circle(9, 9, 1, {red})"), 4),
        (format!("for x in 0..5 {{ pixel(x, 0, {red}) }}"), 5),
        (format!("rect(-9, -9, 999999, 1e9, {red})"), 128 * 32),
    ] {
        expect_that!(lit(&shape), eq(pixels), "{shape}");
    }
}

#[gtest]
fn draws_text_in_three_sizes() {
    let sizes = ["text", "medium_text", "big_text"]
        .map(|name| lit(&format!(r##"{name}(0, 0, `I`, "#ff0000")"##)));
    expect_that!(sizes[0], all!(gt(0), lt(sizes[1])));
    expect_that!(sizes[1], lt(sizes[2]));
    // Numbers are fine too, and the width helps to center things
    expect_that!(lit("text(64 - text_width(`72`) / 2, 0, 72, 255)"), gt(0));
}

#[gtest]
fn colors_come_in_three_forms() {
    for color in [r##""#ff0000""##, "rgb(255, 0, 0.0)", "hsv(1, 1, 1)"] {
        let source = format!("fill({color})");
        expect_that!(color_at(&source, 0, 0), eq(RED), "{color}");
    }
    expect_that!(color_at("fill(hsv(0.5, 1, 1))", 0, 0), eq(Rgb888::CYAN));
    expect_that!(color_at("fill(hsv(2.9, 0, 1))", 0, 0), eq(Rgb888::WHITE));
}

#[gtest]
fn paints_every_pixel_from_formulas() {
    let source = "paint(t, `0`, `1`, `x / 127`)";
    expect_that!(color_at(source, 0, 5), eq(BLACK));
    expect_that!(color_at(source, 127, 5), eq(RED));
    expect_that!(problem("paint(t, `0`, `q`, `1`)"), contains_substring("q"));
}

#[gtest]
fn keeps_time_and_state_between_frames() {
    let mut program = start(
        "state.n = (state.n ?? 0) + 1;
        let x = state.n;
        pixel(x, (t * 10).to_int(), 0xff0000)",
    );
    next(&mut program, 100.0, None);
    next(&mut program, 100.0, None);
    expect_that!(
        lit_pixels(&program.canvas),
        elements_are![eq(&Pixel(Point::new(3, 2), RED))]
    );
}

#[gtest]
fn knows_the_trains() {
    let mut program = start(
        "for (train, y) in trains {
            if train.route == `G` && train.direction == `N`
                && train.destination != `` {
                pixel(train.minutes, y, 0xff0000)
            }
        }",
    );
    let state = StationState::Live(vec![TrainPlatform {
        direction: "N".to_string(),
        trains: vec![Train {
            route: "G".to_string(),
            arrives_in_secs: 200,
            terminal_stop_id: String::new(),
        }],
    }]);
    let data = Data {
        weather: None,
        stations: vec![StationData {
            route: "G".to_string(),
            state,
        }],
    };
    next(&mut program, 0.0, Some(data));
    expect_that!(
        lit_pixels(&program.canvas),
        elements_are![eq(&Pixel(Point::new(3, 0), RED))]
    );
}

#[gtest]
fn shows_the_weather_once_there_is_a_forecast() {
    let script = Script::check(
        "if weather != () && weather.sky == `Clear` {
            pixel(weather.temperature, 0, 0xff0000)
        }",
        PLATFORM,
    )
    .unwrap();
    let mut app = script.open();
    run_until(&mut app, |_, fb| {
        fb.lit_pixels().eq([Pixel(Point::new(72, 0), RED)])
    });
    run_until(&mut app, |app, _| {
        app.script_report().is_some_and(|r| r.fps > 0)
    });
}

#[gtest]
fn tells_the_sender_what_is_wrong() {
    for (source, message) in [
        ("let", "line 1"),
        ("nope(1)", "nope"),
        ("pixel(`a`, 0, 0)", "Expected a number, not string"),
        ("fill(`red`)", "#rrggbb"),
        ("loop {}", "took longer than 500 ms"),
        ("let s = `ab`; loop { s += s }", "Length of string"),
        ("fn f() { f() } f()", "Stack overflow"),
        (&"(".repeat(200), "exceeds"),
        (&"/".repeat(MAX_SOURCE_BYTES + 1), "longer than"),
    ] {
        let shown = &source[..source.len().min(30)];
        expect_that!(problem(source), contains_substring(message), "{shown}");
    }
}

#[gtest]
fn a_script_that_breaks_later_stops_and_says_so() {
    let source = "if t > 0 { nope() } fill(255)";
    let mut app = Script::check(source, PLATFORM).unwrap().open();
    run_until(&mut app, |app, fb| {
        let error = app.script_report().and_then(|r| r.error);
        error.is_some_and(|e| e.contains("nope"))
            && fb.lit_pixels().all(|Pixel(_, color)| color == RED)
    });
}

#[gtest]
fn says_when_there_is_no_room_for_a_thread() {
    expect_that!(Script::check("", NO_THREADS), err(anything()));
    let mut script = Script::check("", PLATFORM).unwrap();
    script.platform = NO_THREADS;
    let report = script.open().script_report().unwrap();
    expect_that!(report.error, some(eq("no memory")));
}
