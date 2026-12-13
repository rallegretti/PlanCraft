//! Time-phased workload, capacity and over-allocation analysis.
//!
//! Every assignment's work is spread across the working time of its task
//! (shaped by the assignment's [`WorkContour`]) and compared against each
//! resource's capacity: working minutes on the resource's calendar multiplied
//! by its available units on that date.

use std::collections::{BTreeMap, HashMap};

use crate::dates::prelude::*;
use serde::{Deserialize, Serialize};

use crate::calendar::{CalLayer, WorkCal};
use crate::dates::today;
use crate::duration::Minutes;
use crate::ids::*;
use crate::model::*;
use crate::schedule::task_calendar;

/// Size of the buckets used for time-phased data.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Granularity {
    #[default]
    Day,
    Week,
    Month,
}

impl Granularity {
    /// First day of the bucket containing `d` (weeks start on Monday).
    pub fn bucket_start(self, d: Date) -> Date {
        match self {
            Granularity::Day => d,
            Granularity::Week => d.checked_sub_days(Days::new(u64::from(d.weekday().num_days_from_monday()))).unwrap_or(d),
            Granularity::Month => d.with_day(1).unwrap_or(d),
        }
    }

    /// First day of the bucket after the one starting at `start`.
    pub fn next(self, start: Date) -> Date {
        match self {
            Granularity::Day => start.checked_add_days(Days::new(1)).unwrap_or(Date::MAX),
            Granularity::Week => start.checked_add_days(Days::new(7)).unwrap_or(Date::MAX),
            Granularity::Month => {
                let (y, m) = if start.month32() == 12 { (start.year32() + 1, 1) } else { (start.year32(), start.month32() + 1) };
                crate::dates::ymd(y, m, 1).unwrap_or(Date::MAX)
            }
        }
    }

    /// Bucket start dates covering `[from, to]`.
    pub fn buckets(self, from: Date, to: Date) -> Vec<Date> {
        let mut out = Vec::new();
        let mut d = self.bucket_start(from);
        while d <= to && out.len() < 5000 {
            out.push(d);
            let next = self.next(d);
            if next <= d {
                break;
            }
            d = next;
        }
        out
    }
}

/// Work of one assignment per day, in minutes (fractional to avoid rounding drift).
pub fn assignment_daily_work(p: &Project, a: &Assignment) -> BTreeMap<Date, f64> {
    let Some(ti) = p.task_index(a.task) else {
        return BTreeMap::new();
    };
    let Some(t) = p.tasks.get(ti) else {
        return BTreeMap::new();
    };
    let (Some(s), Some(f)) = (t.sched.start, t.sched.finish) else {
        return BTreeMap::new();
    };
    let cal = task_calendar(p, ti);
    distribute_task(&cal, t.elapsed, &task_spans(t, s, f), a.work as f64, a.contour)
}

/// The cost of one assignment booked on each day, following the resource's accrual (issue 70.1):
/// prorated cost follows the work day by day (a material's, over the task's working time);
/// Start books it all on the task's first day and End on its last; a Cost resource's amount
/// books when the task finishes. A whole-cost booking on a task with no dates (or an unscheduled
/// one) lands on the status date, or today.
pub fn assignment_daily_cost(p: &Project, a: &Assignment) -> BTreeMap<Date, f64> {
    let (Some(ti), Some(r)) = (p.task_index(a.task), p.resource(a.resource)) else {
        return BTreeMap::new();
    };
    let Some(t) = p.tasks.get(ti) else {
        return BTreeMap::new();
    };
    let cost = a.cost_with(r);
    if cost == 0.0 || !cost.is_finite() {
        return BTreeMap::new();
    }
    let day_of = |pick: &dyn Fn(&Task) -> Option<DateTime>| -> Date {
        pick(t).map(|d| d.date()).or_else(|| t.sched.start.map(|s| s.date())).unwrap_or_else(|| p.status_date.unwrap_or_else(today))
    };
    let all = |d: Date| [(d, cost)].into_iter().collect::<BTreeMap<Date, f64>>();
    match r.accrual {
        Accrual::Start => all(day_of(&|t: &Task| t.sched.start)),
        Accrual::End => all(day_of(&|t: &Task| t.sched.finish)),
        Accrual::Prorated if r.kind == ResourceType::Cost => all(day_of(&|t: &Task| t.sched.finish)),
        Accrual::Prorated => {
            // Cost follows the work: the share of each day's work. A material (or a work
            // resource before any work is laid out) has no work to follow: its cost spreads
            // over the task's working time, as its consumption does. A zero-length task (a
            // milestone) has no time to spread over: its cost books at that moment.
            let work = assignment_daily_work(p, a);
            let total: f64 = work.values().sum();
            if total > 0.0 && total.is_finite() {
                return work.into_iter().map(|(d, w)| (d, cost * w / total)).collect();
            }
            let (Some(s), Some(f)) = (t.sched.start, t.sched.finish) else {
                return all(day_of(&|t: &Task| t.sched.start));
            };
            if f <= s {
                return all(s.date());
            }
            let cal = task_calendar(p, ti);
            distribute_task(&cal, t.elapsed, &task_spans(t, s, f), cost, a.contour)
        }
    }
}

