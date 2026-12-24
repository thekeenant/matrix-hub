//! Owns the active app, switches between apps, shows what remote requests ask
//! for, and draws the navigation overlays (swipe flash and tilt arrow).

use crate::apps::picture::Picture;
use crate::apps::script::Script;
use crate::apps::{App, Frame};
use crate::buffer::Framebuffer;
use crate::config::{HEIGHT, WIDTH};
use crate::control::{AppId, PICTURE, Show, Showing};
use crate::input::InputEvent;
use embedded_graphics::pixelcolor::Rgb888;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyleBuilder, Triangle};
use log::info;

pub type AppFactory = fn() -> Box<dyn App>;

/// Length of the edge flash shown after switching apps
const TRANSITION_MS: f32 = 1000.0;
/// How far the edge flash reaches into the screen, in pixels
const TRANSITION_REACH_PX: f32 = 40.0;
/// Fade-in/out time of the tilt arrow
const ARROW_FADE_MS: f32 = 70.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Left,
    Right,
}

/// A picture or a script someone sent. The latest one joins the rotation.
#[derive(Debug)]
enum Sent {
    Picture(Picture),
    Script(Box<Script>),
}

impl Sent {
    /// Its screen name.
    const fn name(&self) -> &'static str {
        match self {
            Self::Picture(_) => PICTURE,
            Self::Script(_) => "script",
        }
    }

    /// An app that shows it from the start.
    fn open(&self) -> Box<dyn App> {
        match self {
            Self::Picture(picture) => Box::new(picture.clone()),
            Self::Script(script) => Box::new(script.restarted()),
        }
    }
}

/// Something a remote request put on screen.
struct Requested {
    name: &'static str,
    /// Drawn instead of the active app, which keeps running underneath.
    /// `None` when the active app itself is held on one of its screens.
    app: Option<Box<dyn App>>,
    /// Time left on screen, or `None` to stay until told otherwise
    remaining_ms: Option<f32>,
}

pub struct AppManager {
    apps: Vec<(AppId, AppFactory)>,
    /// The latest picture or script someone sent: one more app, after the
    /// others. It stays after its time is up, to go back to.
    sent: Option<Sent>,
    /// An index into `apps`, or `apps.len()` for `sent`
    current: usize,
    active: Box<dyn App>,
    /// The app to go back to from `sent`
    before_sent: usize,
    /// Time left on `sent`, or `None` to stay on it
    sent_ms: Option<f32>,
    requested: Option<Requested>,
    /// Remaining time of the edge flash, and which edge it's on
    transition_ms: f32,
    transition_edge: Direction,
    /// Smoothed analog tilt (-1..1), decaying to 0 without input
    tilt: f32,
    arrow_fade_ms: f32,
    arrow_direction: Direction,
    time_ms: f32,
}

impl AppManager {
    /// Each app comes with how to construct it; the first is shown initially.
    pub fn new(apps: Vec<(AppId, AppFactory)>) -> Self {
        assert!(!apps.is_empty(), "Must provide at least one app");
        let active = apps[0].1();
        Self {
            apps,
            sent: None,
            current: 0,
            active,
            before_sent: 0,
            sent_ms: None,
            requested: None,
            transition_ms: 0.0,
            transition_edge: Direction::Right,
            tilt: 0.0,
            arrow_fade_ms: 0.0,
            arrow_direction: Direction::Right,
            time_ms: 0.0,
        }
    }

    pub fn handle(&mut self, event: InputEvent) {
        let count = self.apps.len() + usize::from(self.sent.is_some());
        // Moving on from a requested screen uncovers the app under it
        if self.requested.is_some() && !matches!(event, InputEvent::Tilt(_)) {
            self.dismiss_requested();
            return;
        }
        match event {
            InputEvent::Next => {
                self.switch_to((self.current + 1) % count, Direction::Right);
            }
            InputEvent::Previous => {
                self.switch_to(
                    (self.current + count - 1) % count,
                    Direction::Left,
                );
            }
            // Ease toward the reported tilt
            InputEvent::Tilt(tilt) => self.tilt = self.tilt * 0.5 + tilt * 0.5,
        }
    }

