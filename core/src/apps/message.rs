//! Shows a message someone sent, as large as it fits; long ones scroll.

use crate::apps::{App, Frame};
use crate::buffer::Framebuffer;
use crate::config::{HEIGHT, WIDTH};
use embedded_graphics::{
    geometry::Point,
    mono_font::{
        MonoFont, MonoTextStyle,
        ascii::{FONT_7X13, FONT_10X20},
    },
    pixelcolor::Rgb888,
    prelude::*,
    text::{Baseline, Text},
};

const MS_PER_PIXEL: f32 = 25.0;

#[derive(Debug)]
enum Layout {
    /// Centered lines that all fit
    Still {
        lines: Vec<String>,
        font: &'static MonoFont<'static>,
    },
    /// One line crossing the screen from right to left, over and over
    Scrolling(String),
}

#[derive(Debug)]
pub struct Message {
    layout: Layout,
    color: Rgb888,
    elapsed_ms: f32,
}

impl Message {
    pub fn new(text: &str, color: Rgb888) -> Self {
        let text = plain(text);
        let fitting = [(&FONT_10X20, 1), (&FONT_7X13, 2)].into_iter().find_map(
            |(font, max_lines)| {
                let columns = WIDTH / font.character_size.width;
                let lines = wrap(&text, columns as usize)?;
                (lines.len() <= max_lines)
                    .then_some(Layout::Still { lines, font })
            },
        );
        Self {
            layout: fitting.unwrap_or(Layout::Scrolling(text)),
            color,
            elapsed_ms: 0.0,
        }
    }
}

/// The fonts are ASCII only: swap typographic marks for their plain
/// versions, and anything else for "?".
pub(super) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201c}' | '\u{201d}' => out.push('"'),
            '\u{2013}' | '\u{2014}' => out.push('-'),
            '\u{2026}' => out.push_str("..."),
            ' '..='~' => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

/// Split into lines of at most `columns`, or `None` if a word is longer.
fn wrap(text: &str, columns: usize) -> Option<Vec<String>> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        if word.len() > columns {
            return None;
        }
        match lines.last_mut() {
            Some(line) if line.len() + 1 + word.len() <= columns => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    Some(lines)
}

pub(super) fn draw_line(
    fb: &mut Framebuffer,
    text: &str,
    font: &MonoFont,
    left_center: Point,
    color: Rgb888,
) {
    let _ = Text::with_baseline(
        text,
        left_center,
        MonoTextStyle::new(font, color),
        Baseline::Middle,
    )
    .draw(fb);
}

pub(super) fn text_width(text: &str, font: &MonoFont) -> i32 {
    text.len() as i32 * font.character_size.width as i32
}

impl App for Message {
    fn update(&mut self, frame: &Frame) {
        self.elapsed_ms += frame.dt_ms;
    }

    fn draw(&self, fb: &mut Framebuffer) {
        let (width, height) = (WIDTH as i32, HEIGHT as i32);
        match &self.layout {
            Layout::Still { lines, font } => {
                let row = height / lines.len() as i32;
                for (line, i) in lines.iter().zip(0..) {
                    let x = (width - text_width(line, font)) / 2;
                    let y = row * i + row / 2;
                    draw_line(fb, line, font, Point::new(x, y), self.color);
                }
            }
            Layout::Scrolling(text) => {
                let period = width + text_width(text, &FONT_10X20);
                let moved = (self.elapsed_ms / MS_PER_PIXEL) as i32 % period;
                let start = Point::new(width - moved, height / 2);
                draw_line(fb, text, &FONT_10X20, start, self.color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Accel;
    use crate::net::NetworkStatus;
    use googletest::prelude::*;

    /// "10: Hello" for lines in the 10 pixel wide font, "scroll" otherwise
    fn layout(text: &str) -> String {
        match Message::new(text, Rgb888::WHITE).layout {
            Layout::Still { lines, font } => {
                format!("{}: {}", font.character_size.width, lines.join("|"))
            }
            Layout::Scrolling(text) => format!("scroll: {text}"),
        }
    }

    #[gtest]
    fn uses_the_largest_text_that_fits() {
        expect_that!(layout("Welcome home"), eq("10: Welcome home"));
        expect_that!(layout("Dinner's ready"), eq("7: Dinner's ready"));
        expect_that!(
            layout("Your laundry is done downstairs"),
            eq("7: Your laundry is|done downstairs")
        );
        let long = "Back in ten minutes, please leave the package inside";
        expect_that!(layout(long), eq(&format!("scroll: {long}")));
        let word = "Supercalifragilistic";
        expect_that!(layout(word), eq(&format!("scroll: {word}")));
    }

    #[gtest]
    fn replaces_characters_the_fonts_lack() {
        expect_that!(
            plain("\u{201c}It\u{2019}s\u{201d} \u{2014} ok\u{2026} \u{1f389}"),
            eq("\"It's\" - ok... ?")
        );
    }

    /// The columns with anything lit
    fn lit(message: &Message) -> Vec<i32> {
        let mut fb = Framebuffer::new();
        message.draw(&mut fb);
        fb.lit_pixels().map(|Pixel(point, _)| point.x).collect()
    }

    #[gtest]
    fn centers_text_that_fits() {
        let columns = lit(&Message::new("HOH", Rgb888::RED));
        let left = *columns.iter().min().unwrap();
        let right = WIDTH as i32 - 1 - columns.iter().max().unwrap();
        expect_that!((left - right).abs(), le(2));
    }

    #[gtest]
    fn has_no_screens_to_pin() {
        let mut message = Message::new("HOH", Rgb888::RED);
        let before = lit(&message);
        message.pin(Some(crate::control::Pin::Weather));
        expect_that!(lit(&message), eq(&before));
    }

    #[gtest]
    fn long_text_enters_from_the_right() {
        let mut message = Message::new(&"HOH ".repeat(20), Rgb888::RED);
        expect_that!(lit(&message), is_empty());
        message.update(&Frame {
            dt_ms: MS_PER_PIXEL * 20.0,
            network: NetworkStatus::Connecting,
            accel: Accel::default(),
        });
        expect_that!(lit(&message), not(is_empty()));
        expect_that!(lit(&message), each(ge(&(WIDTH as i32 - 20))));
    }
}