/// The working spans of a scheduled task: its parts when it is split, else start to finish.
pub fn task_spans(t: &Task, start: DateTime, finish: DateTime) -> Vec<(DateTime, DateTime)> {
    if t.sched.parts.is_empty() { vec![(start, finish)] } else { t.sched.parts.clone() }
}

/// Spreads `work` over the working time of `[start, finish)` following `contour`.
pub fn distribute(cal: &WorkCal, start: DateTime, finish: DateTime, work: f64, contour: WorkContour) -> BTreeMap<Date, f64> {
    distribute_spans(cal, &[(start, finish)], work, contour)
}

/// Spreads `work` over the working time of `spans` (in order, not overlapping) following
/// `contour`, as if they were one stretch: a split task does no work during its pauses.
pub fn distribute_spans(cal: &WorkCal, spans: &[(DateTime, DateTime)], work: f64, contour: WorkContour) -> BTreeMap<Date, f64> {
    let (Some(&(start, _)), Some(&(_, finish))) = (spans.first(), spans.last()) else {
        return BTreeMap::new();
    };
    if work <= 0.0 || finish <= start {
        return BTreeMap::new();
    }
    let mut per_day: BTreeMap<Date, f64> = BTreeMap::new();
    for &(a, b) in spans.iter().filter(|(a, b)| a < b) {
        for d in a.date().iter_days().take_while(|d| *d <= b.date()) {
            let wm = cal.working_minutes_within(d, a, b) as f64;
            if wm > 0.0 {
                *per_day.entry(d).or_default() += wm;
            }
        }
    }
    let days: Vec<(Date, f64)> = per_day.into_iter().collect();
    weigh(&days, start, finish, work, contour)
}

/// Spreads `work` over all the time of `spans`, nights and non-working days included: the work
/// of an elapsed-duration task, which runs around the clock.
pub fn distribute_elapsed(spans: &[(DateTime, DateTime)], work: f64, contour: WorkContour) -> BTreeMap<Date, f64> {
    let (Some(&(start, _)), Some(&(_, finish))) = (spans.first(), spans.last()) else {
        return BTreeMap::new();
    };
    if work <= 0.0 || finish <= start {
        return BTreeMap::new();
    }
    let mut per_day: BTreeMap<Date, f64> = BTreeMap::new();
    for &(a, b) in spans.iter().filter(|(a, b)| a < b) {
        for d in a.date().iter_days().take_while(|d| *d <= b.date()) {
            let midnight = d.and_time(Time::MIN);
            let from = a.max(midnight);
            let to = b.min(crate::calendar::shift(midnight, 24 * 60));
            let m = to.signed_duration_since(from).num_minutes() as f64;
            if m > 0.0 {
                *per_day.entry(d).or_default() += m;
            }
        }
    }
    let days: Vec<(Date, f64)> = per_day.into_iter().collect();
    weigh(&days, start, finish, work, contour)
}

/// Spreads a task's work over its spans: its working time, or all of the time for an elapsed task.
pub fn distribute_task(
    cal: &WorkCal,
    elapsed: bool,
    spans: &[(DateTime, DateTime)],
    work: f64,
    contour: WorkContour,
) -> BTreeMap<Date, f64> {
    if elapsed { distribute_elapsed(spans, work, contour) } else { distribute_spans(cal, spans, work, contour) }
}