    fn switch_to(&mut self, index: usize, edge: Direction) {
        self.activate(index, None);
        self.transition_ms = TRANSITION_MS;
        self.transition_edge = edge;
        self.tilt = 0.0;
    }

    /// Make an app the active one. `sent_ms` is how long to stay if it is
    /// `sent`. Nothing happens if nothing was sent yet.
    fn activate(&mut self, index: usize, sent_ms: Option<f32>) {
        let sent = || self.sent.as_ref().map(Sent::open);
        let app = self.apps.get(index).map(|(_, build)| build());
        let Some(app) = app.or_else(sent) else {
            return;
        };
        if self.current < self.apps.len() {
            self.before_sent = self.current;
        }
        self.active = app;
        self.current = index;
        self.sent_ms = sent_ms;
        info!("Switched to app index {index}");
    }

    /// Put something on screen for `seconds`, or until told otherwise. It
    /// replaces anything requested before.
    pub fn show(&mut self, show: Show, seconds: Option<u32>) {
        self.dismiss_requested();
        let name = show.name();
        let duration_ms = seconds.map(|s| s as f32 * 1000.0);
        info!("Showing {name} on request");
        let app = match show {
            Show::Message(message) => Some(Box::new(message) as Box<dyn App>),
            Show::Picture(picture) => {
                self.sent = Some(Sent::Picture(picture));
                return self.activate(self.apps.len(), duration_ms);
            }
            Show::Latest(_) => {
                return self.activate(self.apps.len(), duration_ms);
            }
            Show::App(id) => self.build_unless_active(id),
            Show::Pinned(pin) => {
                let mut trains = self.build_unless_active(AppId::Trains);
                trains.as_mut().unwrap_or(&mut self.active).pin(Some(pin));
                trains
            }
        };
        self.requested = Some(Requested {
            name,
            app,
            remaining_ms: duration_ms,
        });
    }

    /// Put a script in the rotation and go to it. It isn't a [`Show`], since
    /// scripts can't move between threads.
    pub fn show_script(&mut self, script: Script, seconds: Option<u32>) {
        self.dismiss_requested();
        self.sent = Some(Sent::Script(Box::new(script)));
        self.activate(self.apps.len(), seconds.map(|s| s as f32 * 1000.0));
    }

    /// Two copies of an app never run at once: they would fetch twice.
    fn build_unless_active(&self, id: AppId) -> Option<Box<dyn App>> {
        self.apps
            .iter()
            .enumerate()
            .find(|(index, (app, _))| *app == id && *index != self.current)
            .map(|(_, (_, build))| build())
    }

    /// Drop anything requested, and leave `sent` if it is on.
    pub fn back_to_normal(&mut self) {
        self.dismiss_requested();
        if self.current == self.apps.len() {
            self.activate(self.before_sent, None);
        }
    }

    fn dismiss_requested(&mut self) {
        if self.requested.take().is_some_and(|r| r.app.is_none()) {
            self.active.pin(None);
        }
    }

    pub fn showing(&self) -> Showing {
        let sent = self.sent.as_ref().map(Sent::name);
        let (showing, remaining_ms) = self.requested.as_ref().map_or_else(
            || {
                let app = self.apps.get(self.current);
                let name = app.map(|(id, _)| id.name()).or(sent);
                (name.unwrap_or_default(), self.sent_ms)
            },
            |requested| (requested.name, requested.remaining_ms),
        );
        Showing {
            showing,
            requested: self.requested.is_some(),
            seconds_left: remaining_ms.map(|ms| (ms / 1000.0).ceil() as u32),
            sent,
        }
    }

