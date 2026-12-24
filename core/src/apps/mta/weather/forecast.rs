//! Parses an Open-Meteo forecast into what the weather screen shows.

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

/// An hour counts as wet from this chance of precipitation (percent)
const WET_CHANCE: u8 = 50;
/// At or below this, precipitation without a more specific code is snow
const FREEZING_F: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precipitation {
    Rain,
    Snow,
    Ice,
    Storms,
}

impl Precipitation {
    const fn name(self) -> &'static str {
        match self {
            Self::Rain => "Rain",
            Self::Snow => "Snow",
            Self::Ice => "Ice",
            Self::Storms => "Storms",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sky {
    Clear,
    PartlyCloudy,
    Cloudy,
    Fog,
    Wet(Precipitation),
}

impl Sky {
    /// From a WMO weather code, as listed in the Open-Meteo docs.
    const fn from_wmo(code: u8) -> Self {
        match code {
            0 | 1 => Self::Clear,
            2 => Self::PartlyCloudy,
            45 | 48 => Self::Fog,
            56 | 57 | 66 | 67 => Self::Wet(Precipitation::Ice),
            51..=65 | 80..=82 => Self::Wet(Precipitation::Rain),
            71..=77 | 85 | 86 => Self::Wet(Precipitation::Snow),
            95..=99 => Self::Wet(Precipitation::Storms),
            _ => Self::Cloudy,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Clear => "Clear",
            Self::PartlyCloudy => "Partly cloudy",
            Self::Cloudy => "Cloudy",
            Self::Fog => "Fog",
            Self::Wet(precipitation) => precipitation.name(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forecast {
    pub sky: Sky,
    pub is_day: bool,
    /// Degrees Fahrenheit
    pub temperature: i32,
    pub high: i32,
    pub low: i32,
    /// One plain line: when rain starts or stops, or else the sky
    pub summary: String,
    /// Whether rain, snow or the like is here or coming
    pub is_wet: bool,
}

#[derive(Deserialize)]
struct Response {
    current: Current,
    hourly: Hourly,
    daily: Daily,
}

#[derive(Deserialize)]
struct Current {
    temperature_2m: f32,
    weather_code: u8,
    is_day: u8,
}

/// Parallel arrays, one entry per hour, starting with the current hour.
#[derive(Deserialize)]
struct Hourly {
    time: Vec<String>,
    temperature_2m: Vec<f32>,
    precipitation_probability: Vec<u8>,
    weather_code: Vec<u8>,
}

#[derive(Deserialize)]
struct Daily {
    temperature_2m_max: Vec<f32>,
    temperature_2m_min: Vec<f32>,
}

/// The hour ending at `end` (24-hour clock).
struct Hour {
    end: u8,
    precipitation: Option<Precipitation>,
}

impl Hourly {
    /// The hour in progress and the ones after it.
    fn upcoming(&self) -> Result<Vec<Hour>> {
        let len = self.time.len();
        ensure!(
            self.temperature_2m.len() == len
                && self.precipitation_probability.len() == len
                && self.weather_code.len() == len,
            "Hourly arrays differ in length"
        );
        // Each chance covers the hour before its time, so the first entry
        // describes an hour that has already passed.
        (1..len)
            .map(|i| {
                Ok(Hour {
                    end: hour_of_day(&self.time[i])?,
                    precipitation: self.precipitation(i),
                })
            })
            .collect()
    }

    fn precipitation(&self, i: usize) -> Option<Precipitation> {
        if self.precipitation_probability[i] < WET_CHANCE {
            return None;
        }
        Some(match Sky::from_wmo(self.weather_code[i]) {
            Sky::Wet(precipitation) => precipitation,
            _ if self.temperature_2m[i] <= FREEZING_F => Precipitation::Snow,
            _ => Precipitation::Rain,
        })
    }
}

/// The hour of a local time like "2026-12-23T22:00".
fn hour_of_day(time: &str) -> Result<u8> {
    time.get(11..13)
        .and_then(|hour| hour.parse().ok())
        .filter(|hour| *hour < 24)
        .with_context(|| format!("Bad time {time:?}"))
}

/// "12AM", "9AM", "12PM", "10PM"
fn clock(hour: u8) -> String {
    let half = if hour < 12 { "AM" } else { "PM" };
    match hour % 12 {
        0 => format!("12{half}"),
        h => format!("{h}{half}"),
    }
}

/// "Rain until 6PM" while it's wet.
fn summarize_wet(name: &str, upcoming: &[Hour]) -> String {
    let first_dry = upcoming.iter().position(|h| h.precipitation.is_none());
    match (first_dry, upcoming.last()) {
        (Some(0), _) => format!("{name} ending soon"),
        // It stops where the hour before the first dry one ends
        (Some(i), _) => {
            format!("{name} until {}", clock(upcoming[i - 1].end))
        }
        (None, Some(last)) => format!("{name} past {}", clock(last.end)),
        (None, None) => name.to_string(),
    }
}

/// "Rain at 3AM" if some is coming, or else the sky.
fn summarize_dry(sky: &str, upcoming: &[Hour]) -> String {
    let coming = upcoming
        .iter()
        .enumerate()
        .find_map(|(i, h)| h.precipitation.map(|p| (i, p.name())));
    match coming {
        None => sky.to_string(),
        Some((0, name)) => format!("{name} soon"),
        // It starts where the hour before the first wet one ends
        Some((i, name)) => {
            format!("{name} at {}", clock(upcoming[i - 1].end))
        }
    }
}

pub fn parse(body: &[u8]) -> Result<Forecast> {
    let Response {
        current,
        hourly,
        daily,
    } = serde_json::from_slice(body).context("Unexpected forecast")?;
    let upcoming = hourly.upcoming()?;
    let sky = Sky::from_wmo(current.weather_code);
    let high = daily.temperature_2m_max.first().context("No high")?;
    let low = daily.temperature_2m_min.first().context("No low")?;
    let is_wet = matches!(sky, Sky::Wet(_))
        || upcoming.iter().any(|h| h.precipitation.is_some());
    Ok(Forecast {
        sky,
        is_wet,
        is_day: current.is_day != 0,
        temperature: current.temperature_2m.round() as i32,
        high: high.round() as i32,
        low: low.round() as i32,
        summary: match sky {
            Sky::Wet(_) => summarize_wet(sky.name(), &upcoming),
            _ => summarize_dry(sky.name(), &upcoming),
        },
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use googletest::prelude::*;

    /// A response in Open-Meteo's format starting at 22:00. `hours` are
    /// (chance, code) for 22:00, 23:00, 00:00...
    pub fn response(code: u8, temperature: f32, hours: &[(u8, u8)]) -> Vec<u8> {
        let time: Vec<String> = (0..hours.len())
            .map(|i| format!("2026-12-23T{:02}:00", (22 + i) % 24))
            .collect();
        let chances: Vec<u8> = hours.iter().map(|h| h.0).collect();
        let codes: Vec<u8> = hours.iter().map(|h| h.1).collect();
        let temperatures = vec![temperature; hours.len()];
        format!(
            r#"{{"timezone":"America/New_York",
            "current":{{"time":"2026-12-23T22:45","interval":900,
                "temperature_2m":{temperature:?},"weather_code":{code},"is_day":0}},
            "hourly":{{"time":{time:?},"temperature_2m":{temperatures:?},
                "precipitation_probability":{chances:?},"weather_code":{codes:?}}},
            "daily":{{"time":["2026-12-23"],
                "temperature_2m_max":[61.6],"temperature_2m_min":[35.4]}}}}"#
        )
        .into_bytes()
    }

    fn summary(code: u8, temperature: f32, hours: &[(u8, u8)]) -> String {
        parse(&response(code, temperature, hours)).unwrap().summary
    }

    #[gtest]
    fn reads_conditions_and_rounds_temperatures() {
        expect_that!(
            parse(&response(3, 58.7, &[(7, 3), (14, 3)])),
            ok(eq(&Forecast {
                sky: Sky::Cloudy,
                is_day: false,
                temperature: 59,
                high: 62,
                low: 35,
                summary: "Cloudy".into(),
                is_wet: false,
            }))
        );
    }

    #[gtest]
    fn says_when_rain_starts() {
        // The 01:00 entry covers midnight to 1AM
        let hours = [(0, 3), (9, 3), (40, 3), (90, 61)];
        expect_that!(summary(3, 50.0, &hours), eq("Rain at 12AM"));
        expect_that!(summary(3, 50.0, &hours[2..]), eq("Rain soon"));
        // An hour that has passed doesn't count
        expect_that!(summary(0, 50.0, &[(90, 61), (0, 0)]), eq("Clear"));
    }

    #[gtest]
    fn says_when_rain_stops() {
        let wet = (90, 63);
        let dry = (10, 3);
        let until = |hours: &[(u8, u8)]| summary(63, 50.0, hours);
        expect_that!(until(&[wet, wet, wet, dry]), eq("Rain until 12AM"));
        expect_that!(until(&[wet, dry, dry]), eq("Rain ending soon"));
        expect_that!(until(&[wet, wet, wet, wet]), eq("Rain past 1AM"));
        expect_that!(until(&[wet]), eq("Rain"), "no hours ahead");
    }

    #[gtest]
    fn a_likely_hour_without_a_wet_code_goes_by_temperature() {
        let hours = [(0, 3), (0, 3), (60, 3)];
        expect_that!(summary(2, 45.0, &hours), eq("Rain at 11PM"));
        expect_that!(summary(2, 30.0, &hours), eq("Snow at 11PM"));
    }

    #[gtest]
    fn names_every_kind_of_weather() {
        let now = |code| summary(code, 50.0, &[]);
        expect_that!(now(0), eq("Clear"));
        expect_that!(now(2), eq("Partly cloudy"));
        expect_that!(now(45), eq("Fog"));
        expect_that!(now(80), eq("Rain"));
        expect_that!(now(66), eq("Ice"));
        expect_that!(now(75), eq("Snow"));
        expect_that!(now(95), eq("Storms"));
    }

    #[gtest]
    fn clock_uses_12_hours() {
        expect_that!(
            [0, 9, 12, 22].map(clock),
            eq(&["12AM", "9AM", "12PM", "10PM"].map(String::from))
        );
    }

    #[gtest]
    fn rejects_malformed_responses() {
        let good =
            String::from_utf8(response(3, 50.0, &[(0, 3), (0, 3)])).unwrap();
        let broken = |from: &str, to: &str| {
            expect_that!(good.contains(from), eq(true), "{from}");
            parse(good.replace(from, to).as_bytes())
        };
        expect_that!(parse(b"<html>"), err(anything()));
        expect_that!(broken("T23:00", "T99:00"), err(anything()));
        expect_that!(broken("2026-12-23T23:00", "soon"), err(anything()));
        expect_that!(broken("[0, 0]", "[0]"), err(anything()));
        expect_that!(broken("[61.6]", "[]"), err(anything()));
        expect_that!(broken("[35.4]", "[]"), err(anything()));
    }
}
