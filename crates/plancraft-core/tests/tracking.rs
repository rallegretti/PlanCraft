#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Progress tracking on split tasks: Update Project, rescheduling, Resume, and actual and
//! remaining duration (regressions found reviewing the status-date work).
//!
//! Default calendar: Mon–Fri, 08:00–12:00 and 13:00–17:00, from Monday 2026-10-19.

use plancraft_core::dates::prelude::*;
use plancraft_core::prelude::*;

use std::collections::BTreeMap;

const DAY: Minutes = 8 * 60;

fn d(m: u32, day: u32) -> Date {
    plancraft_core::dates::ymd(2026, m, day).unwrap()
}

fn dt(m: u32, day: u32, h: u32) -> DateTime {
    d(m, day).and_hms_opt(h, 0, 0).unwrap()
}

fn project() -> Project {
    Project::new("Tracking", d(10, 19))
}

fn task(p: &mut Project, name: &str, duration: Minutes) -> TaskId {
    let id = p.add_task(name, None);
    p.set_duration(id, duration, false).unwrap();
    id
}

fn sched(p: &Project, id: TaskId) -> &TaskSchedule {
    &p.task(id).unwrap().sched
}

/// A 4-day task from Monday, a day done, its rest rescheduled after Friday 10/23.
fn paused_task() -> (Project, TaskId) {
    let mut p = project();
    let t = task(&mut p, "Build", 4 * DAY);
    recalculate(&mut p);
    p.set_percent_complete(t, 25).unwrap();
    recalculate(&mut p);
    let after = p.end_of_working_day(d(10, 23));
    p.reschedule_uncompleted_work(&[], after).unwrap();
    recalculate(&mut p);
    let s = sched(&p, t);
    assert_eq!((s.stop, s.resume, s.finish), (Some(dt(10, 19, 17)), Some(dt(10, 26, 8)), Some(dt(10, 28, 17))));
    (p, t)
}

/// Regression: progress past the pause was laid out inside it, so updating after a reschedule
/// pulled the finish earlier, and updating twice with the same date completed the task.
#[test]
fn updating_a_paused_task_keeps_the_pause_and_its_finish() {
    let (mut p, t) = paused_task();
    let through = p.end_of_working_day(d(10, 27));
    for _ in 0..2 {
        p.update_progress_through(&[], through, ProgressUpdate::Scheduled).unwrap();
        recalculate(&mut p);
        assert_eq!(p.task(t).unwrap().percent_complete, 75, "a day before the pause and two after it");
        let s = sched(&p, t);
        assert_eq!(s.stop, Some(dt(10, 27, 17)));
        assert_eq!(s.resume, Some(dt(10, 28, 8)));
        assert_eq!(s.finish, Some(dt(10, 28, 17)), "the finish does not move");
        assert_eq!(s.parts, vec![(dt(10, 19, 8), dt(10, 19, 17)), (dt(10, 26, 8), dt(10, 28, 17))]);
    }
}

/// Regression: typing a higher % complete on a paused task did the same.
#[test]
fn more_progress_on_a_paused_task_fills_the_part_after_the_pause() {
    let (mut p, t) = paused_task();
    p.set_percent_complete(t, 50).unwrap();
    recalculate(&mut p);
    let s = sched(&p, t);
    assert_eq!((s.stop, s.resume, s.finish), (Some(dt(10, 26, 17)), Some(dt(10, 27, 8)), Some(dt(10, 28, 17))));
    // Lowering progress again keeps the pause: the work left runs up to it, then waits.
    p.set_percent_complete(t, 10).unwrap();
    recalculate(&mut p);
    assert_eq!(sched(&p, t).finish, Some(dt(10, 28, 17)));
    assert_eq!(sched(&p, t).parts.len(), 2);
}