/// Spreads `work` over `days` in proportion to their minutes (`(day, minutes)`) shaped by
/// `contour`; evenly over the calendar days from `start` to `finish` when there are none.
fn weigh(days: &[(Date, f64)], start: DateTime, finish: DateTime, work: f64, contour: WorkContour) -> BTreeMap<Date, f64> {
    let mut out = BTreeMap::new();
    let total: f64 = days.iter().map(|(_, w)| w).sum();
    if total <= 0.0 {
        // No working time in span (e.g. elapsed-time task): spread evenly over calendar days.
        let n = finish.date().signed_duration_since(start.date()).num_days().max(0) + 1;
        for d in start.date().iter_days().take(usize::try_from(n).unwrap_or(0)) {
            out.insert(d, work / n as f64);
        }
        return out;
    }
    let mut cum = 0.0;
    let weights: Vec<f64> = days
        .iter()
        .map(|(_, wm)| {
            let x = (cum + wm / 2.0) / total;
            cum += wm;
            contour.weight(x) * wm
        })
        .collect();
    let wsum: f64 = weights.iter().sum();
    for ((day, _), w) in days.iter().zip(weights) {
        out.insert(*day, work * w / wsum);
    }
    out
}

/// Working calendar of a resource (base calendar plus personal exceptions).
pub fn resource_calendar<'a>(p: &'a Project, r: &'a Resource) -> WorkCal<'a> {
    let base = r.calendar.and_then(|c| p.calendar(c)).unwrap_or_else(|| p.base_calendar());
    WorkCal::from_layers(vec![CalLayer::new(base, &r.exceptions)])
}

