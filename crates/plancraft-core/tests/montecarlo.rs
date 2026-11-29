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
    let runs = |id: TaskId| (shares.get(&id).copied().unwrap_or(0.0) * f64::from(s.runs)).round() as u32;
    assert!(runs(b) > runs(c) && runs(b) + runs(c) == s.runs, "{shares:?}");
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

#[test]
fn three_point_runs_follow_the_pert_distribution() {
    // Regression: a sign slip in the gamma sampler made every PERT draw short and narrow (P90
    // about 33 days here instead of 37).
    let mut p = project();
    let a = task(&mut p, "A", 25);
    p.task_mut(a).unwrap().estimate = Some(Estimate::ThreePoint { optimistic: 10 * DAY, most_likely: 20 * DAY, pessimistic: 60 * DAY });
    recalculate(&mut p);
    let s = run(&p, 40_000);
    let start = p.task(a).unwrap().sched.start.unwrap();
    let cal = plancraft_core::calendar::WorkCal::single(p.base_calendar());
    let at = |days: i64| cal.add(start, days * DAY).date();
    // Beta(1.8, 4.2) over 10 to 60 days: median 23.8, P90 37.3 (mean 25, the expected value).
    assert!(s.chance_by(at(23)) < 0.5 && s.chance_by(at(25)) > 0.5, "{} {}", s.chance_by(at(23)), s.chance_by(at(25)));
    assert!(s.chance_by(at(36)) < 0.9 && s.chance_by(at(39)) > 0.9, "{} {}", s.chance_by(at(36)), s.chance_by(at(39)));
}

#[test]
fn a_loop_of_links_from_a_damaged_file_keeps_its_dates() {
    // Regression: tasks in a loop read the run before's dates, so finishes crept later run after
    // run and a task was counted on the path twice in one run.
    let mut p = project();
    let a = task(&mut p, "A", 5);
    p.set_chain_estimates(a, Some(5 * DAY), Some(10 * DAY)).unwrap();
    let b = task(&mut p, "B", 5);
    p.set_chain_estimates(b, Some(5 * DAY), Some(10 * DAY)).unwrap();
    fs(&mut p, a, b);
    p.task_mut(a).unwrap().predecessors.push(Dependency::fs(b));
    recalculate(&mut p);
    let s = run(&p, 5_000);
    let planned = s.planned_finish.unwrap().date();
    assert_eq!(s.days, vec![(planned, 5_000)], "the loop keeps its dates");
    assert!(s.critical.iter().all(|(_, share)| *share <= 1.0), "{:?}", s.critical);
}

#[test]
fn a_start_link_from_a_summary_follows_its_first_task() {
    // Phase: X (5 days) then Y (5 days). B starts with the phase, so with X's start: X running
    // long never moves B (it used to follow Y's start).
    let mut p = project();
    let phase = p.add_task("Phase", None);
    let x = task(&mut p, "X", 5);
    let y = task(&mut p, "Y", 5);
    p.indent(x).unwrap();
    p.indent(y).unwrap();
    fs(&mut p, x, y);
    p.set_chain_estimates(x, Some(5 * DAY), Some(10 * DAY)).unwrap();
    let b = task(&mut p, "B", 80);
    p.outdent(b).unwrap();
    p.link(phase.into(), b, LinkType::SS, Lag::None).unwrap();
    recalculate(&mut p);
    assert_eq!(p.task(b).unwrap().sched.start, p.task(x).unwrap().sched.start);
    let s = run(&p, 2_000);
    assert_eq!(s.days, vec![(finish_day(&p, b), 2_000)]);
    assert!(s.critical.iter().all(|(id, _)| *id != y), "{:?}", s.critical);
}