/// Regression: a second reschedule dropped the first pause.
#[test]
fn rescheduling_again_keeps_the_earlier_pause() {
    let (mut p, t) = paused_task();
    p.update_progress_through(&[], p.end_of_working_day(d(10, 27)), ProgressUpdate::Scheduled).unwrap();
    let r = p.reschedule_uncompleted_work(&[], p.end_of_working_day(d(10, 30))).unwrap();
    recalculate(&mut p);
    assert_eq!(r.split, vec![t]);
    let s = sched(&p, t);
    assert_eq!(s.parts, vec![(dt(10, 19, 8), dt(10, 19, 17)), (dt(10, 26, 8), dt(10, 27, 17)), (dt(11, 2, 8), dt(11, 2, 17))]);
    assert_eq!((s.stop, s.resume), (Some(dt(10, 27, 17)), Some(dt(11, 2, 8))));
}

/// Regression: a task in progress with no pause was drawn split overnight or over a weekend,
/// because its resume (the next morning) was compared with its stop (17:00).
#[test]
fn progress_alone_does_not_split_a_task() {
    let mut p = project();
    let t = task(&mut p, "Build", 5 * DAY);
    recalculate(&mut p);
    p.set_percent_complete(t, 80).unwrap();
    recalculate(&mut p);
    let s = sched(&p, t);
    assert_eq!((s.stop, s.resume), (Some(dt(10, 22, 17)), Some(dt(10, 23, 8))));
    assert!(s.parts.is_empty());
}

/// Regression: Resume accepted a date before the stop and kept it, so lowering progress later
/// split the task at a date nobody chose.
#[test]
fn resume_must_be_after_the_stop() {
    let mut p = project();
    let t = task(&mut p, "Build", 4 * DAY);
    recalculate(&mut p);
    p.set_percent_complete(t, 50).unwrap();
    recalculate(&mut p);
    assert!(p.set_resume(t, Some(dt(10, 20, 8))).is_err(), "before the stop (10/20 17:00)");
    assert!(p.task(t).unwrap().splits.is_empty());
    // The next working moment after the stop is no pause at all.
    p.set_resume(t, Some(dt(10, 21, 8))).unwrap();
    assert!(p.task(t).unwrap().splits.is_empty());
    p.set_resume(t, Some(dt(10, 26, 8))).unwrap();
    recalculate(&mut p);
    assert_eq!(sched(&p, t).finish, Some(dt(10, 27, 17)));
    p.set_resume(t, None).unwrap();
    recalculate(&mut p);
    assert_eq!(sched(&p, t).finish, Some(dt(10, 22, 17)));
    assert!(p.task(t).unwrap().splits.is_empty());
}

/// Regression: an actual duration past the plan on a task already complete stretched the
/// duration but kept the old actual finish.
#[test]
fn actual_duration_past_the_plan_moves_the_actual_finish() {
    let mut p = project();
    let t = task(&mut p, "Build", 2 * DAY);
    recalculate(&mut p);
    p.set_percent_complete(t, 100).unwrap();
    recalculate(&mut p);
    assert_eq!(p.task(t).unwrap().actual_finish, Some(dt(10, 20, 17)));
    p.set_actual_duration(t, 4 * DAY).unwrap();
    recalculate(&mut p);
    let tk = p.task(t).unwrap();
    assert_eq!((tk.duration, tk.percent_complete, tk.actual_finish), (4 * DAY, 100, Some(dt(10, 22, 17))));
}

/// Regression: entering remaining (or zero actual) duration on a task with an actual start but
/// no progress cleared the actual start.
#[test]
fn duration_entries_keep_an_actual_start_without_progress() {
    let mut p = project();
    let t = task(&mut p, "Build", 4 * DAY);
    p.task_mut(t).unwrap().actual_start = Some(dt(10, 20, 8));
    recalculate(&mut p);
    p.set_remaining_duration(t, 2 * DAY).unwrap();
    assert_eq!(p.task(t).unwrap().duration, 2 * DAY);
    assert_eq!(p.task(t).unwrap().actual_start, Some(dt(10, 20, 8)));
    p.set_actual_duration(t, 0).unwrap();
    assert_eq!(p.task(t).unwrap().actual_start, Some(dt(10, 20, 8)));
}

