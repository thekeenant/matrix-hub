//! What scripts draw with.

use crate::apps::formula::{Formula, floor, max, min};
use crate::apps::message::{draw_line, plain, text_width};
use crate::buffer::Framebuffer;
use crate::config::WIDTH;
use crate::control::parse_color;
use anyhow::Result;
use embedded_graphics::mono_font::MonoFont;
use embedded_graphics::mono_font::ascii::{FONT_5X8, FONT_7X13, FONT_10X20};
use embedded_graphics::pixelcolor::Rgb888;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{
    Circle, Line, PrimitiveStyle, Rectangle, StyledDrawable,
};
use rhai::{Dynamic, Engine, EvalAltResult};
use std::cell::RefCell;
use std::rc::Rc;

/// Shapes bigger than this are cut off, so a huge one costs little
const FAR: i32 = 256;

pub type Canvas = Rc<RefCell<Framebuffer>>;
type Outcome<T = ()> = std::result::Result<T, Box<EvalAltResult>>;

/// Everything a script can draw with. Positions are pixels from the top left,
/// whole or not; colors are `"#rrggbb"`, `rgb(r, g, b)` from 0 to 255 or
/// `hsv(h, s, v)` from 0 to 1.
pub fn register(engine: &mut Engine, canvas: &Canvas) {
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
    let unit = |v: f32| max(min(v, 1.0), 0.0);
    let s = unit(saturation);
    let v = unit(value) * 255.0;
    let sixths = (hue - floor(hue)) * 6.0;
    // How far each channel is from the hue, from 0 to 1
    let channel = |offset: f32| {
        let k = offset + sixths;
        let k = if k >= 6.0 { k - 6.0 } else { k };
        (v * (1.0 - s * unit(min(k, 4.0 - k)))) as u8
    };
    Rgb888::new(channel(5.0), channel(3.0), channel(1.0))
}
