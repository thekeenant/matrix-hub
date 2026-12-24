//! A compiled script, and what it can see.

use super::drawing::{self, Canvas};
use crate::apps::mta::data::StationData;
use crate::apps::mta::render::resolve_destination;
use crate::apps::mta::weather::forecast::Forecast;
use anyhow::{Result, anyhow};
use rhai::packages::{
    ArithmeticPackage, BasicArrayPackage, BasicIteratorPackage,
    BasicMapPackage, BasicMathPackage, LanguageCorePackage, LogicPackage,
    MoreStringPackage, Package,
};
use rhai::{AST, Array, Dynamic, Engine, EvalAltResult, Map, Scope};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A frame that takes longer than this ends the script
const LONGEST_FRAME: Duration = Duration::from_millis(500);
/// How often to look at the clock, in script operations
const CLOCK_CHECK: u64 = 128;

/// The trains and the weather, for scripts that use them.
#[derive(Clone, Debug, Default)]
pub struct Data {
    pub weather: Option<Forecast>,
    pub stations: Vec<StationData>,
}

/// Something new for the next frame.
#[derive(Debug, Default)]
pub struct Input {
    pub dt_ms: f32,
    /// `None` if it's the same as before
    pub data: Option<Data>,
}

pub struct Program {
    engine: Engine,
    ast: AST,
    scope: Scope<'static>,
    pub canvas: Canvas,
    deadline: Rc<Cell<Instant>>,
    elapsed_ms: f32,
}

impl Program {
    pub fn compile(source: &str) -> Result<Self> {
        let canvas = Canvas::default();
        let deadline = Rc::new(Cell::new(Instant::now()));
        let engine = engine(&canvas, &deadline);
        let ast = engine.compile(source).map_err(|e| anyhow!("{e}"))?;
        let mut scope = Scope::new();
        scope
            .push("t", 0.0f32)
            .push("dt", 0.0f32)
            .push("state", Map::new())
            .push_dynamic("weather", Dynamic::UNIT)
            .push("trains", Array::new());
        Ok(Self {
            engine,
            ast,
            scope,
            canvas,
            deadline,
            elapsed_ms: 0.0,
        })
    }

    /// Draw the next frame on the canvas.
    pub fn run(&mut self, input: Input) -> Result<()> {
        self.elapsed_ms += input.dt_ms;
        self.scope.set_value("t", self.elapsed_ms / 1000.0);
        self.scope.set_value("dt", input.dt_ms / 1000.0);
        if let Some(data) = input.data {
            self.scope.set_value("weather", weather(data.weather));
            self.scope.set_value("trains", arrivals(&data.stations));
        }
        self.canvas.borrow_mut().clear();
        self.deadline.set(Instant::now() + LONGEST_FRAME);
        let variables = self.scope.len();
        let outcome =
            self.engine.run_ast_with_scope(&mut self.scope, &self.ast);
        // What the script declared itself is gone in the next frame
        self.scope.rewind(variables);
        outcome.map_err(|e| describe(&e))
    }
}

fn describe(error: &EvalAltResult) -> anyhow::Error {
    match error {
        EvalAltResult::ErrorTerminated(..) => anyhow!(
            "The script took longer than {} ms for one frame",
            LONGEST_FRAME.as_millis()
        ),
        _ => anyhow!("{error}"),
    }
}

fn weather(forecast: Option<Forecast>) -> Dynamic {
    forecast.map_or(Dynamic::UNIT, |forecast| {
        Dynamic::from_map(Map::from([
            ("temperature".into(), forecast.temperature.into()),
            ("high".into(), forecast.high.into()),
            ("low".into(), forecast.low.into()),
            ("summary".into(), forecast.summary.into()),
            ("sky".into(), forecast.sky.name().into()),
            ("is_day".into(), forecast.is_day.into()),
            ("is_wet".into(), forecast.is_wet.into()),
        ]))
    })
}

fn arrivals(stations: &[StationData]) -> Array {
    let platforms = stations.iter().flat_map(|s| s.state.platforms());
    platforms
        .flat_map(|platform| {
            platform.trains.iter().map(|train| {
                let destination =
                    resolve_destination(train, &platform.direction);
                let minutes = (train.arrives_in_secs / 60) as i32;
                Dynamic::from_map(Map::from([
                    ("route".into(), train.route.clone().into()),
                    ("direction".into(), platform.direction.clone().into()),
                    ("destination".into(), destination.into()),
                    ("minutes".into(), minutes.into()),
                ]))
            })
        })
        .collect()
}

fn engine(canvas: &Canvas, deadline: &Rc<Cell<Instant>>) -> Engine {
    let mut engine = Engine::new_raw();
    engine
        .register_global_module(LanguageCorePackage::new().as_shared_module())
        .register_global_module(BasicIteratorPackage::new().as_shared_module())
        .register_global_module(ArithmeticPackage::new().as_shared_module())
        .register_global_module(LogicPackage::new().as_shared_module())
        .register_global_module(BasicMathPackage::new().as_shared_module())
        .register_global_module(BasicArrayPackage::new().as_shared_module())
        .register_global_module(BasicMapPackage::new().as_shared_module())
        .register_global_module(MoreStringPackage::new().as_shared_module());
    // A script's stack and the sign's memory are small
    engine
        .set_max_expr_depths(24, 16)
        .set_max_call_levels(6)
        .set_max_variables(64)
        .set_max_functions(32)
        .set_max_string_size(1024)
        .set_max_array_size(2048)
        .set_max_map_size(256);
    let deadline = Rc::clone(deadline);
    engine.on_progress(move |operations| {
        let late =
            operations % CLOCK_CHECK == 0 && Instant::now() > deadline.get();
        late.then_some(Dynamic::UNIT)
    });
    drawing::register(&mut engine, canvas);
    engine
}
