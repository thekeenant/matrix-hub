//! Small per-pixel formulas like `sin(x / 9 + t) * 0.5`, for scripts that
//! change every pixel of every frame. Calling back into a script 4096 times
//! a frame is far too slow; a formula runs in compiled code, a row at a time.

use crate::config::WIDTH;
use anyhow::{Context, Result, bail, ensure};
use core::f32::consts::{PI, TAU};

const COLUMNS: usize = WIDTH as usize;
/// One value per pixel of a row
pub type Row = [f32; COLUMNS];

/// Longest accepted formula, in steps
const MAX_STEPS: usize = 64;
/// Deepest nesting of parentheses, signs and functions
const MAX_DEPTH: usize = 12;

#[derive(Clone, Copy, Debug)]
enum Step {
    Constant(f32),
    X,
    Y,
    Unary(fn(&mut Row)),
    Binary(fn(&mut Row, &Row)),
}

/// A formula in postfix order.
#[derive(Debug)]
pub struct Formula(Vec<Step>);

impl Formula {
    /// `t` is fixed while a frame is drawn, so it is compiled in.
    pub fn parse(text: &str, t: f32) -> Result<Self> {
        let mut parser = Parser {
            rest: text,
            t,
            depth: 0,
            steps: Vec::new(),
        };
        parser
            .sum()
            .and_then(|()| parser.finish())
            .with_context(|| format!("In the formula {text:?}"))?;
        Ok(Self(parser.steps))
    }

    /// The value at every pixel of row `y`. `stack` is scratch space.
    pub fn row(&self, y: f32, stack: &mut Vec<Row>) -> Row {
        stack.clear();
        for step in &self.0 {
            match *step {
                Step::Constant(value) => stack.push([value; COLUMNS]),
                Step::X => stack.push(core::array::from_fn(|x| x as f32)),
                Step::Y => stack.push([y; COLUMNS]),
                Step::Unary(f) => stack.last_mut().into_iter().for_each(f),
                Step::Binary(f) => binary(stack, f),
            }
        }
        stack.pop().unwrap_or([0.0; COLUMNS])
    }
}

/// Steps work on whole rows, so `f` is compiled into the loop.
fn each(row: &mut Row, f: impl Fn(f32) -> f32) {
    for value in row {
        *value = f(*value);
    }
}

fn pairs(left: &mut Row, right: &Row, f: impl Fn(f32, f32) -> f32) {
    for (left, right) in left.iter_mut().zip(right) {
        *left = f(*left, *right);
    }
}

fn binary(stack: &mut Vec<Row>, f: fn(&mut Row, &Row)) {
    let right = stack.pop().unwrap_or([0.0; COLUMNS]);
    stack
        .last_mut()
        .into_iter()
        .for_each(|left| f(left, &right));
}

// The chip has no instructions for `f32::floor`, `min`, `max`, `clamp` and
// `mul_add`, so those are slow library calls. These are not.

pub fn floor(v: f32) -> f32 {
    let toward_zero = v as i32 as f32;
    toward_zero - f32::from(u8::from(toward_zero > v))
}

