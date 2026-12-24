//! Draws the weather: an animated sky on the left, then the temperature,
//! today's range, and one line of plain words.

use embedded_graphics::{
    geometry::{Point, Size},
    mono_font::{
        MonoTextStyle,
        ascii::{FONT_5X8, FONT_6X10, FONT_10X20},
    },
    pixelcolor::Rgb888,
    prelude::*,
    primitives::{Circle, Line, PrimitiveStyle, Rectangle},
    text::{Alignment, Text},
};
use std::f32::consts::TAU;

use crate::apps::mta::weather::forecast::{Forecast, Precipitation, Sky};
use crate::buffer::Framebuffer;
use crate::config::WIDTH;

/// Left edge of everything right of the sky
const TEXT_X: i32 = 36;
const TEMPERATURE_BASELINE: i32 = 15;
const SUMMARY_BASELINE: i32 = 28;
const LARGE_CHAR_WIDTH: i32 = 10;
/// Summaries longer than this need the narrower font
const MAX_SUMMARY_CHARS: usize = 15;

const TEXT_GRAY: Rgb888 = Rgb888::new(0x70, 0x70, 0x70);
const DRY_TEXT: Rgb888 = Rgb888::new(0xa0, 0xa0, 0xa0);
const WET_TEXT: Rgb888 = Rgb888::new(0x50, 0xa0, 0xff);
const SUN: Rgb888 = Rgb888::new(0xff, 0xb0, 0x00);
const MOON: Rgb888 = Rgb888::new(0xd0, 0xd0, 0xb0);
const STAR: Rgb888 = Rgb888::new(0x90, 0x90, 0xa0);
const DIM_STAR: Rgb888 = Rgb888::new(0x30, 0x30, 0x38);
const CLOUD: Rgb888 = Rgb888::new(0x80, 0x88, 0x90);
const DARK_CLOUD: Rgb888 = Rgb888::new(0x58, 0x60, 0x70);
const RAIN: Rgb888 = Rgb888::new(0x20, 0x70, 0xff);
const ICE: Rgb888 = Rgb888::new(0x60, 0xe0, 0xff);
const LIGHTNING: Rgb888 = Rgb888::new(0xff, 0xe0, 0x40);

fn fill_circle(fb: &mut Framebuffer, center: Point, d: u32, color: Rgb888) {
    let _ = Circle::with_center(center, d)
        .into_styled(PrimitiveStyle::with_fill(color))
        .draw(fb);
}

fn line(fb: &mut Framebuffer, from: Point, to: Point, color: Rgb888) {
    let _ = Line::new(from, to)
        .into_styled(PrimitiveStyle::with_stroke(color, 1))
        .draw(fb);
}

/// A number swinging between -1 and 1 once per `period_ms`.
fn swing(elapsed_ms: f32, period_ms: f32) -> f32 {
    (elapsed_ms / period_ms * TAU).sin()
}

fn draw_sun(fb: &mut Framebuffer, center: Point, elapsed_ms: f32) {
    fill_circle(fb, center, 11, SUN);
    let turn = elapsed_ms / 24_000.0 * TAU;
    let reach = 1.5f32.mul_add(swing(elapsed_ms, 2500.0), 11.5);
    for ray in 0u8..8 {
        let angle = (f32::from(ray) / 8.0).mul_add(TAU, turn);
        let at = |r: f32| {
            let (sin, cos) = angle.sin_cos();
            center
                + Point::new((cos * r).round() as i32, (sin * r).round() as i32)
        };
        line(fb, at(8.0), at(reach), SUN);
    }
}

fn draw_moon(fb: &mut Framebuffer, center: Point) {
    fill_circle(fb, center, 17, MOON);
    // The dark part of a crescent
    fill_circle(fb, center + Point::new(5, -3), 15, Rgb888::BLACK);
}

fn draw_stars(fb: &mut Framebuffer, elapsed_ms: f32) {
    let stars = [(27, 5, 2300.0), (21, 11, 3100.0), (29, 19, 2700.0)];
    for (x, y, period_ms) in stars {
        let bright = swing(elapsed_ms, period_ms) > -0.6;
        let color = if bright { STAR } else { DIM_STAR };
        let _ = Pixel(Point::new(x, y), color).draw(fb);
    }
}

/// A cloud 22 pixels wide and 13 tall, drifting a little.
fn draw_cloud(
    fb: &mut Framebuffer,
    top_left: Point,
    elapsed_ms: f32,
    color: Rgb888,
) {
    let drift = (swing(elapsed_ms, 6000.0) * 1.5).round() as i32;
    let at = |x, y| top_left + Point::new(x + drift, y);
    fill_circle(fb, at(5, 8), 9, color);
    fill_circle(fb, at(11, 5), 11, color);
    fill_circle(fb, at(17, 8), 9, color);
    let _ = Rectangle::new(at(5, 7), Size::new(13, 6))
        .into_styled(PrimitiveStyle::with_fill(color))
        .draw(fb);
}

/// Top of the falling rain or snow, just under the cloud
const FALL_TOP: i32 = 17;
const FALL_HEIGHT: i32 = 14;

/// Where the `i`th drop is, falling one pixel per `ms_per_pixel`.
const fn drop_position(i: i32, elapsed_ms: f32, ms_per_pixel: f32) -> Point {
    let fallen = (elapsed_ms / ms_per_pixel) as i32 + i * 5;
    Point::new(6 + i * 4, FALL_TOP + fallen % FALL_HEIGHT)
}

fn draw_rain(fb: &mut Framebuffer, elapsed_ms: f32, color: Rgb888) {
    for i in 0..6 {
        let top = drop_position(i, elapsed_ms, 45.0);
        line(fb, top, top + Point::new(0, 2), color);
    }
}