/// Regression: resource usage spread a paused task's work across its pause.
#[test]
fn a_paused_task_puts_no_work_in_its_pause() {
    let mut p = project();
    let t = task(&mut p, "Build", 2 * DAY);
    let r = p.add_resource("Ana");
    p.assign(t, r, Some(1.0), None).unwrap();
    recalculate(&mut p);
    p.set_percent_complete(t, 50).unwrap();
    p.set_resume(t, Some(dt(11, 2, 8))).unwrap();
    recalculate(&mut p);
    let a = p.assignments.iter().find(|a| a.task == t).unwrap().clone();
    let days: Vec<(Date, i64)> =
        plancraft_core::workload::assignment_daily_work(&p, &a).into_iter().map(|(d, w)| (d, w.round() as i64)).collect();
    assert_eq!(days, vec![(d(10, 19), DAY), (d(11, 2), DAY)]);
}

/// Regression: rescheduling gave a Start No Earlier Than date to tasks that the paused task's
/// link already moved past the date.
#[test]
fn rescheduling_leaves_successors_of_a_paused_task_to_their_links() {
    let mut p = project();
    let a = task(&mut p, "A", 2 * DAY);
    let b = task(&mut p, "B", DAY);
    p.link_chain(&[a, b]).unwrap();
    recalculate(&mut p);
    p.set_percent_complete(a, 50).unwrap();
    let r = p.reschedule_uncompleted_work(&[], p.end_of_working_day(d(10, 22))).unwrap();
    recalculate(&mut p);
    assert_eq!(r.split, vec![a]);
    assert!(r.constrained.is_empty(), "{:?}", r.constrained);
    assert_eq!(sched(&p, b).start, Some(dt(10, 26, 8)));
}

/// Regression: rescheduling after 2300-12-31 failed with "a date is outside 1900–2300".
#[test]
fn rescheduling_after_the_last_date_says_why() {
    let (mut p, _) = paused_task();
    let last = p.end_of_working_day(plancraft_core::dates::ymd(2300, 12, 31).unwrap());
    let err = p.reschedule_uncompleted_work(&[], last).unwrap_err().to_string();
    assert!(err.contains("2300"), "{err}");
}

/// A summary's actual and remaining duration come from its rolled-up values (the MCP server
/// showed a summary's own stored duration and % complete).
#[test]
fn summary_actual_and_remaining_duration_roll_up() {
    let mut p = project();
    let s = p.add_task("Phase", None);
    let a = p.add_task("A", None);
    let b = p.add_task("B", None);
    p.task_mut(a).unwrap().outline_level = 2;
    p.task_mut(b).unwrap().outline_level = 2;
    p.set_duration(a, 4 * DAY, false).unwrap();
    p.set_duration(b, 4 * DAY, false).unwrap();
    p.link_chain(&[a, b]).unwrap();
    recalculate(&mut p);
    p.set_percent_complete(a, 100).unwrap();
    recalculate(&mut p);
    assert_eq!(p.task(s).unwrap().duration_progress(), (4 * DAY, 4 * DAY));
}

/// Regression: time logged on a Saturday for a task on a 24-hour calendar set its actual start
/// to Monday 08:00 (the start of the next working day on the project calendar).
#[test]
fn logged_time_starts_on_the_tasks_own_calendar() {
    let mut p = project();
    let a = task(&mut p, "Cure", 2 * DAY);
    let b = task(&mut p, "Office", 2 * DAY);
    let cal = p.add_calendar("Around the clock", None).unwrap();
    let id = p.calendars.iter().position(|c| c.id == cal).unwrap();
    p.calendars[id] = plancraft_core::calendar::Calendar::twenty_four_hours(cal);
    p.task_mut(a).unwrap().calendar = Some(cal);
    let r = p.add_resource("Ana");
    let saturday = d(10, 24);
    p.log_time(a, r, saturday, 60, "").unwrap();
    assert_eq!(p.task(a).unwrap().actual_start, Some(dt(10, 24, 0)), "Saturday is a working day for this task");
    // A task on the project calendar still starts at the next working day's start.
    p.log_time(b, r, saturday, 60, "").unwrap();
    assert_eq!(p.task(b).unwrap().actual_start, Some(dt(10, 26, 8)));
}