/// Capacity in minutes of a resource on a day: working minutes × available units.
pub fn capacity_on(cal: &WorkCal, r: &Resource, d: Date) -> f64 {
    cal.working_minutes_on(d) as f64 * r.units_on(d)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PeriodLoad {
    pub start: Date,
    /// Minutes of available working time (capacity).
    pub capacity: f64,
    /// Minutes of planned work.
    pub load: f64,
    pub overallocated: bool,
}

impl PeriodLoad {
    /// Load as a fraction of capacity (`f64::INFINITY` when there is load but no capacity).
    pub fn utilization(&self) -> f64 {
        if self.capacity > 0.0 {
            self.load / self.capacity
        } else if self.load > 0.0 {
            f64::INFINITY
        } else {
            0.0
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AssignmentLoad {
    pub assignment: AssignmentId,
    pub task: TaskId,
    pub task_name: String,
    /// Load per period (aligned with `WorkloadReport::periods`).
    pub load: Vec<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ResourceLoad {
    pub resource: ResourceId,
    pub name: String,
    pub periods: Vec<PeriodLoad>,
    pub assignments: Vec<AssignmentLoad>,
    /// Total planned work of the resource in the whole project (minutes).
    pub total_work: Minutes,
    pub actual_work: Minutes,
    /// Complexity points assigned (split between co-assigned resources by units).
    pub complexity_points: f64,
    /// Load within the reported window.
    pub window_load: f64,
    pub window_capacity: f64,
    /// Overallocated on at least one day in the window.
    pub overallocated: bool,
    /// Days within the window on which the resource is overallocated.
    pub overallocated_days: Vec<Date>,
}

impl ResourceLoad {
    pub fn utilization(&self) -> f64 {
        if self.window_capacity > 0.0 { self.window_load / self.window_capacity } else { 0.0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WorkloadReport {
    pub granularity: Granularity,
    pub from: Date,
    pub to: Date,
    pub periods: Vec<Date>,
    pub resources: Vec<ResourceLoad>,
    /// Estimated work of tasks without work resources, per period.
    pub unassigned: Vec<f64>,
}

/// Daily load per resource for the whole project.
pub fn daily_loads(p: &Project) -> HashMap<ResourceId, BTreeMap<Date, f64>> {
    let mut map: HashMap<ResourceId, BTreeMap<Date, f64>> = HashMap::new();
    for a in &p.assignments {
        let Some(r) = p.resource(a.resource) else {
            continue;
        };
        if r.kind != ResourceType::Work || p.task(a.task).is_none_or(|t| !t.active) {
            continue;
        }
        let entry = map.entry(a.resource).or_default();
        for (d, w) in assignment_daily_work(p, a) {
            *entry.entry(d).or_default() += w;
        }
    }
    map
}

/// Days on which each resource is overallocated (over the whole project).
pub fn overallocations(p: &Project) -> Vec<(ResourceId, Vec<Date>)> {
    let loads = daily_loads(p);
    let mut out = Vec::new();
    for r in &p.resources {
        let Some(days) = loads.get(&r.id) else {
            continue;
        };
        let cal = resource_calendar(p, r);
        let over: Vec<Date> = days.iter().filter(|(d, load)| **load > capacity_on(&cal, r, **d) + 0.5).map(|(d, _)| *d).collect();
        if !over.is_empty() {
            out.push((r.id, over));
        }
    }
    out
}

/// Longest window a workload report covers (about 20 years).
pub const MAX_WINDOW_DAYS: u64 = 20 * 366;

/// Builds a time-phased workload report for `[from, to]` (at most [`MAX_WINDOW_DAYS`] long).
pub fn workload(p: &Project, from: Date, to: Date, granularity: Granularity) -> WorkloadReport {
    let to = to.min(from.checked_add_days(Days::new(MAX_WINDOW_DAYS)).unwrap_or(Date::MAX));
    let periods = granularity.buckets(from, to);
    let bucket_of = |d: Date| -> Option<usize> {
        if d < from || d > to {
            return None;
        }
        let b = granularity.bucket_start(d);
        periods.binary_search(&b).ok()
    };

    let mut resources = Vec::new();
    for r in &p.resources {
        let cal = resource_calendar(p, r);
        let mut periods_load: Vec<PeriodLoad> =
            periods.iter().map(|&start| PeriodLoad { start, capacity: 0.0, load: 0.0, overallocated: false }).collect();
        let mut daily: BTreeMap<Date, f64> = BTreeMap::new();
        let mut assignment_loads = Vec::new();
        let mut total_work = 0;
        let mut actual_work = 0;
        let mut points = 0.0;
        for a in p.assignments_for_resource(r.id) {
            let Some(t) = p.task(a.task) else { continue };
            total_work += a.work;
            actual_work += a.actual_work
                + p.time_entries.iter().filter(|e| e.task == a.task && e.resource == r.id).map(|e| e.minutes).sum::<Minutes>();
            if let Some(Estimate::Complexity { points: pts }) = t.estimate {
                let total_units: f64 = p.assignments_for_task(t.id).map(|x| x.units).sum();
                if total_units > 0.0 {
                    points += pts * a.units / total_units;
                }
            }
            if r.kind != ResourceType::Work || !t.active {
                continue;
            }
            let mut per = vec![0.0; periods.len()];
            for (d, w) in assignment_daily_work(p, a) {
                *daily.entry(d).or_default() += w;
                if let Some(slot) = bucket_of(d).and_then(|b| per.get_mut(b)) {
                    *slot += w;
                }
            }
            assignment_loads.push(AssignmentLoad { assignment: a.id, task: t.id, task_name: t.name.clone(), load: per });
        }
        let mut over_days = Vec::new();
        for d in from.iter_days().take_while(|d| *d <= to) {
            let cap = if r.kind == ResourceType::Work { capacity_on(&cal, r, d) } else { 0.0 };
            let load = daily.get(&d).copied().unwrap_or(0.0);
            if let Some(period) = bucket_of(d).and_then(|b| periods_load.get_mut(b)) {
                period.capacity += cap;
                period.load += load;
                if load > cap + 0.5 {
                    period.overallocated = true;
                }
            }
            if load > cap + 0.5 {
                over_days.push(d);
            }
        }
        let window_load = periods_load.iter().map(|p| p.load).sum();
        let window_capacity = periods_load.iter().map(|p| p.capacity).sum();
        resources.push(ResourceLoad {
            resource: r.id,
            name: r.name.clone(),
            periods: periods_load,
            assignments: assignment_loads,
            total_work,
            actual_work,
            complexity_points: points,
            window_load,
            window_capacity,
            overallocated: !over_days.is_empty(),
            overallocated_days: over_days,
        });
    }

    // Unassigned estimated work.
    let mut unassigned = vec![0.0; periods.len()];
    for (i, t) in p.tasks.iter().enumerate() {
        if t.sched.is_summary || !t.active || t.sched.work <= 0 {
            continue;
        }
        let has_work_res = p.assignments_for_task(t.id).any(|a| p.resource(a.resource).is_some_and(|r| r.kind == ResourceType::Work));
        if has_work_res {
            continue;
        }
        let (Some(s), Some(f)) = (t.sched.start, t.sched.finish) else {
            continue;
        };
        let cal = task_calendar(p, i);
        for (d, w) in distribute_task(&cal, t.elapsed, &task_spans(t, s, f), t.sched.work as f64, WorkContour::Flat) {
            if let Some(slot) = bucket_of(d).and_then(|b| unassigned.get_mut(b)) {
                *slot += w;
            }
        }
    }

    WorkloadReport { granularity, from, to, periods, resources, unassigned }
}
