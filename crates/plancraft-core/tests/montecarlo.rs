#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Monte Carlo finish dates: calibration against the estimates, holds, progress, summaries,
//! Critical Chain buffers and reproducibility.

use plancraft_core::ccpm::{self, CcpmSettings};
use plancraft_core::dates::prelude::*;
use plancraft_core::montecarlo::{self, SimSettings, Simulation, Spread};
use plancraft_core::prelude::*;

const DAY: Minutes = 480;

fn d(y: i32, m: u32, day: u32) -> Date {
    plancraft_core::dates::ymd(y, m, day).unwrap()
}

/// Monday 2026-10-19.
fn project() -> Project {
    Project::new("Odds", d(2026, 10, 19))
}

fn task(p: &mut Project, name: &str, days: i64) -> TaskId {
    let id = p.add_task(name, None);
    p.set_duration(id, days * DAY, false).unwrap();
    id
}

fn fs(p: &mut Project, a: TaskId, b: TaskId) {
    p.link(a.into(), b, LinkType::FS, Lag::None).unwrap();
}

fn run(p: &Project, runs: u32) -> Simulation {
    montecarlo::simulate(p, &SimSettings { runs, seed: 7 }).unwrap()
}

fn finish_day(p: &Project, id: TaskId) -> Date {
    p.task(id).unwrap().sched.finish.unwrap().date()
}

fn near(a: f64, b: f64, by: f64) -> bool {
    (a - b).abs() <= by
}

#[test]
fn without_ranges_every_run_finishes_as_planned() {
    let mut p = project();
    let a = task(&mut p, "A", 3);
    let b = task(&mut p, "B", 2);
    fs(&mut p, a, b);
    recalculate(&mut p);
    let s = run(&p, 200);
    assert_eq!(s.runs, 200);
    assert_eq!(s.uncertain, 0);
    assert_eq!(s.days, vec![(finish_day(&p, b), 200)]);
    assert_eq!(s.chance_by(finish_day(&p, b)), 1.0);
    assert_eq!(s.percentile(50.0), Some(finish_day(&p, b)));
    assert_eq!(s.planned_finish, p.task(b).unwrap().sched.finish);
    // Both tasks set the finish in every run.
    let ids: Vec<TaskId> = s.critical.iter().filter(|(_, share)| *share == 1.0).map(|(id, _)| *id).collect();
    assert!(ids.contains(&a) && ids.contains(&b), "{:?}", s.critical);
}

#[test]
fn focused_is_even_odds_and_safe_nine_in_ten() {
    // Planned on its focused estimate (as in Critical Chain mode): half the runs finish by the
    // focused finish, nine in ten by the safe one.
    let mut p = project();
    let a = task(&mut p, "A", 10);
    p.set_chain_estimates(a, Some(10 * DAY), Some(20 * DAY)).unwrap();
    recalculate(&mut p);
    assert_eq!(montecarlo::spread(p.task(a).unwrap()), Spread::Estimates { focused: 4800.0, safe: 9600.0 });
    let s = run(&p, 20_000);
    assert_eq!(s.uncertain, 1);
    let focused = finish_day(&p, a);
    let safe = plancraft_core::calendar::WorkCal::single(p.base_calendar()).add(p.task(a).unwrap().sched.start.unwrap(), 20 * DAY).date();
    assert!(near(s.chance_by(focused), 0.5, 0.02), "{}", s.chance_by(focused));
    assert!(near(s.chance_by(safe), 0.9, 0.02), "{}", s.chance_by(safe));
    assert!(s.percentile(40.0).unwrap() <= focused && s.percentile(60.0).unwrap() > focused);
}

#[test]
fn planned_on_the_safe_estimate_it_finishes_early_nine_times_in_ten() {
    // Planned on its safe estimate: the runs scale from what it is planned to take, and an early
    // finish is passed on to the task after it.
    let mut p = project();
    let a = task(&mut p, "A", 20);
    p.set_chain_estimates(a, Some(10 * DAY), Some(20 * DAY)).unwrap();
    let b = task(&mut p, "B", 5);
    fs(&mut p, a, b);
    recalculate(&mut p);
    let s = run(&p, 20_000);
    assert!(near(s.chance_by(finish_day(&p, b)), 0.9, 0.02), "{}", s.chance_by(finish_day(&p, b)));
    assert!(s.percentile(50.0).unwrap() < finish_day(&p, b));
}

#[test]
fn three_point_estimates_stay_between_their_ends() {
    let mut p = project();
    let a = task(&mut p, "A", 5);
    // Expected (2 + 4×4 + 12) / 6 = 5 days: what it is planned to take.
    p.task_mut(a).unwrap().estimate = Some(Estimate::ThreePoint { optimistic: 2 * DAY, most_likely: 4 * DAY, pessimistic: 12 * DAY });
    recalculate(&mut p);
    let s = run(&p, 5_000);
    let start = p.task(a).unwrap().sched.start.unwrap();
    let cal = plancraft_core::calendar::WorkCal::single(p.base_calendar());
    let at = |days: i64| cal.add(start, days * DAY).date();
    assert_eq!(s.chance_by(at(1)), 0.0, "never shorter than optimistic");
    assert_eq!(s.chance_by(at(12)), 1.0, "never longer than pessimistic");
    // Skewed right: more than half finish by the expected 5 days.
    assert!(s.chance_by(at(5)) > 0.5 && s.chance_by(at(5)) < 0.75, "{}", s.chance_by(at(5)));
}