/// Regression (review): the actual start came from the calendar of all the task's resources
/// together, so time Ben logged on a Saturday he works started the task on Monday because Ana
/// doesn't work Saturdays. It follows the calendar of the one who logged the time.
#[test]
fn logged_time_starts_on_the_workers_calendar() {
    let mut p = project();
    let a = task(&mut p, "Install", 2 * DAY);
    let cal = p.add_calendar("Around the clock", None).unwrap();
    let id = p.calendars.iter().position(|c| c.id == cal).unwrap();
    p.calendars[id] = plancraft_core::calendar::Calendar::twenty_four_hours(cal);
    let ana = p.add_resource("Ana");
    let ben = p.add_resource("Ben");
    p.resource_mut(ben).unwrap().calendar = Some(cal);
    p.assign(a, ana, Some(1.0), None).unwrap();
    p.assign(a, ben, Some(1.0), None).unwrap();
    recalculate(&mut p);
    p.log_time(a, ben, d(10, 24), 60, "").unwrap();
    assert_eq!(p.task(a).unwrap().actual_start, Some(dt(10, 24, 0)), "Ben works Saturdays");
}

// ---------------------------------------------------------------------------
// Interim plans copied into a baseline (PlanCraft's choices beyond Microsoft's pages, which say
// only that the dates are copied; see ms_parity.rs)
// ---------------------------------------------------------------------------

/// "Phase" over A (2 days, fixed cost 100) and B (3 elapsed days), recalculated.
fn costed_phase() -> (Project, TaskId, TaskId, TaskId) {
    let mut p = project();
    let s = p.add_task("Phase", None);
    let a = task(&mut p, "A", 2 * DAY);
    let b = p.add_task("B", None);
    let typed = p.parse_task_duration("3ed").unwrap();
    p.set_typed_duration(b, typed).unwrap();
    p.indent(a).unwrap();
    p.indent(b).unwrap();
    p.task_mut(a).unwrap().fixed_cost = 100.0;
    plancraft_core::schedule::recalculate(&mut p);
    (p, s, a, b)
}

/// Only the dates come from the interim plan: a baseline the task has keeps its other values, a
/// new one takes them from the schedule (as saving the baseline would: an elapsed task's elapsed
/// duration, a summary's cost with its subtasks'), and a task without the interim plan loses the
/// baseline, as with every other copy.
#[test]
fn an_interim_plan_copied_into_a_baseline_moves_only_its_dates() {
    use plancraft_core::baseline::{PlanSlot, Scope, baseline_totals};
    let (mut p, s, a, b) = costed_phase();
    let all = Scope::entire_project();
    p.set_baseline_in(0, &all).unwrap();
    let before = p.task(a).unwrap().baseline_in(0).copied().unwrap();
    // The plan moves on; an interim plan saves where it is now.
    p.task_mut(a).unwrap().constraint = Constraint { kind: ConstraintKind::Snet, date: Some(dt(11, 2, 8)) };
    p.task_mut(a).unwrap().fixed_cost = 250.0;
    p.set_duration(a, 3 * DAY, false).unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    p.save_plan(PlanSlot::Scheduled, PlanSlot::Interim(3), &all).unwrap();
    let (start, finish) = (sched(&p, a).start.unwrap(), sched(&p, a).finish.unwrap());
    assert_eq!(start, dt(11, 2, 8));

    p.save_plan(PlanSlot::Interim(3), PlanSlot::Baseline(0), &all).unwrap();
    let kept = p.task(a).unwrap().baseline_in(0).copied().unwrap();
    assert_eq!((kept.start, kept.finish), (start, finish));
    assert_eq!(before.duration, 2 * DAY, "the old baseline differs from the schedule now (3 days, cost 250)");
    assert_eq!((kept.duration, kept.work, kept.cost), (before.duration, before.work, before.cost), "the other values stay");

    // Into an empty baseline: the same values saving the baseline now would give.
    p.save_plan(PlanSlot::Interim(3), PlanSlot::Baseline(7), &all).unwrap();
    p.set_baseline_in(8, &all).unwrap();
    for id in [s, a, b] {
        let (copied, saved) = (p.task(id).unwrap().baseline_in(7).copied().unwrap(), p.task(id).unwrap().baseline_in(8).copied().unwrap());
        assert_eq!((copied.duration, copied.work, copied.cost), (saved.duration, saved.work, saved.cost), "{id}");
    }
    assert_eq!(p.task(a).unwrap().baseline_in(7).unwrap().duration, 3 * DAY, "the schedule's duration, not the old baseline's");
    assert_eq!(p.task(b).unwrap().baseline_in(7).unwrap().duration, 3 * 1440, "elapsed time for an elapsed task");
    assert_eq!(baseline_totals(&p, 7), baseline_totals(&p, 8), "a summary's cost includes its subtasks'");
    assert_eq!(baseline_totals(&p, 7).0, 250.0);

    // A task without the interim plan loses its value in the target.
    p.clear_plan(PlanSlot::Interim(3), &[b]).unwrap();
    p.save_plan(PlanSlot::Interim(3), PlanSlot::Baseline(7), &all).unwrap();
    assert!(p.task(b).unwrap().baseline_in(7).is_none());
}

