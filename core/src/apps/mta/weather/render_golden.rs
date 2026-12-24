//! Golden-image tests for the weather screen; see the MTA renderer's.

use super::forecast::{Forecast, Precipitation, Sky};
use super::render::render_weather;
use crate::apps::mta::render_golden::fingerprint;
use crate::buffer::Framebuffer;
use googletest::prelude::*;

fn forecast(sky: Sky, is_day: bool, summary: &str) -> Forecast {
    Forecast {
        sky,
        is_day,
        temperature: 59,
        high: 62,
        low: 35,
        summary: summary.into(),
        is_wet: matches!(sky, Sky::Wet(_)),
    }
}

/// (name, forecast, time on screen in ms)
fn scenarios() -> Vec<(&'static str, Forecast, f32)> {
    let wet = |kind, summary| forecast(Sky::Wet(kind), true, summary);
    vec![
        ("clear_day", forecast(Sky::Clear, true, "Clear"), 0.0),
        ("clear_night", forecast(Sky::Clear, false, "Clear"), 1000.0),
        (
            "partly_cloudy_day",
            forecast(Sky::PartlyCloudy, true, "Partly cloudy"),
            0.0,
        ),
        (
            "partly_cloudy_night",
            forecast(Sky::PartlyCloudy, false, "Partly cloudy"),
            0.0,
        ),
        (
            "rain_coming",
            Forecast {
                is_wet: true,
                ..forecast(Sky::Cloudy, false, "Rain at 1AM")
            },
            0.0,
        ),
        ("fog", forecast(Sky::Fog, true, "Fog"), 0.0),
        ("rain", wet(Precipitation::Rain, "Rain until 10PM"), 500.0),
        ("snow", wet(Precipitation::Snow, "Snow past 11AM"), 500.0),
        ("ice", wet(Precipitation::Ice, "Ice ending soon"), 500.0),
        (
            "storm_flash_small_text",
            wet(Precipitation::Storms, "Storms until 10PM"),
            0.0,
        ),
        (
            "storm_between_flashes",
            wet(Precipitation::Storms, "Storms until 10PM"),
            1000.0,
        ),
        (
            "extreme_temperatures",
            Forecast {
                temperature: 103,
                high: 104,
                low: -12,
                ..forecast(Sky::Clear, true, "Clear")
            },
            0.0,
        ),
    ]
}

/// Update only when changing the layout on purpose (run with `--nocapture`
/// to see the new values).
const GOLDEN: &[(&str, u64)] = &[
    ("clear_day", 0xced0763ebd3695d3),
    ("clear_night", 0xbbf9b6cb85392950),
    ("partly_cloudy_day", 0x8e6eda17c3a4a600),
    ("partly_cloudy_night", 0x620210058c5e55d8),
    ("rain_coming", 0xa038fbc9a3503571),
    ("fog", 0x4f70b3e3a1822468),
    ("rain", 0x197b771d4262f2e9),
    ("snow", 0x1805b90926f41a34),
    ("ice", 0x6f4f038d29fc0201),
    ("storm_flash_small_text", 0x74ab343974679f33),
    ("storm_between_flashes", 0x8eb80cc9f9140ae3),
    ("extreme_temperatures", 0xbff627e86385ee36),
];

#[gtest]
fn renders_every_scenario_pixel_for_pixel() {
    let expected: std::collections::HashMap<_, _> =
        GOLDEN.iter().copied().collect();
    for (name, forecast, elapsed_ms) in scenarios() {
        let mut fb = Framebuffer::new();
        render_weather(&mut fb, &forecast, elapsed_ms);
        let actual = fingerprint(&fb);
        println!("(\"{name}\", 0x{actual:016x}),");
        expect_that!(expected.get(name), some(eq(&actual)), "scenario {name}");
    }
}