#[test]
fn a_held_task_waits_for_its_date_and_a_late_one_still_pushes_it() {
    let mut p = project();
    let a = task(&mut p, "A", 2);
    p.set_chain_estimates(a, Some(2 * DAY), Some(4 * DAY)).unwrap();
    let b = task(&mut p, "B", 2);
    fs(&mut p, a, b);
    // B may not start before 2026-11-02, two weeks after A could let it.
    p.task_mut(b).unwrap().constraint = Constraint { kind: ConstraintKind::Snet, date: d(2026, 11, 2).and_hms_opt(8, 0, 0) };
    recalculate(&mut p);
    let s = run(&p, 2_000);
    // A's range fits in front of B's date (all but the far tail: over five times its focused
    // estimate).
    assert!(s.chance_by(finish_day(&p, b)) > 0.995, "{:?}", s.days);
    assert_eq!(s.days.first().map(|(day, _)| *day), Some(finish_day(&p, b)), "never earlier");
    // Without the room, A's slips reach B.
    p.task_mut(b).unwrap().constraint = Constraint { kind: ConstraintKind::Snet, date: d(2026, 10, 21).and_hms_opt(8, 0, 0) };
    recalculate(&mut p);
    let s = run(&p, 2_000);
    assert!(s.days.len() > 1);
    assert!(s.days.iter().all(|(day, _)| *day >= finish_day(&p, b)), "never earlier than its date allows");
}

#[test]
fn done_work_stays_and_only_what_is_left_varies() {
    let mut p = project();
    let a = task(&mut p, "A", 4);
    p.set_chain_estimates(a, Some(4 * DAY), Some(8 * DAY)).unwrap();
    let b = task(&mut p, "B", 10);
    p.set_chain_estimates(b, Some(10 * DAY), Some(20 * DAY)).unwrap();
    fs(&mut p, a, b);
    p.set_percent_complete(a, 100).unwrap();
    p.set_percent_complete(b, 50).unwrap();
    recalculate(&mut p);
    assert_eq!(montecarlo::spread(p.task(a).unwrap()), Spread::Fixed, "a done task has no range");
    let s = run(&p, 5_000);
    let start = p.task(b).unwrap().sched.start.unwrap();
    let cal = plancraft_core::calendar::WorkCal::single(p.base_calendar());
    let half = cal.add(start, 5 * DAY).date();
    assert_eq!(s.chance_by(half.yesterday().unwrap()), 0.0, "the five days done stay done");
    assert!(near(s.chance_by(finish_day(&p, b)), 0.5, 0.03), "{}", s.chance_by(finish_day(&p, b)));
}

#[test]
fn a_link_from_a_summary_waits_for_every_task_under_it() {
    let mut p = project();
    let phase = p.add_task("Phase", None);
    let x = task(&mut p, "X", 1);
    let y = task(&mut p, "Y", 4);
    p.indent(x).unwrap();
    p.indent(y).unwrap();
    p.set_chain_estimates(y, Some(4 * DAY), Some(8 * DAY)).unwrap();
    let after = task(&mut p, "After", 1);
    p.outdent(after).unwrap();
    fs(&mut p, phase, after);
    recalculate(&mut p);
    assert!(p.task(phase).unwrap().sched.is_summary);
    let s = run(&p, 2_000);
    assert!(s.days.len() > 1, "Y's range reaches the task after the phase");
    assert!(s.critical.iter().any(|(id, share)| *id == after && *share == 1.0));
    assert!(s.critical.iter().any(|(id, share)| *id == y && *share > 0.98), "{:?}", s.critical);
    assert!(s.critical.iter().all(|(id, share)| *id != x || *share < 0.02), "X a quarter of Y hardly ever sets the finish");
}