    fn update_requested(&mut self, frame: &Frame) {
        let Some(requested) = &mut self.requested else {
            return self.count_down_sent(frame.dt_ms);
        };
        if let Some(app) = &mut requested.app {
            app.update(frame);
        }
        if let Some(remaining_ms) = &mut requested.remaining_ms {
            *remaining_ms -= frame.dt_ms;
            if *remaining_ms <= 0.0 {
                self.dismiss_requested();
            }
        }
    }

    /// Its time only runs while it can be seen.
    fn count_down_sent(&mut self, dt_ms: f32) {
        self.sent_ms = self.sent_ms.map(|ms| ms - dt_ms);
        if self.sent_ms.is_some_and(|ms| ms <= 0.0) {
            self.back_to_normal();
        }
    }

    pub fn update(&mut self, frame: &Frame) {
        let dt = frame.dt_ms;
        self.active.update(frame);
        self.update_requested(frame);
        self.transition_ms = (self.transition_ms - dt).max(0.0);
        self.time_ms += dt;

        if self.tilt.abs() > 0.05 {
            self.arrow_fade_ms += dt;
            self.arrow_direction = if self.tilt > 0.0 {
                Direction::Right
            } else {
                Direction::Left
            };
        } else {
            self.arrow_fade_ms -= dt;
        }
        self.arrow_fade_ms = self.arrow_fade_ms.clamp(0.0, ARROW_FADE_MS);

        // Decay quickly so the arrow disappears once tilt events stop
        self.tilt *= 0.5;
    }

    pub fn draw(&self, fb: &mut Framebuffer) {
        let requested = self.requested.as_ref().and_then(|r| r.app.as_ref());
        requested.unwrap_or(&self.active).draw(fb);
        if self.transition_ms > 0.0 {
            self.draw_transition(fb);
        }
        if self.arrow_fade_ms > 0.0 {
            self.draw_tilt_arrow(fb);
        }
    }

    /// A cyan glow on the edge we swiped toward, fading out over
    /// `TRANSITION_MS`, added on top of the app's pixels.
    fn draw_transition(&self, fb: &mut Framebuffer) {
        let strength = (self.transition_ms / TRANSITION_MS).clamp(0.0, 1.0);
        for x in 0..WIDTH {
            let dist_from_edge = match self.transition_edge {
                Direction::Right => WIDTH - 1 - x,
                Direction::Left => x,
            } as f32;
            let alpha = (1.0 - dist_from_edge / TRANSITION_REACH_PX)
                .clamp(0.0, 1.0)
                * strength;
            if alpha <= 0.0 {
                continue;
            }
            let add_g = (alpha * 200.0) as u8;
            let add_b = (alpha * 255.0) as u8;
            for y in 0..HEIGHT {
                let pixel = &mut fb.pixels[Framebuffer::index(x, y)];
                *pixel = Rgb888::new(
                    pixel.r(),
                    pixel.g().saturating_add(add_g),
                    pixel.b().saturating_add(add_b),
                );
            }
        }
    }

