//! The weather screen, shown in rotation after the stations.
//!
//! Forecasts come from Open-Meteo (free, no account). They are an extra: when
//! they can't be fetched the screen drops out and the trains carry on.

pub mod forecast;
pub mod render;
#[cfg(test)]
mod render_golden;

/// City-level forecast for New York: now, the next 14 hours, and today's range.
pub const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast\
    ?latitude=40.75&longitude=-73.95\
    &current=temperature_2m,weather_code,is_day\
    &hourly=temperature_2m,precipitation_probability,weather_code\
    &forecast_hours=14\
    &daily=temperature_2m_max,temperature_2m_min&forecast_days=1\
    &temperature_unit=fahrenheit&timezone=America%2FNew_York";

/// Decides when to fetch, counted in passes of the once-a-minute fetch job.
#[derive(Debug, Default)]
pub struct Schedule {
    /// Passes left before the next fetch
    wait: u32,
    /// Passes since the last good forecast
    age: u32,
}

impl Schedule {
    /// Passes between forecasts
    pub const REFRESH: u32 = 15;
    /// Passes before trying again after a failure. A failing server can take
    /// 10s to time out, so don't hold up the trains every minute.
    pub const RETRY: u32 = 5;
    /// Passes a forecast stays on screen without being refreshed
    pub const MAX_AGE: u32 = 120;

    /// Count one pass. Returns whether to fetch in this one.
    pub const fn due(&mut self) -> bool {
        self.age = self.age.saturating_add(1);
        self.wait = self.wait.saturating_sub(1);
        self.wait == 0
    }

    pub const fn succeeded(&mut self) {
        self.wait = Self::REFRESH;
        self.age = 0;
    }

    pub const fn failed(&mut self) {
        self.wait = Self::RETRY;
    }

    /// Whether the last forecast is too old to show.
    pub const fn is_stale(&self) -> bool {
        self.age >= Self::MAX_AGE
    }
}

#[cfg(test)]
mod tests {
    use super::Schedule;
    use googletest::prelude::*;

    /// Passes until the next fetch is due
    fn passes_until_due(schedule: &mut Schedule) -> u32 {
        (1..).find(|_| schedule.due()).unwrap()
    }

    #[gtest]
    fn fetches_at_once_then_every_refresh_and_retries_sooner() {
        let mut schedule = Schedule::default();
        expect_that!(passes_until_due(&mut schedule), eq(1));
        schedule.succeeded();
        expect_that!(passes_until_due(&mut schedule), eq(Schedule::REFRESH));
        schedule.failed();
        expect_that!(passes_until_due(&mut schedule), eq(Schedule::RETRY));
    }

    #[gtest]
    fn goes_stale_only_without_a_success() {
        let mut schedule = Schedule::default();
        schedule.succeeded();
        for _ in 1..Schedule::MAX_AGE {
            schedule.due();
        }
        expect_that!(schedule.is_stale(), eq(false));
        schedule.due();
        expect_that!(schedule.is_stale(), eq(true));
        schedule.succeeded();
        expect_that!(schedule.is_stale(), eq(false));
    }
}