// ---------------------------------------------------------------------------
// Cost accrual (issue 70.1): when a resource's cost books against the plan.
// ---------------------------------------------------------------------------

/// A 4-day task (Mon 10/19 – Thu 10/22) with one resource at a rate; no calendar surprises.
fn accrual_plan(accrual: Accrual) -> (Project, TaskId, ResourceId) {
    let mut p = project();
    let r = p.add_resource("Kit");
    {
        let res = p.resource_mut(r).unwrap();
        res.kind = ResourceType::Material;
        res.material_label = "tons".into();
        res.standard_rate = 100.0;
        res.accrual = accrual;
    }
    let t = task(&mut p, "Pour", 4 * DAY);
    p.assign(t, r, Some(8.0), None).unwrap();
    recalculate(&mut p);
    (p, t, r)
}

/// The cost of `p` booked on each day, from its assignments.
fn booked_by_day(p: &Project) -> BTreeMap<Date, f64> {
    let mut out = BTreeMap::new();
    for a in &p.assignments {
        for (day, cost) in plancraft_core::workload::assignment_daily_cost(p, a) {
            *out.entry(day).or_default() += cost;
        }
    }
    out
}

#[test]
fn prorated_cost_follows_the_work() {
    let (p, _, _) = accrual_plan(Accrual::Prorated);
    let days = booked_by_day(&p);
    // 800 total (8 tons at 100), spread evenly over the task's four working days.
    let total: f64 = days.values().sum();
    assert!((total - 800.0).abs() < 1e-6, "{days:?}");
    let amounts: Vec<f64> = days.values().copied().collect();
    assert!(amounts.iter().all(|c| (c - 200.0).abs() < 1e-6), "{days:?}");
    assert_eq!(days.len(), 4, "only working days book");
}

#[test]
fn start_cost_books_on_the_first_day_and_end_on_the_last() {
    let (p, t, _) = accrual_plan(Accrual::Start);
    let days = booked_by_day(&p);
    assert_eq!(days.len(), 1, "{days:?}");
    let start = p.task(t).unwrap().sched.start.unwrap();
    assert_eq!(days.keys().next().copied(), Some(start.date()));
    assert!((days.values().sum::<f64>() - 800.0).abs() < 1e-6);

    let (p, t, _) = accrual_plan(Accrual::End);
    let days = booked_by_day(&p);
    assert_eq!(days.len(), 1, "{days:?}");
    let finish = p.task(t).unwrap().sched.finish.unwrap();
    assert_eq!(days.keys().next().copied(), Some(finish.date()));
    assert!((days.values().sum::<f64>() - 800.0).abs() < 1e-6);
}

