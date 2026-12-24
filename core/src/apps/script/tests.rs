use super::*;
use crate::apps::mta::render::ScrollMode;
use crate::apps::mta::{FeedSource, Fetcher};
use crate::input::Accel;
use crate::net::NetworkStatus;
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

fn start(source: &str) -> Script {
    Script::start(source, trains).unwrap()
}

fn problem(source: &str) -> String {
    format!("{:#}", Script::start(source, trains).unwrap_err())
}

fn screen(script: &Script) -> Framebuffer {
    let mut fb = Framebuffer::new();
    script.draw(&mut fb);
    fb
}

fn color_at(source: &str, x: u32, y: u32) -> Rgb888 {
    screen(&start(source)).pixels[Framebuffer::index(x, y)]
}

fn lit(source: &str) -> usize {
    screen(&start(source)).lit_pixels().count()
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
    let source = "
        state.n = (state.n ?? 0) + 1;
        let x = state.n;
        pixel(x, (t * 10).to_int(), 0xff0000)";
    let mut script = start(source);
    script.update(&frame(100.0));
    script.update(&frame(100.0));
    let lit = |script: &Script| screen(script).lit_pixels().next().unwrap().0;
    expect_that!(lit(&script), eq(Point::new(3, 2)));

    let mut again = script.restarted();
    again.update(&frame(100.0));
    expect_that!(lit(&again), eq(Point::new(1, 1)));
}

#[gtest]
fn knows_the_weather_once_there_is_a_forecast() {
    let source = "
        if weather != () && weather.sky == `Clear` && trains.is_empty() {
            pixel(weather.temperature, 0, 255)
        }";
    let mut script = start(source);
    expect_that!(screen(&script).lit_pixels().count(), eq(0));
    script.update(&frame(1000.0));
    let pixels: Vec<_> = screen(&script).lit_pixels().collect();
    expect_that!(
        pixels,
        elements_are![eq(&Pixel(Point::new(72, 0), Rgb888::BLUE))]
    );
}

#[gtest]
fn lists_the_next_trains() {
    use crate::apps::mta::data::{Platform, StationState, Train};
    let trains = MtaApp::with_state(StationState::Live(vec![Platform {
        direction: "N".to_string(),
        trains: vec![Train {
            route: "G".to_string(),
            arrives_in_secs: 200,
            terminal_stop_id: String::new(),
        }],
    }]));
    let train = arrivals(&trains).remove(0).cast::<Map>();
    expect_that!(train["route"].to_string(), eq("G"));
    expect_that!(train["direction"].to_string(), eq("N"));
    expect_that!(train["destination"].to_string(), not(eq("")));
    expect_that!(train["minutes"].as_int(), ok(eq(3)));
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
    let mut script = start("if t > 0 { nope() } fill(255)");
    script.update(&frame(20.0));
    script.update(&frame(20.0));
    let fb = screen(&script);
    expect_that!(fb.lit_pixels().all(|Pixel(_, c)| c == RED), eq(true));
    expect_that!(format!("{script:?}"), starts_with("Script("));
}