pub fn min(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

pub fn max(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// Within 0.002 of the real thing, and several times faster.
fn fast_sin(radians: f32) -> f32 {
    let turns = radians * (1.0 / TAU);
    let half_turns = 2.0 * (turns - floor(turns + 0.5));
    let wave = 4.0 * half_turns * (1.0 - half_turns.abs());
    wave * (0.225 * wave.abs() + 0.775)
}

fn function(name: &str) -> Option<Step> {
    Some(match name {
        "sin" => Step::Unary(|row| each(row, fast_sin)),
        "cos" => Step::Unary(|row| each(row, |v| fast_sin(v + PI / 2.0))),
        "abs" => Step::Unary(|row| each(row, f32::abs)),
        "sqrt" => Step::Unary(|row| each(row, |v| max(v, 0.0).sqrt())),
        "floor" => Step::Unary(|row| each(row, floor)),
        "min" => Step::Binary(|a, b| pairs(a, b, min)),
        "max" => Step::Binary(|a, b| pairs(a, b, max)),
        _ => return None,
    })
}

struct Parser<'a> {
    rest: &'a str,
    t: f32,
    depth: usize,
    steps: Vec<Step>,
}

impl Parser<'_> {
    fn push(&mut self, step: Step) -> Result<()> {
        ensure!(self.steps.len() < MAX_STEPS, "It is too long");
        self.steps.push(step);
        Ok(())
    }

    /// Consume the next character if it is one of `wanted`.
    fn eat(&mut self, wanted: &str) -> Option<char> {
        self.rest = self.rest.trim_start();
        let c = self.rest.chars().next().filter(|c| wanted.contains(*c))?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn expect(&mut self, wanted: &str) -> Result<()> {
        let found = self.eat(wanted);
        ensure!(found.is_some(), "Expected {wanted} at {:?}", self.rest);
        Ok(())
    }

    /// Consume the longest run of characters that `belong`.
    fn take_while(&mut self, belong: fn(char) -> bool) -> &str {
        self.rest = self.rest.trim_start();
        let end = self.rest.find(|c| !belong(c)).unwrap_or(self.rest.len());
        let (taken, rest) = self.rest.split_at(end);
        self.rest = rest;
        taken
    }

    fn finish(&mut self) -> Result<()> {
        let rest = self.rest.trim();
        ensure!(rest.is_empty(), "Didn't expect {rest:?}");
        Ok(())
    }

    fn sum(&mut self) -> Result<()> {
        self.product()?;
        while let Some(sign) = self.eat("+-") {
            self.product()?;
            self.push(Step::Binary(match sign {
                '+' => |a, b| pairs(a, b, |a, b| a + b),
                _ => |a, b| pairs(a, b, |a, b| a - b),
            }))?;
        }
        Ok(())
    }

    fn product(&mut self) -> Result<()> {
        self.value()?;
        while let Some(mut sign) = self.eat("*/%") {
            self.value()?;
            // Dividing is slow too, so `x / 9` becomes `x * (1 / 9)`
            if let ('/', Some(Step::Constant(value))) =
                (sign, self.steps.last_mut())
            {
                *value = value.recip();
                sign = '*';
            }
            self.push(Step::Binary(match sign {
                '*' => |a, b| pairs(a, b, |a, b| a * b),
                '/' => |a, b| pairs(a, b, |a, b| a / b),
                _ => |a, b| pairs(a, b, |a, b| a - b * floor(a / b)),
            }))?;
        }
        Ok(())
    }

    /// All nesting goes through here, so this is where it is limited.
    fn value(&mut self) -> Result<()> {
        self.depth += 1;
        ensure!(self.depth <= MAX_DEPTH, "It is nested too deeply");
        if self.eat("-").is_some() {
            self.value()?;
            self.push(Step::Unary(|row| each(row, |v| -v)))?;
        } else if self.eat("(").is_some() {
            self.sum()?;
            self.expect(")")?;
        } else {
            self.name_or_number()?;
        }
        self.depth -= 1;
        Ok(())
    }

    fn name_or_number(&mut self) -> Result<()> {
        let number = self.take_while(|c| c.is_ascii_digit() || c == '.');
        if !number.is_empty() {
            let value = number
                .parse()
                .with_context(|| format!("Bad number {number:?}"))?;
            return self.push(Step::Constant(value));
        }
        let name = self.take_while(|c| c.is_ascii_alphabetic()).to_string();
        let step = match name.as_str() {
            "x" => Step::X,
            "y" => Step::Y,
            "t" => Step::Constant(self.t),
            "pi" => Step::Constant(PI),
            _ => return self.call(&name),
        };
        self.push(step)
    }

    fn call(&mut self, name: &str) -> Result<()> {
        let Some(step) = function(name) else {
            bail!("Expected a value, found {name:?} at {:?}", self.rest);
        };
        self.expect("(")?;
        self.sum()?;
        if matches!(step, Step::Binary(_)) {
            self.expect(",")?;
            self.sum()?;
        }
        self.expect(")")?;
        self.push(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn at(text: &str, x: usize, y: f32, t: f32) -> f32 {
        Formula::parse(text, t).unwrap().row(y, &mut Vec::new())[x]
    }

    #[gtest]
    fn works_out_arithmetic_in_the_usual_order() {
        for (text, value) in [
            ("1 + 2 * 3", 7.0),
            ("(1 + 2) * 3", 9.0),
            ("8 - 3 - 2", 3.0),
            ("9 / 2 % 4", 0.5),
            ("6 / (1 + 2)", 2.0),
            ("-1 % 4", 3.0),
            ("--2", 2.0),
            ("min(3, 2) + max(3, 2)", 5.0),
            ("sqrt(16) + abs(-1) + floor(1.9)", 6.0),
            ("sqrt(-1)", 0.0),
            ("floor(pi)", 3.0),
        ] {
            expect_that!(at(text, 0, 0.0, 0.0), near(value, 0.001), "{text}");
        }
    }

    #[gtest]
    fn knows_the_pixel_and_the_time() {
        expect_that!(at("x * 100 + y + t", 7, 5.0, 0.5), near(705.5, 0.001));
    }

    #[gtest]
    fn sine_is_close_enough() {
        for i in -100..100 {
            let v = i as f32 * 0.13;
            let text = format!("sin(0 + {v})").replace("+ -", "- ");
            expect_that!(at(&text, 0, 0.0, 0.0), near(v.sin(), 0.002));
            expect_that!(at("cos(t)", 0, 0.0, v), near(v.cos(), 0.002));
        }
    }

    #[gtest]
    fn says_what_is_wrong() {
        for (text, problem) in [
            ("", "Expected a value"),
            ("1 +", "Expected a value"),
            ("z", "\"z\""),
            ("sin x", "Expected ("),
            ("sin(x", "Expected )"),
            ("min(x)", "Expected ,"),
            ("1 2", "Didn't expect \"2\""),
            ("1.2.3", "Bad number"),
            (&"(".repeat(99), "nested too deeply"),
            (&"x+".repeat(99), "too long"),
            (&"x*".repeat(99), "too long"),
        ] {
            let error = format!("{:#}", Formula::parse(text, 0.0).unwrap_err());
            expect_that!(error, contains_substring(problem), "{text}");
        }
    }
}