    /// A bouncing arrow at the edge the device is tilted toward.
    fn draw_tilt_arrow(&self, fb: &mut Framebuffer) {
        let alpha = self.arrow_fade_ms / ARROW_FADE_MS;
        let color = Rgb888::new(
            (100.0 * alpha) as u8,
            (255.0 * alpha) as u8,
            (255.0 * alpha) as u8,
        );
        let style = PrimitiveStyleBuilder::new()
            .fill_color(color)
            .stroke_color(Rgb888::BLACK)
            .stroke_width(1)
            .build();

        // |cos| gives sharp "impacts" and smooth apexes, like a bouncing ball
        let bounce = ((self.time_ms / 80.0).cos().abs() * 6.0) as i32;
        let cy = HEIGHT as i32 / 2;
        let (base_x, tip_dx) = match self.arrow_direction {
            Direction::Right => (WIDTH as i32 - 5 - bounce, 4),
            Direction::Left => (4 + bounce, -4),
        };

        let _ = Triangle::new(
            Point::new(base_x, cy - 4),
            Point::new(base_x, cy + 4),
            Point::new(base_x + tip_dx, cy),
        )
        .into_styled(style)
        .draw(fb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::message::Message;
    use crate::apps::mta::MtaApp;
    use crate::apps::mta::data::StationState;
    use crate::apps::picture::FRAME_BYTES;
    use crate::control::Pin;
    use crate::input::Accel;
    use crate::net::NetworkStatus;
    use googletest::prelude::*;
    use std::cell::Cell;

    thread_local! {
        static BUILT: Cell<usize> = const { Cell::new(0) };
        static LAST_DT: Cell<f32> = const { Cell::new(0.0) };
    }

    /// Lights one pixel at (id, 0), so tests can tell which app is active;
    /// at (id + 1, 0) while pinned.
    struct Marker(u32);

    impl App for Marker {
        fn update(&mut self, frame: &Frame) {
            LAST_DT.set(frame.dt_ms);
        }
        fn draw(&self, fb: &mut Framebuffer) {
            fb.pixels[Framebuffer::index(self.0, 0)] = Rgb888::WHITE;
        }
        fn pin(&mut self, pin: Option<Pin>) {
            self.0 = self.0 / 10 * 10 + u32::from(pin.is_some());
        }
    }

    fn marker<const ID: u32>() -> Box<dyn App> {
        BUILT.set(BUILT.get() + 1);
        Box::new(Marker(ID))
    }

    fn manager() -> AppManager {
        AppManager::new(vec![
            (AppId::Trains, marker::<10>),
            (AppId::Plasma, marker::<20>),
            (AppId::Settings, marker::<30>),
        ])
    }

    fn frame(dt_ms: f32) -> Frame {
        Frame {
            dt_ms,
            network: NetworkStatus::Connecting,
            accel: Accel::default(),
        }
    }

    /// The marker app currently shown, after the transition has faded
    fn active(apps: &mut AppManager) -> u32 {
        apps.update(&frame(TRANSITION_MS));
        let mut fb = Framebuffer::new();
        apps.draw(&mut fb);
        (0..WIDTH)
            .find(|&x| fb.pixels[Framebuffer::index(x, 0)] == Rgb888::WHITE)
            .unwrap_or(u32::MAX)
    }

    #[gtest]
    fn starts_on_the_first_app_and_wraps_both_ways() {
        let mut apps = manager();
        expect_that!(active(&mut apps), eq(10));
        apps.handle(InputEvent::Previous);
        expect_that!(active(&mut apps), eq(30));
        apps.handle(InputEvent::Next);
        apps.handle(InputEvent::Next);
        expect_that!(active(&mut apps), eq(20));
    }

    #[gtest]
    fn switching_builds_a_fresh_app() {
        let mut apps = manager();
        let before = BUILT.get();
        apps.handle(InputEvent::Next);
        expect_that!(BUILT.get(), eq(before + 1));
    }

    #[gtest]
    fn a_requested_screen_leaves_by_itself() {
        let mut apps = manager();
        apps.show(Show::App(AppId::Plasma), Some(5));
        expect_that!(active(&mut apps), eq(20));
        expect_that!(
            apps.showing(),
            eq(&Showing {
                showing: "plasma",
                requested: true,
                seconds_left: Some(4),
                sent: None,
            })
        );
        apps.update(&frame(4000.0));
        expect_that!(active(&mut apps), eq(10));
        expect_that!(
            apps.showing(),
            eq(&Showing {
                showing: "trains",
                requested: false,
                seconds_left: None,
                sent: None,
            })
        );
    }

    #[gtest]
    fn a_requested_screen_can_stay_until_told_otherwise() {
        let mut apps = manager();
        apps.show(Show::App(AppId::Plasma), None);
        apps.update(&frame(1e9));
        expect_that!(active(&mut apps), eq(20));
        expect_that!(apps.showing().seconds_left, none());
        apps.back_to_normal();
        expect_that!(active(&mut apps), eq(10));
    }

    #[gtest]
    fn a_button_dismisses_a_requested_screen_but_tilting_does_not() {
        let mut apps = manager();
        apps.show(Show::App(AppId::Plasma), None);
        apps.handle(InputEvent::Tilt(0.1));
        expect_that!(active(&mut apps), eq(20));
        apps.handle(InputEvent::Next);
        expect_that!(active(&mut apps), eq(10), "back, not onward");
        apps.handle(InputEvent::Next);
        expect_that!(active(&mut apps), eq(20));
    }

    #[gtest]
    fn pins_the_trains_app_in_place_when_it_is_active() {
        let mut apps = manager();
        let before = BUILT.get();
        apps.show(Show::Pinned(Pin::Weather), None);
        expect_that!(active(&mut apps), eq(11), "pinned");
        expect_that!(BUILT.get(), eq(before), "no second copy");
        expect_that!(apps.showing().showing, eq("weather"));
        apps.show(Show::App(AppId::Trains), None);
        expect_that!(active(&mut apps), eq(10), "rotating again");
    }

    #[gtest]
    fn borrows_the_trains_app_when_another_is_active() {
        let mut apps = manager();
        apps.handle(InputEvent::Next);
        apps.show(Show::Pinned(Pin::Route("G")), None);
        expect_that!(active(&mut apps), eq(11));
        expect_that!(apps.showing().showing, eq("G"));
        apps.back_to_normal();
        expect_that!(active(&mut apps), eq(20));
    }

    #[gtest]
    fn shows_messages() {
        let mut apps = manager();
        let message = Message::new("hi", Rgb888::RED);
        apps.show(Show::Message(message), Some(60));
        expect_that!(active(&mut apps), eq(u32::MAX), "covers the app");
        expect_that!(apps.showing().showing, eq("message"));
    }

    /// All white, so the marker is at 0
    fn picture() -> Show {
        let frame = vec![255; FRAME_BYTES];
        Show::Picture(Picture::new(frame, 100).unwrap())
    }

    #[gtest]
    fn a_picture_joins_the_rotation() {
        let mut apps = manager();
        apps.show(picture(), None);
        expect_that!(active(&mut apps), eq(0));
        expect_that!(apps.showing().showing, eq("picture"));
        apps.handle(InputEvent::Next);
        expect_that!(active(&mut apps), eq(10), "after it comes the first");
        apps.handle(InputEvent::Previous);
        expect_that!(active(&mut apps), eq(0), "and back");
        apps.handle(InputEvent::Previous);
        expect_that!(active(&mut apps), eq(30), "before it comes the last");
    }

    #[gtest]
    fn a_script_joins_the_rotation_in_place_of_a_picture() {
        let trains = || MtaApp::with_state(StationState::Loading);
        let mut apps = manager();
        apps.show(picture(), None);
        let script = Script::start("trains; fill(255)", trains).unwrap();
        apps.show_script(script, Some(5));
        expect_that!(apps.showing().showing, eq("script"));
        expect_that!(apps.showing().sent, some(eq("script")));
        apps.handle(InputEvent::Next);
        expect_that!(apps.showing().showing, not(eq("script")));
        apps.handle(InputEvent::Previous);
        expect_that!(apps.showing().showing, eq("script"));
    }

    #[gtest]
    fn a_picture_moves_on_when_its_time_is_up_but_can_be_returned_to() {
        let mut apps = manager();
        apps.handle(InputEvent::Next);
        apps.show(picture(), Some(5));
        apps.show(picture(), Some(5));
        expect_that!(active(&mut apps), eq(0));
        expect_that!(apps.showing().seconds_left, some(eq(4)));
        apps.update(&frame(4000.0));
        expect_that!(active(&mut apps), eq(20), "back where it was");

        apps.show(Show::Latest("picture"), None);
        apps.update(&frame(1e9));
        expect_that!(active(&mut apps), eq(0));
        apps.back_to_normal();
        expect_that!(active(&mut apps), eq(20));
    }

    #[gtest]
    fn rotating_to_a_picture_stays_on_it() {
        let mut apps = manager();
        apps.show(picture(), Some(5));
        apps.handle(InputEvent::Next);
        apps.handle(InputEvent::Previous);
        apps.update(&frame(1e9));
        expect_that!(active(&mut apps), eq(0));
    }

    #[gtest]
    fn a_covered_picture_comes_back_with_its_time_left() {
        let mut apps = manager();
        apps.show(picture(), Some(5));
        apps.show(Show::App(AppId::Trains), Some(60));
        apps.update(&frame(60_000.0));
        expect_that!(apps.showing().showing, eq("picture"));
        expect_that!(apps.showing().seconds_left, some(eq(5)));
    }

    #[gtest]
    fn there_is_no_picture_until_one_is_sent() {
        let mut apps = manager();
        apps.show(Show::Latest("picture"), None);
        expect_that!(active(&mut apps), eq(10));
        expect_that!(apps.showing().sent, none());
    }

    #[gtest]
    fn forwards_frames_to_the_active_app() {
        let mut apps = manager();
        apps.update(&frame(16.0));
        expect_that!(LAST_DT.get(), eq(16.0));
    }

    #[gtest]
    #[should_panic(expected = "at least one app")]
    fn needs_an_app() {
        let _ = AppManager::new(vec![]);
    }

    /// How much the overlay brightened the given column's blue channel
    fn blue_at(apps: &AppManager, x: u32) -> u8 {
        let mut fb = Framebuffer::new();
        apps.draw(&mut fb);
        fb.pixels[Framebuffer::index(x, HEIGHT - 1)].b()
    }

    #[gtest]
    fn switching_flashes_the_edge_swiped_toward_then_fades() {
        let mut apps = manager();
        apps.handle(InputEvent::Next);
        expect_that!(blue_at(&apps, WIDTH - 1), eq(255), "right edge, full");
        expect_that!(blue_at(&apps, 0), eq(0), "left edge untouched");

        apps.update(&frame(TRANSITION_MS / 2.0));
        expect_that!(blue_at(&apps, WIDTH - 1), eq(127), "half faded");

        apps.handle(InputEvent::Previous);
        expect_that!(blue_at(&apps, 0), eq(255), "left edge");
        expect_that!(blue_at(&apps, WIDTH - 1), eq(0));

        apps.update(&frame(TRANSITION_MS));
        expect_that!(blue_at(&apps, 0), eq(0), "faded out");
    }

    fn arrow_pixels(apps: &AppManager, x_range: std::ops::Range<u32>) -> usize {
        let mut fb = Framebuffer::new();
        apps.draw(&mut fb);
        x_range
            // Row 0 holds the marker apps' pixels; the arrow is mid-height
            .flat_map(|x| (1..HEIGHT).map(move |y| (x, y)))
            .filter(|&(x, y)| fb.pixels[Framebuffer::index(x, y)].g() > 0)
            .count()
    }

    #[gtest]
    fn tilting_shows_an_arrow_on_that_side_until_released() {
        let mut apps = manager();
        apps.update(&frame(TRANSITION_MS));
        let left = 0..16;
        let right = WIDTH - 16..WIDTH;

        apps.handle(InputEvent::Tilt(1.0));
        apps.update(&frame(ARROW_FADE_MS));
        expect_that!(arrow_pixels(&apps, right.clone()), gt(0));
        expect_that!(arrow_pixels(&apps, left.clone()), eq(0));

        apps.handle(InputEvent::Tilt(-1.0));
        apps.handle(InputEvent::Tilt(-1.0));
        apps.update(&frame(ARROW_FADE_MS));
        expect_that!(arrow_pixels(&apps, left.clone()), gt(0));

        // Without tilt events the tilt decays and the arrow fades out
        for _ in 0..10 {
            apps.update(&frame(ARROW_FADE_MS));
        }
        expect_that!(
            arrow_pixels(&apps, left) + arrow_pixels(&apps, right),
            eq(0)
        );
    }
}