/// A Start-accrued resource's whole cost books when its task starts, so at a status date two days
/// in, ACWP holds all of it while a Prorated one holds half. Earned value (BCWP) is progress, not
/// cost, and stays the same either way.
#[test]
fn earned_value_books_cost_by_the_accrual() {
    use plancraft_core::baseline::{PlanSlot, Scope};
    use plancraft_core::report::earned_value;
    let mk = |accrual| {
        let (mut p, t, _) = accrual_plan(accrual);
        p.set_percent_complete(t, 50).unwrap();
        recalculate(&mut p);
        p.set_earned_value_baseline(0).unwrap();
        p.save_plan(PlanSlot::Scheduled, PlanSlot::Baseline(0), &Scope::default()).unwrap();
        p
    };
    let at = dt(10, 21, 12); // Wednesday noon: half-way through the task.
    let prorated = earned_value(&mk(Accrual::Prorated), at).unwrap();
    let start = earned_value(&mk(Accrual::Start), at).unwrap();
    let end = earned_value(&mk(Accrual::End), at).unwrap();
    // Progress (BCWP) does not care when cost books; the baseline cost is 800 (8 tons × 100).
    assert!((prorated.bcwp - start.bcwp).abs() < 1e-6 && (prorated.bcwp - end.bcwp).abs() < 1e-6, "{prorated:?} {start:?}");
    assert!((prorated.bcwp - 400.0).abs() < 1e-6, "{}", prorated.bcwp);
    // Actual cost: prorated books as the work goes (half-way: half), Start all on day one,
    // End nothing until the finish.
    assert!((prorated.acwp - 400.0).abs() < 1.0, "half booked: {}", prorated.acwp);
    assert!((start.acwp - 800.0).abs() < 1.0, "all booked at the start: {}", start.acwp);
    assert!(end.acwp.abs() < 1.0, "nothing booked before the finish: {}", end.acwp);
}

#[test]
fn accrual_survives_an_mspdi_round_trip() {
    let (p, _, _) = accrual_plan(Accrual::End);
    let (xml, _) = plancraft_core::mspdi::to_xml(&p);
    assert!(xml.contains("<AccrueAt>3</AccrueAt>"), "{xml}");
    let (back, notes) = plancraft_core::mspdi::from_xml(&xml, "x").unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(back.resources[0].accrual, Accrual::End);
    // The default is written as 2 (Prorated) and reads back as the default.
    let (p, _, _) = accrual_plan(Accrual::Prorated);
    let (xml, _) = plancraft_core::mspdi::to_xml(&p);
    assert!(xml.contains("<AccrueAt>2</AccrueAt>"), "{xml}");
    let (back, _) = plancraft_core::mspdi::from_xml(&xml, "x").unwrap();
    assert_eq!(back.resources[0].accrual, Accrual::Prorated);
}

/// The resources CSV carries the accrual (issue 70.1) and the export round-trips to text.
#[test]
fn resources_csv_has_an_accrue_column() {
    let (p, _, _) = accrual_plan(Accrual::Start);
    let csv = plancraft_core::tabular::table_to_csv(&p, plancraft_core::tabular::CsvTable::Resources);
    assert!(csv.contains("Accrue"), "{csv}");
    assert!(csv.contains("Start"), "{csv}");
}

/// Review of the accrual work: a Prorated COST resource books at the finish in the daily map,
/// and earned value books it the same way (both engines must agree).
#[test]
fn a_cost_resources_amount_books_the_same_in_ev_and_the_daily_map() {
    use plancraft_core::baseline::{PlanSlot, Scope};
    use plancraft_core::report::earned_value;
    let mut p = project();
    let r = p.add_resource("Contingency");
    {
        let res = p.resource_mut(r).unwrap();
        res.kind = ResourceType::Cost;
        res.category = ResourceCategory::Other;
        res.accrual = Accrual::Prorated;
    }
    let t = task(&mut p, "Build", 4 * DAY);
    let a = p.assign(t, r, None, None).unwrap();
    p.assignments.iter_mut().find(|x| x.id == a).unwrap().cost = -500.0; // a credit: negatives are legal
    recalculate(&mut p);
    p.set_earned_value_baseline(0).unwrap();
    p.save_plan(PlanSlot::Scheduled, PlanSlot::Baseline(0), &Scope::default()).unwrap();
    recalculate(&mut p);

    // Daily map: the whole amount (signed) on the finish day.
    let days = booked_by_day(&p);
    assert_eq!(days.len(), 1, "{days:?}");
    assert_eq!(days.keys().next().copied(), Some(d(10, 22)));
    assert!((days.values().sum::<f64>() + 500.0).abs() < 1e-9, "{days:?}");

    // EV before the finish: nothing booked; at the finish: all of it. The same numbers the
    // daily map implies.
    let during = earned_value(&p, dt(10, 20, 12)).unwrap();
    assert!(during.acwp.abs() < 1e-9, "{}", during.acwp);
    let after = earned_value(&p, dt(10, 23, 8)).unwrap();
    assert!((after.acwp + 500.0).abs() < 1e-9, "{}", after.acwp);
}