#[test]
fn a_link_between_two_large_phases_costs_one_link_per_task() {
    // Regression: a link from a summary became a link from each task under it to each task
    // under the other: 4 million here, and the step cap left a handful of runs.
    let mut p = project();
    let mut phases = Vec::new();
    for ph in 0..2 {
        let phase = p.add_task(format!("Phase {ph}"), None);
        p.task_mut(phase).unwrap().outline_level = 1;
        phases.push(phase);
        for i in 0..2_000 {
            let id = task(&mut p, &format!("T{ph}.{i}"), 1 + i % 3);
            p.task_mut(id).unwrap().outline_level = 2;
            p.set_chain_estimates(id, Some((1 + i % 3) * DAY), Some((2 + i % 3) * DAY)).unwrap();
        }
    }
    p.link(phases[0].into(), phases[1], LinkType::FS, Lag::None).unwrap();
    recalculate(&mut p);
    let s = run(&p, montecarlo::DEFAULT_RUNS);
    assert_eq!(s.runs, montecarlo::DEFAULT_RUNS);
    assert!(s.days.first().unwrap().0 > p.task(phases[0]).unwrap().sched.start.unwrap().date());
}

#[test]
fn inactive_tasks_take_no_part() {
    let mut p = project();
    let a = task(&mut p, "A", 5);
    p.set_chain_estimates(a, Some(5 * DAY), Some(10 * DAY)).unwrap();
    let later = task(&mut p, "Option", 5);
    fs(&mut p, a, later);
    p.task_mut(later).unwrap().active = false;
    p.task_mut(later).unwrap().constraint = Constraint { kind: ConstraintKind::Snet, date: d(2027, 6, 1).and_hms_opt(8, 0, 0) };
    recalculate(&mut p);
    let s = run(&p, 2_000);
    assert_eq!(s.planned_finish, p.task(a).unwrap().sched.finish);
    assert!(s.days.len() > 1 && s.days.last().unwrap().0 < d(2027, 1, 1), "{:?}", s.days.last());
}

#[test]
fn the_step_cap_takes_runs_away_from_a_big_plan() {
    let mut p = project();
    let ids: Vec<TaskId> = (0..1_000).map(|i| task(&mut p, &format!("T{i}"), 1)).collect();
    for w in ids.windows(2) {
        fs(&mut p, w[0], w[1]);
    }
    recalculate(&mut p);
    let s = run(&p, montecarlo::MAX_RUNS);
    assert!(s.runs < montecarlo::MAX_RUNS, "{}", s.runs);
    assert_eq!(s.days.iter().map(|(_, n)| *n).sum::<u32>(), s.runs);
    assert!(s.critical.iter().all(|(_, share)| *share == 1.0));
}

#[test]
fn percentiles_and_chances_at_the_edges() {
    let mut p = project();
    let a = task(&mut p, "A", 10);
    p.set_chain_estimates(a, Some(10 * DAY), Some(20 * DAY)).unwrap();
    recalculate(&mut p);
    let s = run(&p, 1_000);
    let (first, last) = (s.days.first().unwrap().0, s.days.last().unwrap().0);
    assert_eq!(s.percentile(0.0), Some(first));
    assert_eq!(s.percentile(-5.0), Some(first));
    assert_eq!(s.percentile(100.0), Some(last));
    assert_eq!(s.percentile(250.0), Some(last));
    assert!(s.percentile(f64::NAN).is_some());
    assert_eq!(s.chance_by(first.yesterday().unwrap()), 0.0);
    assert_eq!(s.chance_by(last), 1.0);
    // 7% of 100 runs is the 7th, not the 8th (a rounding slip).
    let hundred = run(&p, 100);
    let mut seen = 0;
    let seventh = hundred.days.iter().find(|(_, n)| {
        seen += n;
        seen >= 7
    });
    assert_eq!(hundred.percentile(7.0), seventh.map(|(d, _)| *d));
    let none = Simulation { runs: 0, uncertain: 0, planned_finish: None, days: Vec::new(), critical: Vec::new() };
    assert_eq!(none.chance_by(first), 0.0);
    assert_eq!(none.percentile(50.0), None);
}
