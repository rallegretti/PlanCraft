//! # PlanCraft core
//!
//! Project model, working-time calendars, critical-path scheduling, workload
//! analysis, resource leveling, time tracking and document I/O for PlanCraft.
//!
//! ```
//! use plancraft_core::prelude::*;
//!
//! let mut p = Project::new("Example", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
//! let a = p.add_task("Design", None);
//! let b = p.add_task("Build", None);
//! p.link(a.into(), b, LinkType::FS, Lag::None).unwrap();
//! recalculate(&mut p);
//! assert!(p.task(b).unwrap().sched.start > p.task(a).unwrap().sched.start);
//! ```

pub mod baseline;
pub mod bidi;
pub mod board;
pub mod calendar;
pub mod ccpm;
pub mod custom;
pub mod dates;
pub mod duration;
pub mod guard;
pub mod ids;
pub mod io;
pub mod leveling;
pub mod limits;
pub mod links;
pub mod lock;
pub mod model;
pub mod montecarlo;
pub mod mspdi;
pub mod network;
pub mod ops;
pub mod paths;
pub mod print;
pub mod recurring;
pub mod report;
pub mod sample;
pub mod schedule;
pub mod split;
pub mod sync;
pub mod tabular;
pub mod timescale;
pub mod watch;
pub mod workload;
pub mod workspace;

pub mod prelude {
    pub use crate::baseline::{PlanSlot, Scope};
    pub use crate::calendar::{Calendar, CalendarException, TimeRange, WorkCal, WorkWeek};
    pub use crate::custom::{CustomFieldDef, CustomFieldKind, CustomValue, TableLayout};
    pub use crate::dates::{Date, DateTime, Time, Weekday};
    pub use crate::duration::{
        DurationUnit, Lag, Minutes, TimeSettings, TypedDuration, format_duration, format_elapsed, format_work, parse_duration,
        parse_task_duration, parse_work,
    };
    pub use crate::ids::*;
    pub use crate::model::*;
    pub use crate::ops::{PlanError, PlanResult, ProgressUpdate, TrackingReport};
    pub use crate::schedule::{ScheduleReport, recalculate};
    pub use crate::workload::{Granularity, WorkloadReport, workload};
}