#[test]
fn critical_chain_buffers_are_the_room_the_runs_use() {
    // A → B → D → Finish on the chain; C feeds D.
    let mut p = project();
    let est = |p: &mut Project, name: &str, focused: i64, safe: i64| {
        let id = task(p, name, safe);
        p.set_chain_estimates(id, Some(focused * DAY), Some(safe * DAY)).unwrap();
        id
    };
    let a = est(&mut p, "A", 4, 8);
    let b = est(&mut p, "B", 6, 10);
    let c = est(&mut p, "C", 2, 4);
    let dd = est(&mut p, "D", 3, 6);
    let m = p.add_task("Finish", None);
    p.set_duration(m, 0, false).unwrap();
    fs(&mut p, a, b);
    fs(&mut p, b, dd);
    fs(&mut p, c, dd);
    fs(&mut p, dd, m);
    recalculate(&mut p);
    let before = run(&p, 4_000);
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let r = ccpm::report(&p).unwrap();
    let s = run(&p, 4_000);
    assert_eq!(s.uncertain, 4);
    let committed = s.chance_by(r.committed_finish.unwrap().date());
    let focused = s.chance_by(r.focused_finish.unwrap().date());
    // A sum of right-skewed durations: the focused finish alone is less than even odds; the
    // project buffer makes it likely.
    assert!(focused < 0.5, "{focused}");
    assert!(committed > 0.75, "{committed}");
    // The same plan on safe estimates finished by its own date almost always, much later.
    // (A sum of nine-in-ten estimates.)
    assert!(before.chance_by(before.planned_finish.unwrap().date()) > 0.93, "{:?} {:?}", before.planned_finish, before.days);
    assert!(r.committed_finish.unwrap() < before.planned_finish.unwrap());
    // The buffer rows never show as setting the finish; the chain does.
    let shares: std::collections::HashMap<TaskId, f64> = s.critical.iter().copied().collect();
    assert!(p.tasks.iter().filter(|t| t.buffer.is_some()).all(|t| !shares.contains_key(&t.id)));
    assert_eq!((shares[&dd], shares[&m]), (1.0, 1.0), "{shares:?}");
    // C starts as late as its feeding buffer lets it: when A and B run early, or C runs past
    // its buffer, it sets the finish; mostly the chain does.
    assert!(shares[&b] > shares[&c] && shares[&b] + shares[&c] == 1.0, "{shares:?}");
}

#[test]
fn the_same_seed_gives_the_same_odds() {
    let mut p = project();
    let a = task(&mut p, "A", 5);
    p.set_chain_estimates(a, Some(5 * DAY), Some(9 * DAY)).unwrap();
    recalculate(&mut p);
    let one = montecarlo::simulate(&p, &SimSettings { runs: 500, seed: 1 }).unwrap();
    assert_eq!(one, montecarlo::simulate(&p, &SimSettings { runs: 500, seed: 1 }).unwrap());
    assert_ne!(one.days, montecarlo::simulate(&p, &SimSettings { runs: 500, seed: 2 }).unwrap().days);
}

#[test]
fn runs_are_kept_in_range_and_an_empty_plan_is_refused() {
    let mut p = project();
    task(&mut p, "A", 1);
    recalculate(&mut p);
    assert_eq!(run(&p, 0).runs, 1);
    assert_eq!(run(&p, u32::MAX).runs, montecarlo::MAX_RUNS);
    assert!(montecarlo::simulate(&project(), &SimSettings::default()).is_err());
}

#[test]
fn the_demo_plan_simulates() {
    let mut p = plancraft_core::sample::demo_project(d(2026, 10, 19));
    recalculate(&mut p);
    let s = run(&p, 300);
    assert!(s.uncertain >= 1, "the demo has a three-point estimate");
    assert_eq!(s.days.iter().map(|(_, n)| *n).sum::<u32>(), 300);
    assert!(s.percentile(10.0) <= s.percentile(90.0));
}

#[test]
fn without_ranges_the_demo_plan_finishes_as_scheduled_in_every_run() {
    // The working-time axis follows the schedule: summaries, every kind of link, progress,
    // constraints and calendars give back the planned dates when nothing varies.
    for leveled in [false, true] {
        let mut p = plancraft_core::sample::demo_project(d(2026, 10, 19));
        for t in &mut p.tasks {
            t.estimate = None;
        }
        recalculate(&mut p);
        if leveled {
            plancraft_core::leveling::level_resources(&mut p, &Default::default());
            recalculate(&mut p);
        }
        let s = run(&p, 20);
        assert_eq!(s.uncertain, 0);
        assert_eq!(s.days, vec![(s.planned_finish.unwrap().date(), 20)], "leveled: {leveled}");
    }
}

#[test]
fn links_of_every_kind_and_lag_follow_the_runs() {
    let mut p = project();
    let a = task(&mut p, "A", 4);
    p.set_chain_estimates(a, Some(4 * DAY), Some(8 * DAY)).unwrap();
    let b = task(&mut p, "B", 2);
    let c = task(&mut p, "C", 3);
    let e = task(&mut p, "E", 1);
    p.link(a.into(), b, LinkType::SS, Lag::Percent(50)).unwrap();
    p.link(a.into(), c, LinkType::FF, Lag::Working(DAY)).unwrap();
    p.link(c.into(), e, LinkType::FS, Lag::Elapsed(48 * 60)).unwrap();
    recalculate(&mut p);
    let s = run(&p, 3_000);
    // E always comes last: C finishes a day after A, and E two calendar days after C.
    assert!(s.critical.iter().any(|(id, share)| *id == e && *share == 1.0), "{:?}", s.critical);
    assert!(s.critical.iter().any(|(id, share)| *id == a && *share == 1.0), "{:?}", s.critical);
    assert!(near(s.chance_by(finish_day(&p, e)), 0.5, 0.05), "{}", s.chance_by(finish_day(&p, e)));
}