fn draw_snow(fb: &mut Framebuffer, elapsed_ms: f32) {
    for i in 0..6 {
        let sway = swing((i as f32).mul_add(400.0, elapsed_ms), 2000.0);
        let flake = drop_position(i, elapsed_ms, 160.0)
            + Point::new(sway.round() as i32, 0);
        let _ = Pixel(flake, Rgb888::WHITE).draw(fb);
    }
}

fn draw_lightning(fb: &mut Framebuffer, elapsed_ms: f32) {
    if elapsed_ms % 2500.0 > 300.0 {
        return;
    }
    let bolt = [(18, 16), (14, 22), (18, 22), (14, 29)].map(Point::from);
    for ends in bolt.windows(2) {
        line(fb, ends[0], ends[1], LIGHTNING);
    }
}

fn draw_precipitation(
    fb: &mut Framebuffer,
    precipitation: Precipitation,
    elapsed_ms: f32,
) {
    match precipitation {
        Precipitation::Rain => draw_rain(fb, elapsed_ms, RAIN),
        Precipitation::Ice => draw_rain(fb, elapsed_ms, ICE),
        Precipitation::Snow => draw_snow(fb, elapsed_ms),
        Precipitation::Storms => {
            draw_rain(fb, elapsed_ms, RAIN);
            draw_lightning(fb, elapsed_ms);
        }
    }
    draw_cloud(fb, Point::new(5, 2), elapsed_ms, DARK_CLOUD);
}

fn draw_fog(fb: &mut Framebuffer, elapsed_ms: f32) {
    for i in 0..5 {
        let phase = (i as f32).mul_add(1700.0, elapsed_ms);
        let x = 6 + (swing(phase, 7000.0) * 3.0).round() as i32;
        let y = 6 + i * 5;
        line(fb, Point::new(x, y), Point::new(x + 20, y), CLOUD);
    }
}

fn draw_sky(fb: &mut Framebuffer, forecast: &Forecast, elapsed_ms: f32) {
    match (forecast.sky, forecast.is_day) {
        (Sky::Clear, true) => draw_sun(fb, Point::new(16, 15), elapsed_ms),
        (Sky::Clear, false) => {
            draw_moon(fb, Point::new(13, 16));
            draw_stars(fb, elapsed_ms);
        }
        (Sky::PartlyCloudy, is_day) => {
            if is_day {
                draw_sun(fb, Point::new(13, 12), elapsed_ms);
            } else {
                draw_moon(fb, Point::new(11, 11));
            }
            draw_cloud(fb, Point::new(8, 15), elapsed_ms, CLOUD);
        }
        (Sky::Cloudy, _) => {
            draw_cloud(fb, Point::new(9, 5), -elapsed_ms, DARK_CLOUD);
            draw_cloud(fb, Point::new(3, 13), elapsed_ms, CLOUD);
        }
        (Sky::Fog, _) => draw_fog(fb, elapsed_ms),
        (Sky::Wet(precipitation), _) => {
            draw_precipitation(fb, precipitation, elapsed_ms);
        }
    }
}

fn draw_temperature(fb: &mut Framebuffer, temperature: i32) {
    let text = temperature.to_string();
    let _ = Text::new(
        &text,
        Point::new(TEXT_X, TEMPERATURE_BASELINE),
        MonoTextStyle::new(&FONT_10X20, Rgb888::WHITE),
    )
    .draw(fb);
    // The fonts have no degree sign
    let right = TEXT_X + text.len() as i32 * LARGE_CHAR_WIDTH;
    let _ = Circle::new(Point::new(right + 1, 2), 4)
        .into_styled(PrimitiveStyle::with_stroke(Rgb888::WHITE, 1))
        .draw(fb);
}

/// Today's high above its low, at the right edge.
fn draw_range(fb: &mut Framebuffer, forecast: &Forecast) {
    let rows = [
        (format!("High {}", forecast.high), 8),
        (format!("Low {}", forecast.low), 16),
    ];
    for (text, baseline) in rows {
        let _ = Text::with_alignment(
            &text,
            Point::new(WIDTH as i32 - 2, baseline),
            MonoTextStyle::new(&FONT_5X8, TEXT_GRAY),
            Alignment::Right,
        )
        .draw(fb);
    }
}

fn draw_summary(fb: &mut Framebuffer, forecast: &Forecast) {
    let summary = forecast.summary.as_str();
    let font = if summary.len() > MAX_SUMMARY_CHARS {
        &FONT_5X8
    } else {
        &FONT_6X10
    };
    let color = if forecast.is_wet { WET_TEXT } else { DRY_TEXT };
    let _ = Text::new(
        summary,
        Point::new(TEXT_X, SUMMARY_BASELINE),
        MonoTextStyle::new(font, color),
    )
    .draw(fb);
}

/// `elapsed_ms` is the time since the screen came up; it drives the sky.
pub fn render_weather(
    fb: &mut Framebuffer,
    forecast: &Forecast,
    elapsed_ms: f32,
) {
    draw_sky(fb, forecast, elapsed_ms);
    draw_temperature(fb, forecast.temperature);
    draw_range(fb, forecast);
    draw_summary(fb, forecast);
}

/// Shown when someone asks for the weather before a forecast has arrived.
pub fn render_no_forecast(fb: &mut Framebuffer) {
    let _ = Text::with_alignment(
        "No forecast yet",
        Point::new(WIDTH as i32 / 2, 19),
        MonoTextStyle::new(&FONT_6X10, DRY_TEXT),
        Alignment::Center,
    )
    .draw(fb);
}