/// Review: a milestone has no span to spread over — a material's cost books at its moment
/// (both in the daily map), not vanishing.
#[test]
fn a_milestones_material_cost_books_at_the_milestone() {
    let mut p = project();
    let r = p.add_resource("Trophy");
    {
        let res = p.resource_mut(r).unwrap();
        res.kind = ResourceType::Material;
        res.material_label = "pcs".into();
        res.standard_rate = 90.0;
    }
    let m = p.add_milestone("Ceremony", None);
    recalculate(&mut p);
    p.assign(m, r, Some(2.0), None).unwrap();
    recalculate(&mut p);
    let days = booked_by_day(&p);
    assert_eq!(days.len(), 1, "{days:?}");
    let at = p.task(m).unwrap().sched.start.unwrap().date();
    assert_eq!((*days.keys().next().unwrap(), *days.values().next().unwrap()), (at, 180.0));
}

/// Review: all-prorated backwards compatibility — with several assignments on one task, EV's
/// ACWP equals the laid-out cost times the actual ratio (the old formula, evaluated the same
/// way the old code did: one product of the whole cost), within float rounding.
#[test]
fn all_prorated_ev_matches_the_old_formula() {
    use plancraft_core::baseline::{PlanSlot, Scope};
    use plancraft_core::report::earned_value;
    let mut p = project();
    let ana = p.add_resource("Ana");
    let ben = p.add_resource("Ben");
    for (id, rate) in [(ana, 85.0), (ben, 95.0)] {
        p.resource_mut(id).unwrap().standard_rate = rate;
    }
    let t = task(&mut p, "Build", 4 * DAY);
    p.assign(t, ana, Some(0.5), None).unwrap();
    p.assign(t, ben, Some(1.5), None).unwrap();
    recalculate(&mut p);
    p.set_percent_complete(t, 50).unwrap();
    recalculate(&mut p);
    p.set_earned_value_baseline(0).unwrap();
    p.save_plan(PlanSlot::Scheduled, PlanSlot::Baseline(0), &Scope::default()).unwrap();
    recalculate(&mut p);
    let ev = earned_value(&p, dt(10, 20, 17)).unwrap();
    let cost = p.task(t).unwrap().sched.cost;
    let expected = cost * 0.5; // %-complete progress, laid out from the start: the old formula.
    assert!((ev.acwp - expected).abs() < 1e-6, "acwp {} vs {}", ev.acwp, expected);
}

/// Review: a cost resource's accrual round-trips through Project XML (the schema allows
/// AccrueAt on every resource), and the element sits in the schema's order (between
/// EmailAddress and the rate block, as RESOURCE_ORDER in save_back.rs records it).
#[test]
fn a_cost_resources_accrual_round_trips() {
    let mut p = project();
    let r = p.add_resource("Contingency");
    {
        let res = p.resource_mut(r).unwrap();
        res.kind = ResourceType::Cost;
        res.category = ResourceCategory::Other;
        res.accrual = Accrual::End;
    }
    let (xml, _) = plancraft_core::mspdi::to_xml(&p);
    assert!(xml.contains("<AccrueAt>3</AccrueAt>"), "{xml}");
    let email_at = xml.find("<EmailAddress>").unwrap_or(0);
    let accrue_at = xml.find("<AccrueAt>").unwrap_or(0);
    let rates_at = xml.find("<MaxUnits>").unwrap_or(xml.len());
    assert!(email_at < accrue_at && accrue_at < rates_at, "AccrueAt sits between EmailAddress and the rate block: {xml}");
    let (back, notes) = plancraft_core::mspdi::from_xml(&xml, "x").unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(back.resources[0].accrual, Accrual::End, "a cost resource's accrual survives the round trip");
}
