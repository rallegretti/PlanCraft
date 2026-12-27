#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Critical Chain mode: worked examples, contention, dangling chains, turning it off, undo and
//! files.

use plancraft_core::ccpm::{self, BufferKind, BufferMethod, CcpmSettings, Zone, buffer_size};
use plancraft_core::dates::prelude::*;
use plancraft_core::leveling::{LevelingOptions, level_resources};
use plancraft_core::prelude::*;
use plancraft_core::workspace::{ChangeSource, Document};

const DAY: Minutes = 480;

fn d(y: i32, m: u32, day: u32) -> Date {
    plancraft_core::dates::ymd(y, m, day).unwrap()
}
fn dt(y: i32, m: u32, day: u32, h: u32) -> DateTime {
    d(y, m, day).and_hms_opt(h, 0, 0).unwrap()
}

/// Monday 2026-10-19.
fn project() -> Project {
    Project::new("Chain", d(2026, 10, 19))
}

/// A task planned on its safe estimate, with a focused one.
fn task(p: &mut Project, name: &str, focused: i64, safe: i64) -> TaskId {
    let id = p.add_task(name, None);
    p.set_duration(id, safe * DAY, false).unwrap();
    p.set_chain_estimates(id, Some(focused * DAY), Some(safe * DAY)).unwrap();
    id
}

fn milestone(p: &mut Project, name: &str) -> TaskId {
    let id = p.add_task(name, None);
    p.set_duration(id, 0, false).unwrap();
    id
}

fn fs(p: &mut Project, a: TaskId, b: TaskId) {
    p.link(a.into(), b, LinkType::FS, Lag::None).unwrap();
}

fn start(p: &Project, id: TaskId) -> DateTime {
    p.task(id).unwrap().sched.start.unwrap()
}
fn finish(p: &Project, id: TaskId) -> DateTime {
    p.task(id).unwrap().sched.finish.unwrap()
}

/// A → B → D → Finish on the critical chain; C feeds D.
struct Worked {
    p: Project,
    a: TaskId,
    b: TaskId,
    c: TaskId,
    dd: TaskId,
    m: TaskId,
}

fn worked() -> Worked {
    let mut p = project();
    let a = task(&mut p, "A", 4, 8);
    let b = task(&mut p, "B", 6, 10);
    let c = task(&mut p, "C", 2, 4);
    let dd = task(&mut p, "D", 3, 6);
    let m = milestone(&mut p, "Finish");
    fs(&mut p, a, b);
    fs(&mut p, b, dd);
    fs(&mut p, c, dd);
    fs(&mut p, dd, m);
    recalculate(&mut p);
    Worked { p, a, b, c, dd, m }
}

/// Everything the plan holds per task and assignment (the schedule aside, but for the dates).
fn shape(p: &Project) -> Vec<String> {
    p.tasks
        .iter()
        .map(|t| {
            let mut c = t.clone();
            c.sched = Default::default();
            format!("{c:?} {:?} {:?}", t.sched.start, t.sched.finish)
        })
        .chain(p.assignments.iter().map(|a| format!("{a:?}")))
        .collect()
}

#[test]
fn buffer_sizes_follow_the_method() {
    let s = CcpmSettings { whole_days: false, ..CcpmSettings::default() };
    // Cut and paste: half the safety.
    assert_eq!(buffer_size(&[960, 480], &[480, 480], &s, DAY), 480);
    // Root square error: sqrt(300² + 400²) = 500.
    let rse = CcpmSettings { method: BufferMethod::RootSquareError, ..s.clone() };
    assert_eq!(buffer_size(&[0, 0], &[300, 400], &rse, DAY), 500);
    // Percentage of the focused chain.
    let pc = CcpmSettings { method: BufferMethod::Percent, percent: 25, ..s.clone() };
    assert_eq!(buffer_size(&[960, 960], &[0, 0], &pc, DAY), 480);
    // Whole days round up; the minimum applies only to a buffer there is.
    let days = CcpmSettings { whole_days: true, min_buffer: 3 * DAY, ..CcpmSettings::default() };
    assert_eq!(buffer_size(&[960], &[10], &days, DAY), 3 * DAY);
    assert_eq!(buffer_size(&[960], &[0], &days, DAY), 0);
    let rounded = CcpmSettings { whole_days: true, ..CcpmSettings::default() };
    assert_eq!(buffer_size(&[960], &[490], &rounded, DAY), DAY);
    // Out-of-range inputs stay in bounds.
    let huge = CcpmSettings { method: BufferMethod::Percent, percent: u16::MAX, ..CcpmSettings::default() };
    assert!(buffer_size(&[Minutes::MAX, Minutes::MAX], &[Minutes::MAX], &huge, 0) <= plancraft_core::limits::MAX_MINUTES);
}

#[test]
fn worked_example_places_project_and_feeding_buffers() {
    let Worked { mut p, a, b, c, dd, m } = worked();
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_eq!(r.critical_chain, vec![a, b, dd, m]);

    // Focused durations, back to back: A Mon 19 – Thu 22, B Fri 23 – Fri 30, D Mon 2 – Wed 4.
    assert_eq!(p.task(a).unwrap().duration, 4 * DAY);
    assert_eq!((start(&p, a), finish(&p, a)), (dt(2026, 10, 19, 8), dt(2026, 10, 22, 17)));
    assert_eq!((start(&p, b), finish(&p, b)), (dt(2026, 10, 23, 8), dt(2026, 10, 30, 17)));
    assert_eq!((start(&p, dd), finish(&p, dd)), (dt(2026, 11, 2, 8), dt(2026, 11, 4, 17)));

    // Project buffer: half of 4 + 4 + 3 days of safety = 5.5, rounded up to 6 days, between D
    // and the finish milestone.
    let project = r.buffers.iter().find(|x| x.kind == BufferKind::Project).unwrap();
    assert_eq!(project.size, 6 * DAY);
    assert_eq!(project.chain, vec![a, b, dd]);
    assert_eq!(project.protects, Some(m));
    let pb = p.task_index(project.id).unwrap();
    assert_eq!(p.task_index(m).unwrap(), pb + 1, "the project buffer sits just above the finish milestone");
    assert_eq!((start(&p, project.id), finish(&p, project.id)), (dt(2026, 11, 5, 8), dt(2026, 11, 12, 17)));
    assert_eq!(finish(&p, m), dt(2026, 11, 12, 17));
    assert_eq!(r.focused_finish, Some(dt(2026, 11, 4, 17)));
    assert_eq!(r.committed_finish, Some(dt(2026, 11, 12, 17)));

    // Feeding buffer: half of C's 2 days of safety = 1 day, C as late as possible in front of it.
    let feeding = r.buffers.iter().find(|x| x.kind == BufferKind::Feeding).unwrap();
    assert_eq!((feeding.size, feeding.chain.clone(), feeding.protects), (DAY, vec![c], Some(dd)));
    assert_eq!(p.task_index(feeding.id).unwrap(), p.task_index(c).unwrap() + 1);
    assert_eq!(finish(&p, feeding.id), dt(2026, 10, 30, 17));
    assert_eq!((start(&p, c), finish(&p, c)), (dt(2026, 10, 28, 8), dt(2026, 10, 29, 17)));
    assert_eq!(p.task(c).unwrap().constraint.kind, ConstraintKind::Alap);
    assert_eq!(r.buffers.len(), 2);
    assert!(r.dangling.is_empty() && r.pushed.is_empty());
    // Buffers carry no work.
    assert!(p.assignments.iter().all(|x| x.task != project.id && x.task != feeding.id));
}

#[test]
fn root_square_error_and_percent_buffers() {
    let Worked { mut p, .. } = worked();
    let r = p.enable_critical_chain(CcpmSettings { method: BufferMethod::RootSquareError, ..CcpmSettings::default() }).unwrap();
    // sqrt(4² + 4² + 3²) = 6.4 days, rounded up to 7.
    assert_eq!(r.buffers.iter().find(|x| x.kind == BufferKind::Project).unwrap().size, 7 * DAY);
    let r = p.enable_critical_chain(CcpmSettings { method: BufferMethod::Percent, percent: 100, ..CcpmSettings::default() }).unwrap();
    // All of 4 + 6 + 3 focused days.
    let project = r.buffers.iter().find(|x| x.kind == BufferKind::Project).unwrap();
    assert_eq!((project.size, project.method), (13 * DAY, BufferMethod::Percent));
    assert_eq!(r.buffers.len(), 2, "working it out again replaces the buffers");
}

#[test]
fn turning_it_off_puts_the_plan_back() {
    let Worked { mut p, .. } = worked();
    let before = shape(&p);
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_ne!(shape(&p), before);
    p.disable_critical_chain().unwrap();
    assert!(p.ccpm.is_none());
    assert_eq!(shape(&p), before);
    // Turning it off when it is off changes nothing.
    p.disable_critical_chain().unwrap();
    assert_eq!(shape(&p), before);
}

#[test]
fn turning_it_off_keeps_changes_made_meanwhile() {
    let Worked { mut p, a, c, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    p.set_duration(a, 5 * DAY, false).unwrap();
    p.task_mut(c).unwrap().constraint = Constraint { kind: ConstraintKind::Asap, date: None };
    p.disable_critical_chain().unwrap();
    assert_eq!(p.task(a).unwrap().duration, 5 * DAY);
    assert_eq!(p.task(c).unwrap().constraint.kind, ConstraintKind::Asap);
    assert!(p.tasks.iter().all(|t| t.buffer.is_none()));
}

#[test]
fn undo_takes_it_back() {
    let Worked { p, .. } = worked();
    let before = shape(&p);
    let mut doc = Document::new(1, p, None);
    doc.try_edit("Critical Chain", ChangeSource::User, |p| p.enable_critical_chain(CcpmSettings::default())).unwrap();
    assert!(doc.project.ccpm.is_some());
    assert!(doc.undo());
    assert!(doc.project.ccpm.is_none());
    assert_eq!(shape(&doc.project), before);
    assert!(doc.redo());
    assert!(doc.project.ccpm.is_some());
    doc.try_edit("Critical Chain off", ChangeSource::User, |p| p.disable_critical_chain()).unwrap();
    assert_eq!(shape(&doc.project), before);
}

#[test]
fn off_by_default_estimates_do_not_change_the_schedule() {
    let Worked { p, a, dd, .. } = worked();
    assert!(p.ccpm.is_none());
    assert!(ccpm::report(&p).is_none());
    // Planned on the safe estimates: A 8 days from Mon 19.
    assert_eq!(finish(&p, a), dt(2026, 10, 28, 17));
    assert_eq!(p.task(dd).unwrap().duration, 6 * DAY);
    assert!(p.tasks.iter().all(|t| t.buffer.is_none()));
}

#[test]
fn a_shared_resource_makes_the_chain() {
    // A and B have no link but share Ana; X runs alone. Leveled, B waits for A, so the
    // critical chain is A, B (through the resource), and X feeds the finish.
    let mut p = project();
    let a = task(&mut p, "A", 3, 6);
    let b = task(&mut p, "B", 3, 6);
    let x = task(&mut p, "X", 4, 6);
    let m = milestone(&mut p, "Finish");
    for t in [a, b, x] {
        fs(&mut p, t, m);
    }
    let ana = p.add_resource("Ana");
    p.assign(a, ana, None, None).unwrap();
    p.assign(b, ana, None, None).unwrap();
    recalculate(&mut p);
    let before = shape(&p);

    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let chain: Vec<TaskId> = r.critical_chain.clone();
    assert_eq!(chain.len(), 3);
    assert_eq!(chain[2], m);
    assert!(chain[..2].contains(&a) && chain[..2].contains(&b), "{chain:?}");
    let (first, second) = (chain[0], chain[1]);
    assert!(start(&p, second) > finish(&p, first));
    // The resource step is held by a link while the mode is on.
    assert!(p.task(second).unwrap().predecessors.iter().any(|dep| dep.predecessor == TaskRef::Local(first)));
    let project = r.buffers.iter().find(|x| x.kind == BufferKind::Project).unwrap();
    assert_eq!(project.size, 3 * DAY);
    // X feeds the finish milestone through a feeding buffer of 1 day, and ends before it.
    let feeding = r.buffers.iter().find(|f| f.kind == BufferKind::Feeding).unwrap();
    assert_eq!((feeding.chain.clone(), feeding.size), (vec![x], DAY));
    assert!(finish(&p, feeding.id) <= start(&p, m));
    // Moving X late did not move the chain.
    assert_eq!(start(&p, first), dt(2026, 10, 19, 8));

    p.disable_critical_chain().unwrap();
    assert_eq!(shape(&p), before, "the added link goes with the mode");
}

#[test]
fn dangling_chains_are_reported() {
    let Worked { mut p, .. } = worked();
    let z = task(&mut p, "Loose end", 1, 2);
    let y = task(&mut p, "Before the loose end", 1, 1);
    fs(&mut p, y, z);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_eq!(r.dangling, vec![z]);
    assert!(p.task(z).unwrap().sched.warnings.iter().any(|w| w.starts_with("Critical Chain")));
    assert!(p.task(y).unwrap().sched.warnings.is_empty());
    assert!(p.sched.warnings.iter().any(|w| w.contains("Loose end")));
    p.disable_critical_chain().unwrap();
    assert!(p.task(z).unwrap().sched.warnings.is_empty());
}

#[test]
fn a_task_under_a_linked_summary_is_not_dangling() {
    let mut p = project();
    let s = p.add_task("Phase", None);
    let inner = p.add_task("Inside", None);
    p.indent(inner).unwrap();
    p.set_duration(inner, 2 * DAY, false).unwrap();
    let last = p.add_task("Last", None);
    p.outdent(last).unwrap();
    p.set_duration(last, 5 * DAY, false).unwrap();
    fs(&mut p, s, last);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert!(r.dangling.is_empty(), "{:?}", r.dangling);
    assert_eq!(r.critical_chain, vec![inner, last]);
    // No safety anywhere: no buffers.
    assert!(r.buffers.is_empty());
    assert_eq!(r.focused_finish, r.committed_finish);
}

#[test]
fn milestone_buffers_protect_milestones_on_the_chain() {
    let mut p = project();
    let a = task(&mut p, "A", 2, 4);
    let gate = milestone(&mut p, "Gate");
    let b = task(&mut p, "B", 2, 6);
    fs(&mut p, a, gate);
    fs(&mut p, gate, b);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings { milestone_buffers: true, ..CcpmSettings::default() }).unwrap();
    let mb = r.buffers.iter().find(|x| x.kind == BufferKind::Milestone).unwrap();
    assert_eq!((mb.chain.clone(), mb.protects, mb.size), (vec![a], Some(gate), DAY));
    assert_eq!(start(&p, gate), finish(&p, mb.id));
    let pb = r.buffers.iter().find(|x| x.kind == BufferKind::Project).unwrap();
    // Only the work after the gate goes into the project buffer: half of B's 4 days.
    assert_eq!((pb.chain.clone(), pb.size, pb.protects), (vec![b], 2 * DAY, None));
    assert_eq!(r.committed_finish, Some(finish(&p, pb.id)));
}

#[test]
fn estimates_are_checked() {
    let mut p = project();
    let a = p.add_task("A", None);
    assert!(p.set_chain_estimates(a, Some(2 * DAY), Some(DAY)).is_err());
    assert!(p.set_chain_estimates(a, Some(-1), None).is_err());
    assert!(p.set_chain_estimates(a, None, Some(plancraft_core::limits::MAX_MINUTES + 1)).is_err());
    p.set_chain_estimates(a, Some(DAY), None).unwrap();
    assert_eq!(p.task(a).unwrap().focused_duration, Some(DAY));
    assert!(p.set_chain_estimates(TaskId(999), None, None).is_err());
    // A buffer has none of its own.
    let Worked { p: mut w, .. } = worked();
    let r = w.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert!(w.set_chain_estimates(r.buffers[0].id, Some(DAY), None).is_err());
}

/// Regression: a zero estimate was taken (the mode then left the task's duration alone, while its
/// whole safe estimate went into the buffer), and summary tasks and milestones took estimates
/// that no view showed or could clear.
#[test]
fn zero_estimates_and_estimates_on_summaries_and_milestones_are_refused() {
    let mut p = project();
    let a = task(&mut p, "A", 2, 4);
    let e = p.set_chain_estimates(a, Some(0), Some(DAY)).unwrap_err().to_string();
    assert!(e.contains("longer than zero"), "{e}");
    let e = p.set_chain_estimates(a, Some(-DAY), None).unwrap_err().to_string();
    assert!(e.contains("negative"), "{e}");
    assert_eq!(p.task(a).unwrap().focused_duration, Some(2 * DAY), "left as it was");

    let m = milestone(&mut p, "M");
    assert!(p.set_chain_estimates(m, Some(DAY), None).unwrap_err().to_string().contains("milestones"));
    let summary = p.add_task("Phase", Some(0));
    p.indent(a).unwrap();
    assert!(p.has_children(p.task_index(summary).unwrap()));
    assert!(p.set_chain_estimates(summary, None, Some(DAY)).is_err());
    // Clearing is allowed anywhere: a task that became a summary may have kept some.
    p.task_mut(summary).unwrap().focused_duration = Some(DAY);
    p.set_chain_estimates(summary, None, None).unwrap();
    assert_eq!(p.task(summary).unwrap().focused_duration, None);

    // A task that becomes a milestone gives its estimates up, whichever way it does.
    let b = task(&mut p, "B", 1, 2);
    p.set_milestone(b, true).unwrap();
    assert_eq!((p.task(b).unwrap().focused_duration, p.task(b).unwrap().safe_duration), (None, None));
    let c = task(&mut p, "C", 1, 2);
    p.set_duration(c, 0, false).unwrap();
    assert!(p.task(c).unwrap().is_milestone());
    assert_eq!((p.task(c).unwrap().focused_duration, p.task(c).unwrap().safe_duration), (None, None));
}

#[test]
fn an_empty_plan_is_refused_and_left_alone() {
    let mut p = project();
    let before = shape(&p);
    let mut doc = Document::new(1, p.clone(), None);
    assert!(doc.try_edit("Critical Chain", ChangeSource::User, |p| p.enable_critical_chain(CcpmSettings::default())).is_err());
    assert!(doc.project.ccpm.is_none());
    assert!(p.enable_critical_chain(CcpmSettings::default()).is_err());
    assert_eq!(shape(&doc.project), before);
}

#[test]
fn the_mode_survives_saving_and_opening() {
    let Worked { mut p, .. } = worked();
    let r = p.enable_critical_chain(CcpmSettings { method: BufferMethod::RootSquareError, ..CcpmSettings::default() }).unwrap();
    let json = plancraft_core::io::to_json(&p).unwrap();
    let (mut back, notes) = plancraft_core::io::from_json_with_notes(&json, std::path::Path::new("chain.plancraft")).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    recalculate(&mut back);
    assert_eq!(ccpm::report(&back), Some(r));
    back.disable_critical_chain().unwrap();
    let Worked { p: fresh, .. } = worked();
    assert_eq!(shape(&back), shape(&fresh));
}

#[test]
fn hostile_files_are_brought_into_range() {
    let Worked { mut p, a, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let mut json: serde_json::Value = serde_json::from_str(&plancraft_core::io::to_json(&p).unwrap()).unwrap();
    json["ccpm"]["settings"]["percent"] = 60_000.into();
    json["ccpm"]["settings"]["min_buffer"] = (-5).into();
    json["ccpm"]["critical_chain"].as_array_mut().unwrap().push(424_242.into());
    json["ccpm"]["saved"][0]["duration"] = i64::MAX.into();
    json["tasks"][0]["focused_duration"] = i64::MAX.into();
    json["ccpm"]["saved"][1]["constraint"] = serde_json::json!({ "kind": "snet", "date": "9999-01-01T08:00:00" });
    let text = serde_json::to_string(&json).unwrap();
    let (back, notes) = plancraft_core::io::from_json_with_notes(&text, std::path::Path::new("x.plancraft")).unwrap();
    assert!(!notes.is_empty());
    let c = back.ccpm.as_ref().unwrap();
    assert_eq!(c.settings.percent, ccpm::MAX_PERCENT);
    assert_eq!(c.settings.min_buffer, 0);
    assert!(!c.critical_chain.iter().any(|t| t.0 == 424_242));
    assert_eq!(back.task(a).unwrap().focused_duration, Some(plancraft_core::limits::MAX_MINUTES));
    let date = c.saved[1].constraint.date.unwrap();
    assert!(date.year() <= 2300, "{date}");
    // Turning it off from what was opened works, and leaves the plan in range.
    let mut doc = Document::new(1, back.clone(), None);
    doc.try_edit("off", ChangeSource::User, |p| p.disable_critical_chain()).unwrap();
    assert!(plancraft_core::limits::sanitize(&mut doc.project.clone()).is_empty());

    // Buffer rows without the mode become plain tasks.
    json["ccpm"] = serde_json::Value::Null;
    let text = serde_json::to_string(&json).unwrap();
    let (back, notes) = plancraft_core::io::from_json_with_notes(&text, std::path::Path::new("x.plancraft")).unwrap();
    assert!(back.tasks.iter().all(|t| t.buffer.is_none()));
    assert!(notes.iter().any(|n| n.contains("buffer")), "{notes:?}");
}

/// Regression (hostile sweep): a legal time entry near the edge of the date range (2290) starts
/// its task there, and the schedule computed from it can run past 2300. Turning Critical Chain on
/// stores mirrors of computed dates (a buffer's planned start, a feeding buffer's due deadline,
/// the chain head's hold date), which the limits refuse past 2300 — the whole edit rolled back and
/// the mode would not turn on. Those mirrors are clamped into the storable range now.
#[test]
fn a_schedule_past_2300_still_turns_the_chain_on() {
    let mut p = project();
    let ana = p.add_resource("Ana");
    let a = task(&mut p, "A", 4, 8);
    let feeder = task(&mut p, "F", 2, 4);
    let m = milestone(&mut p, "Finish");
    let join = milestone(&mut p, "Join");
    // A → the join milestone; the feeder joins it too: its buffer's due date mirrors the join's
    // computed start (past 2300), the chain head's Snet mirrors A's computed start.
    fs(&mut p, a, join);
    fs(&mut p, feeder, join);
    fs(&mut p, join, m);
    recalculate(&mut p);
    // Work logged in 2290 starts A there; a long remaining duration runs the schedule to 2311.
    let log_day = d(2290, 5, 13);
    p.log_time(a, ana, log_day, 8 * DAY, "").unwrap();
    p.set_remaining_duration(a, plancraft_core::limits::MAX_MINUTES).unwrap();
    recalculate(&mut p);
    assert!(finish(&p, a).year() > 2300, "the test needs a computed finish past 2300");

    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert!(plancraft_core::limits::sanitize(&mut p.clone()).is_empty(), "the mode on left stored dates out of range");
    // The stored mirrors were clamped, not the computed schedule: it stays past 2300.
    assert!(r.focused_finish.is_some_and(|f| f.year() > 2300));
    // All three mirrors are pinned: a buffer's planned start and a feeding buffer's due
    // deadline are inside the storable range. (The chain head's Snet hold only applies to a
    // head with predecessors; here A starts the chain, so there is none to clamp.)
    let b = p.tasks.iter().find(|t| t.buffer.is_some()).expect("a buffer was planned");
    assert!(b.buffer.as_ref().unwrap().planned_start.is_some_and(|d| d.year() <= 2300));
    let feeding = p.tasks.iter().find(|t| t.buffer.as_ref().is_some_and(|b| b.kind == BufferKind::Feeding));
    assert_eq!(feeding.map(|t| t.deadline.is_some_and(|d| d.year() <= 2300)), Some(true), "the feeding buffer's deadline is clamped");

    // Turning it off puts the plan back as it was (the ORIGINAL constraint, not the clamped one).
    p.disable_critical_chain().unwrap();
    let t = p.task(a).unwrap();
    assert_eq!((t.duration, t.focused_duration), (plancraft_core::limits::MAX_MINUTES, Some(4 * DAY)));
    assert_eq!(t.constraint, Constraint { kind: ConstraintKind::Asap, date: None }, "the original constraint is restored");
}

#[test]
fn work_follows_the_focused_duration_and_comes_back() {
    let Worked { mut p, a, .. } = worked();
    let ana = p.add_resource("Ana");
    p.assign(a, ana, Some(0.5), None).unwrap();
    recalculate(&mut p);
    let before = shape(&p);
    let work = |p: &Project| p.assignments.iter().find(|x| x.task == a).unwrap().work;
    assert_eq!(work(&p), 4 * DAY);
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_eq!(work(&p), 2 * DAY);
    p.disable_critical_chain().unwrap();
    assert_eq!(shape(&p), before);
}

// Regressions from the review of the first version.

/// No summary above a buffer row has links (it would inherit them).
fn row_inherits_nothing(p: &Project, id: TaskId) {
    let mut i = p.task_index(id).unwrap();
    while let Some(up) = p.parent_index(i) {
        let t = &p.tasks[up];
        assert!(
            t.predecessors.is_empty() && p.successors(t.id).is_empty(),
            "{} sits under linked {}",
            p.tasks[p.task_index(id).unwrap()].name,
            t.name
        );
        i = up;
    }
}

#[test]
fn a_buffer_never_sits_under_a_linked_summary() {
    // A → X → D on the chain; C, in Phase, feeds D, and Phase is linked to X.
    let mut p = project();
    let a = task(&mut p, "A", 2, 2);
    let x = task(&mut p, "X", 5, 5);
    let dd = task(&mut p, "D", 5, 5);
    let phase = p.add_task("Phase", None);
    let c = task(&mut p, "C", 1, 9);
    p.indent(c).unwrap();
    fs(&mut p, a, x);
    fs(&mut p, x, dd);
    fs(&mut p, phase, x);
    fs(&mut p, c, dd);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert!(r.pushed.is_empty(), "{:?}", r.pushed);
    assert_eq!(start(&p, x), dt(2026, 10, 21, 8));
    for b in &r.buffers {
        row_inherits_nothing(&p, b.id);
    }
    let feeding = r.buffers.iter().find(|b| b.kind == BufferKind::Feeding).unwrap();
    assert!(finish(&p, feeding.id) <= start(&p, dd));
}

#[test]
fn a_feeding_chain_does_not_run_into_a_shared_resource() {
    // B (Rae) is on the chain; C (Rae too) feeds the finish. Moving C late must not put it on
    // top of B.
    let mut p = project();
    let a = task(&mut p, "A", 3, 3);
    let b = task(&mut p, "B", 5, 5);
    let c = task(&mut p, "C", 2, 4);
    let e = milestone(&mut p, "E");
    fs(&mut p, a, b);
    fs(&mut p, b, e);
    fs(&mut p, c, e);
    let (sam, rae) = (p.add_resource("Sam"), p.add_resource("Rae"));
    p.assign(a, sam, None, None).unwrap();
    p.assign(b, rae, None, None).unwrap();
    p.assign(c, rae, None, None).unwrap();
    recalculate(&mut p);
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let apart = finish(&p, c) <= start(&p, b) || start(&p, c) >= finish(&p, b);
    assert!(apart, "C {:?}-{:?} overlaps B {:?}-{:?}", start(&p, c), finish(&p, c), start(&p, b), finish(&p, b));
}

#[test]
fn a_feeding_chain_into_the_finish_joins_at_the_project_buffer() {
    let mut p = project();
    let a = task(&mut p, "A", 5, 10);
    let c = task(&mut p, "C", 2, 4);
    let fin = milestone(&mut p, "Finish");
    fs(&mut p, a, fin);
    fs(&mut p, c, fin);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let pb = r.buffers.iter().find(|b| b.kind == BufferKind::Project).unwrap();
    let fb = r.buffers.iter().find(|b| b.kind == BufferKind::Feeding).unwrap();
    assert_eq!(fb.protects, Some(fin));
    assert!(finish(&p, fb.id) <= start(&p, pb.id), "the feeding buffer runs into the project buffer");
    assert!(finish(&p, c) <= start(&p, pb.id));
    assert!(p.task(pb.id).unwrap().predecessors.iter().any(|d| d.predecessor == TaskRef::Local(fb.id)));
    assert_eq!(p.task(fb.id).unwrap().deadline, Some(start(&p, pb.id)));
}

#[test]
fn a_feeding_chain_into_a_buffered_milestone_joins_at_its_buffer() {
    let mut p = project();
    let a = task(&mut p, "A", 4, 8);
    let gate = milestone(&mut p, "Gate");
    let b = task(&mut p, "B", 2, 2);
    let c = task(&mut p, "C", 1, 2);
    fs(&mut p, a, gate);
    fs(&mut p, gate, b);
    fs(&mut p, c, gate);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings { milestone_buffers: true, ..CcpmSettings::default() }).unwrap();
    let mb = r.buffers.iter().find(|x| x.kind == BufferKind::Milestone).unwrap();
    let fb = r.buffers.iter().find(|x| x.kind == BufferKind::Feeding).unwrap();
    assert!(finish(&p, fb.id) <= start(&p, mb.id), "the feeding buffer runs into the milestone buffer");
    assert!(finish(&p, c) <= start(&p, mb.id));
}

#[test]
fn a_start_link_from_a_summary_is_driven_by_its_first_task() {
    // Phase {X → Y} starts T (start to start): X drives T, not Y.
    let mut p = project();
    let phase = p.add_task("Phase", None);
    let x = task(&mut p, "X", 1, 2);
    p.indent(x).unwrap();
    let y = task(&mut p, "Y", 3, 5);
    fs(&mut p, x, y);
    let t = task(&mut p, "T", 10, 12);
    p.outdent(t).unwrap();
    let fin = milestone(&mut p, "Fin");
    p.link(phase.into(), t, LinkType::SS, Lag::None).unwrap();
    fs(&mut p, t, fin);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_eq!(r.critical_chain, vec![x, t, fin]);
}

#[test]
fn a_manual_task_keeps_its_dates_and_duration() {
    let Worked { mut p, c, .. } = worked();
    p.set_schedule_mode(&[c], ScheduleMode::Manual).unwrap();
    p.set_manual_date(c, dt(2026, 10, 19, 8), false).unwrap();
    p.set_manual_date(c, dt(2026, 10, 27, 17), true).unwrap();
    recalculate(&mut p);
    let before = shape(&p);
    let duration = p.task(c).unwrap().duration;
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_eq!(p.task(c).unwrap().duration, duration, "a manual task keeps its duration");
    assert_eq!(finish(&p, c), dt(2026, 10, 27, 17));
    // It adds no safety: no feeding buffer for C alone.
    assert!(!r.buffers.iter().any(|b| b.chain == vec![c]));
    p.disable_critical_chain().unwrap();
    assert_eq!(shape(&p), before);
}

#[test]
fn milestone_members_feed_the_chain() {
    let mut p = project();
    let a = task(&mut p, "A", 5, 10);
    let c = task(&mut p, "C", 1, 4);
    let gate = milestone(&mut p, "Gate");
    let b = task(&mut p, "B", 2, 2);
    p.add_milestone_members(gate, &[a.into(), c.into()]).unwrap();
    fs(&mut p, gate, b);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_eq!(r.critical_chain, vec![a, gate, b]);
    let fb = r.buffers.iter().find(|x| x.kind == BufferKind::Feeding).expect("C feeds the gate");
    assert_eq!((fb.chain.clone(), fb.protects), (vec![c], Some(gate)));
    assert!(r.dangling.is_empty());
}

#[test]
fn tasks_can_be_deleted_while_it_is_on() {
    let Worked { p, a, c, dd, .. } = worked();
    let mut doc = Document::new(1, p, None);
    let r = doc.try_edit("on", ChangeSource::User, |p| p.enable_critical_chain(CcpmSettings::default())).unwrap();
    let feeding = r.buffers.iter().find(|b| b.kind == BufferKind::Feeding).unwrap().id;
    for id in [c, feeding, dd, a] {
        doc.try_edit("delete", ChangeSource::User, |p| p.delete_tasks(&[id])).unwrap();
    }
    assert!(plancraft_core::limits::sanitize(&mut doc.project.clone()).is_empty());
    doc.try_edit("off", ChangeSource::User, |p| p.disable_critical_chain()).unwrap();
    assert!(doc.project.tasks.iter().all(|t| t.buffer.is_none()));
}

#[test]
fn rows_indented_under_a_buffer_stay_when_it_goes() {
    let Worked { mut p, .. } = worked();
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let feeding = r.buffers.iter().find(|b| b.kind == BufferKind::Feeding).unwrap().id;
    let y = p.add_task("Y", Some(p.task_index(feeding).unwrap() + 1));
    p.task_mut(y).unwrap().outline_level = p.task(feeding).unwrap().outline_level + 1;
    recalculate(&mut p);
    assert!(p.has_children(p.task_index(feeding).unwrap()));
    p.disable_critical_chain().unwrap();
    assert!(p.task(y).is_some(), "the task under the buffer stays");
    assert!(plancraft_core::limits::sanitize(&mut p.clone()).is_empty());
}

#[test]
fn one_task_never_blocks_turning_it_on() {
    // A finish milestone with as many predecessors as it may have, and a fixed-work task whose
    // focused estimate would need more units than allowed.
    let mut p = project();
    let a = task(&mut p, "A", 2, 4);
    let fixed = task(&mut p, "Fixed work", 1, 2);
    p.task_mut(fixed).unwrap().task_type = TaskType::FixedWork;
    let r = p.add_resource("Ana");
    p.assign(fixed, r, Some(1.0), Some(5000 * DAY / 10)).unwrap();
    p.set_chain_estimates(fixed, Some(10), Some(2 * DAY)).unwrap();
    let fin = milestone(&mut p, "Finish");
    fs(&mut p, a, fin);
    fs(&mut p, fixed, fin);
    let max = plancraft_core::limits::MAX_LINKS_PER_TASK;
    while p.task(fin).unwrap().predecessors.len() < max {
        let t = p.add_task("Filler", None);
        p.set_duration(t, 60, false).unwrap();
        fs(&mut p, t, fin);
    }
    recalculate(&mut p);
    let mut doc = Document::new(1, p, None);
    let r = doc.try_edit("on", ChangeSource::User, |p| p.enable_critical_chain(CcpmSettings::default()));
    assert!(r.is_ok(), "{r:?}");
    assert_ne!(doc.project.task(fixed).unwrap().duration, 10, "the fixed-work task keeps its duration");
}

#[test]
fn a_feeding_buffer_gets_only_the_room_there_is() {
    // A (5 days) → D; C (focused 4, safe 12) → D wants a 4-day buffer but has 1 day of room.
    let mut p = project();
    let a = task(&mut p, "A", 5, 5);
    let dd = task(&mut p, "D", 1, 1);
    let c = task(&mut p, "C", 4, 12);
    fs(&mut p, a, dd);
    fs(&mut p, c, dd);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let fb = r.buffers.iter().find(|b| b.kind == BufferKind::Feeding).unwrap();
    assert_eq!((fb.size, fb.shortened_by), (DAY, 3 * DAY));
    assert_eq!(p.task(fb.id).unwrap().deadline, Some(start(&p, dd)));
    assert!(finish(&p, fb.id) <= start(&p, dd));
    assert_eq!(start(&p, c), dt(2026, 10, 19, 8));
    assert!(r.pushed.is_empty());
}

#[test]
fn the_first_task_of_the_chain_is_held_and_leveling_delays_come_back() {
    // T waits two days after Q (a leveling delay), so nothing drives it closely: it starts
    // the chain, is held at its date while the mode is on, and gets its delay back after.
    let mut p = project();
    let q = task(&mut p, "Q", 1, 1);
    let t = task(&mut p, "T", 3, 6);
    let fin = milestone(&mut p, "Fin");
    fs(&mut p, q, t);
    fs(&mut p, t, fin);
    p.task_mut(t).unwrap().leveling_delay = 2 * DAY;
    recalculate(&mut p);
    let before = shape(&p);
    let begins = start(&p, t);
    let r = p.enable_critical_chain(CcpmSettings { level: false, ..CcpmSettings::default() }).unwrap();
    assert_eq!(r.critical_chain.first(), Some(&t));
    let held = p.task(t).unwrap();
    assert_eq!((held.constraint.kind, held.leveling_delay), (ConstraintKind::Snet, 0));
    assert_eq!(start(&p, t), begins);
    p.disable_critical_chain().unwrap();
    assert_eq!(shape(&p), before);
}

#[test]
fn a_task_under_an_unlinked_summary_can_dangle() {
    let Worked { mut p, .. } = worked();
    p.add_task("Side work", None);
    let z = task(&mut p, "Loose", 1, 2);
    p.indent(z).unwrap();
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_eq!(r.dangling, vec![z]);
}

/// A plan as Microsoft Project would hand it back: written as Project XML and read again.
fn through_xml(p: &Project) -> (Project, Vec<String>) {
    let (xml, _) = plancraft_core::mspdi::to_xml(p);
    let (mut back, notes) = plancraft_core::mspdi::from_xml(&xml, "Chain").unwrap();
    recalculate(&mut back);
    (back, notes)
}

/// Each task's name, dates, duration and Critical Chain data.
fn chain_shape(p: &Project) -> Vec<String> {
    p.tasks
        .iter()
        .map(|t| {
            let b = t.buffer.as_ref().map(|b| (b.kind, b.method, b.chain.clone(), b.protects, b.planned_start, b.planned_size));
            format!(
                "{} {:?}-{:?} {} {:?}/{:?} {:?} {:?}",
                t.name, t.sched.start, t.sched.finish, t.duration, t.focused_duration, t.safe_duration, t.constraint.kind, b
            )
        })
        .collect()
}

#[test]
fn project_xml_carries_estimates_and_buffers_back() {
    let Worked { mut p, a, b, c, dd, m } = worked();
    let (back, notes) = through_xml(&p);
    assert!(back.ccpm.is_none(), "estimates alone leave the mode off");
    assert_eq!(chain_shape(&back), chain_shape(&p));
    assert!(back.custom_fields.is_empty(), "the estimates are no custom fields of the plan");
    assert!(!notes.iter().any(|n| n.contains("Critical Chain")), "{notes:?}");

    let settings = CcpmSettings { min_buffer: 2 * DAY, ..CcpmSettings::default() };
    p.enable_critical_chain(settings.clone()).unwrap();
    let (xml, notes) = plancraft_core::mspdi::to_xml(&p);
    assert!(!notes.iter().any(|n| n.contains("Critical Chain")), "{notes:?}");
    for alias in ["Focused Duration", "Safe Duration", "Buffer Type", "Critical Chain", "Critical Chain Settings"] {
        assert!(xml.contains(&format!("<Alias>{alias}</Alias>")), "{alias}");
    }
    assert!(xml.contains("<Value>Project buffer</Value>") && xml.contains("<Value>Feeding buffer</Value>"));
    let (back, notes) = through_xml(&p);
    assert!(!notes.iter().any(|n| n.contains("at other times")), "it schedules as it did: {notes:?}");
    let mode = back.ccpm.as_ref().expect("the mode is back on");
    assert_eq!(mode.settings, settings);
    assert_eq!(mode.critical_chain, vec![a, b, dd, m]);
    assert!(mode.dangling.is_empty());
    assert_eq!(chain_shape(&back), chain_shape(&p));
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
    assert_eq!(ccpm::buffer_status(&back), ccpm::buffer_status(&p));
    let feeding = back.tasks.iter().find_map(|t| t.buffer.as_ref().filter(|x| x.kind == BufferKind::Feeding)).unwrap();
    assert_eq!((feeding.chain.clone(), feeding.protects), (vec![c], Some(dd)));

    // Turning it off puts each task back on its safe estimate, the durations it had.
    let mut back = back;
    back.disable_critical_chain().unwrap();
    let Worked { p: before, .. } = worked();
    assert_eq!(chain_shape(&back), chain_shape(&before));
}

#[test]
fn project_xml_keeps_what_tracking_measures_from() {
    let Worked { mut p, a, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    p.set_actual_duration(a, 6 * DAY).unwrap();
    p.track_buffers(d(2026, 10, 27)).unwrap();
    p.set_actual_duration(a, 7 * DAY).unwrap();
    recalculate(&mut p);
    let (_, notes) = plancraft_core::mspdi::to_xml(&p);
    assert!(notes.iter().any(|n| n.contains("buffer history")), "{notes:?}");
    let (mut back, _) = through_xml(&p);
    assert_eq!(chain_shape(&back), chain_shape(&p));
    assert_eq!(ccpm::buffer_status(&back), ccpm::buffer_status(&p), "use is measured from where the buffers were planned");
    assert!(back.ccpm.as_ref().unwrap().history.is_empty());
    let day = d(2026, 10, 28);
    assert_eq!(back.track_buffers(day).unwrap(), p.track_buffers(day).unwrap());
    assert_eq!(chain_shape(&back), chain_shape(&p));
}

#[test]
fn project_xml_carries_milestone_buffers_and_their_chains() {
    let mut p = project();
    let a = task(&mut p, "A", 2, 4);
    let gate = milestone(&mut p, "Gate");
    let b = task(&mut p, "B", 2, 6);
    let c = task(&mut p, "C", 1, 3);
    fs(&mut p, a, gate);
    fs(&mut p, gate, b);
    fs(&mut p, c, gate);
    recalculate(&mut p);
    let settings = CcpmSettings { milestone_buffers: true, method: BufferMethod::RootSquareError, ..CcpmSettings::default() };
    p.enable_critical_chain(settings).unwrap();
    assert_eq!(p.tasks.iter().filter(|t| t.buffer.is_some()).count(), 3, "milestone, project and feeding buffers");
    let (back, _) = through_xml(&p);
    assert_eq!(chain_shape(&back), chain_shape(&p));
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
    let _ = (b, c);
}

#[test]
fn project_xml_from_project_with_its_own_numbering_turns_the_mode_on() {
    let Worked { mut p, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    // As Project could write it: other slots, no settings, the kinds in other words, the
    // critical chain not marked (worked out again).
    let (xml, _) = plancraft_core::mspdi::to_xml(&p);
    let at = xml.find("<Value>{").unwrap();
    let end = at + xml[at..].find("</Value>").unwrap();
    let xml = format!("{}<Value>{}", &xml[..at], &xml[end..]).replace("<Value>Feeding buffer</Value>", "<Value> FEEDING </Value>");
    assert!(!xml.contains("cut_and_paste"));
    let flag =
        |n| plancraft_core::mspdi::codes::field_id(plancraft_core::mspdi::codes::Slot { kind: CustomFieldKind::Flag, number: n }).unwrap();
    let xml = xml.replace(&format!("<FieldID>{}</FieldID><Value>1</Value>", flag(1)), "");
    let (mut back, notes) = plancraft_core::mspdi::from_xml(&xml, "Chain").unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    recalculate(&mut back);
    assert_eq!(chain_shape(&back), chain_shape(&p));
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
}

#[test]
fn project_xml_rows_that_cannot_be_buffers_stay_tasks() {
    let Worked { mut p, a, c, .. } = worked();
    let r = p.add_resource("Ana");
    p.assign(c, r, Some(1.0), None).unwrap();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    // Marked as buffers in the file: a task with work, and a summary; the settings garbled.
    let (xml, _) = plancraft_core::mspdi::to_xml(&p);
    let text =
        |n| plancraft_core::mspdi::codes::field_id(plancraft_core::mspdi::codes::Slot { kind: CustomFieldKind::Text, number: n }).unwrap();
    let mark = format!("<ExtendedAttribute><FieldID>{}</FieldID><Value>Feeding buffer</Value></ExtendedAttribute>", text(1));
    let mut xml = xml;
    for name in ["C", "A"] {
        let at = xml.find(&format!("<Name>{name}</Name>")).unwrap();
        let end = at + xml[at..].find("</Task>").unwrap();
        xml.insert_str(end, &mark);
    }
    assert_eq!(xml.matches("<Value>{").count(), 1, "the settings");
    let xml = xml.replace("<Value>{", "<Value>oops{");
    let (back, notes) = plancraft_core::mspdi::from_xml(&xml, "Chain").unwrap();
    assert!(notes.iter().any(|n| n.contains("kept as ordinary tasks")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("could not be read")), "{notes:?}");
    assert!(back.task(c).unwrap().buffer.is_none());
    assert!(back.task(a).unwrap().buffer.is_some(), "a task with no work can be marked a buffer");
    assert_eq!(back.ccpm.as_ref().unwrap().settings, CcpmSettings::default());
}

#[test]
fn project_xml_keeps_a_plan_field_named_like_a_chain_field_apart() {
    let Worked { mut p, a, b, .. } = worked();
    let f = p.add_custom_field("safe duration", CustomFieldKind::Duration, &[]).unwrap();
    p.set_custom_value(a, f, Some(CustomValue::Duration(DAY))).unwrap();
    let kind = p.add_custom_field("Buffer Type", CustomFieldKind::Text, &[]).unwrap();
    p.set_custom_value(b, kind, Some(CustomValue::Text("Project".into()))).unwrap();
    let on = p.add_custom_field("Critical Chain", CustomFieldKind::Flag, &[]).unwrap();
    p.set_custom_value(b, on, Some(CustomValue::Flag(true))).unwrap();
    let (_, notes) = plancraft_core::mspdi::to_xml(&p);
    assert!(notes.iter().any(|n| n.contains("(field)")), "{notes:?}");
    // Read back: the plan's fields as they were, the estimates as they were, the mode off.
    let (back, _) = through_xml(&p);
    let names: Vec<&str> = back.custom_fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["safe duration", "Buffer Type", "Critical Chain"]);
    assert_eq!(back.task(a).unwrap().safe_duration, Some(8 * DAY));
    assert_eq!(back.task(a).unwrap().custom.values().next(), Some(&CustomValue::Duration(DAY)));
    assert!(back.ccpm.is_none() && back.tasks.iter().all(|t| t.buffer.is_none()));
    // With the mode on, both kinds of field travel side by side.
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let (back, _) = through_xml(&p);
    assert_eq!(back.custom_fields.len(), 3);
    assert_eq!(chain_shape(&back), chain_shape(&p));
}

#[test]
fn project_xml_rows_marked_as_buffers_alone_do_not_turn_the_mode_on() {
    let Worked { p, b, .. } = worked();
    // Another program's "Buffer Type" field on a row that has subtasks: not PlanCraft's mode.
    let (xml, _) = plancraft_core::mspdi::to_xml(&p);
    let text1 =
        plancraft_core::mspdi::codes::field_id(plancraft_core::mspdi::codes::Slot { kind: CustomFieldKind::Text, number: 1 }).unwrap();
    let def = format!(
        "<ExtendedAttributes><ExtendedAttribute><FieldID>{text1}</FieldID><FieldName>Text1</FieldName><CFType>0</CFType><Alias>Buffer Type</Alias></ExtendedAttribute></ExtendedAttributes><Calendars>"
    );
    let mut xml = xml.replacen("<Calendars>", &def, 1);
    let at = xml.find("<Name>B</Name>").unwrap();
    let end = at + xml[at..].find("</Task>").unwrap();
    xml.insert_str(end, &format!("<ExtendedAttribute><FieldID>{text1}</FieldID><Value>Feeding</Value></ExtendedAttribute>"));
    let mut q = p.clone();
    let res = q.add_resource("Ana");
    q.assign(b, res, Some(1.0), None).unwrap();
    let (back, _) = plancraft_core::mspdi::from_xml(&xml, "Chain").unwrap();
    assert!(back.ccpm.is_some(), "a row that can be a buffer turns it on");
    let (xml_q, _) = plancraft_core::mspdi::to_xml(&q);
    let mut xml_q = xml_q.replacen("<Calendars>", &def, 1);
    let at = xml_q.find("<Name>B</Name>").unwrap();
    let end = at + xml_q[at..].find("</Task>").unwrap();
    xml_q.insert_str(end, &format!("<ExtendedAttribute><FieldID>{text1}</FieldID><Value>Feeding</Value></ExtendedAttribute>"));
    let (back, notes) = plancraft_core::mspdi::from_xml(&xml_q, "Chain").unwrap();
    assert!(back.ccpm.is_none(), "B has work: no buffer, no settings, no mode");
    assert!(notes.iter().any(|n| n.contains("kept as ordinary tasks")), "{notes:?}");
}

#[test]
fn project_xml_carries_a_buffer_that_is_used_up() {
    let mut p = project();
    let a = task(&mut p, "A", 2, 4);
    let b = task(&mut p, "B", 2, 4);
    let m = milestone(&mut p, "Finish");
    fs(&mut p, a, b);
    fs(&mut p, b, m);
    recalculate(&mut p);
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    p.set_actual_duration(a, 30 * DAY).unwrap();
    p.track_buffers(d(2026, 12, 1)).unwrap();
    let pb = p.tasks.iter().find(|t| t.buffer.is_some()).unwrap();
    assert_eq!(pb.duration, 0, "the buffer is used up");
    let (mut back, notes) = through_xml(&p);
    assert!(!notes.iter().any(|n| n.contains("ordinary tasks")), "{notes:?}");
    assert_eq!(chain_shape(&back), chain_shape(&p));
    assert_eq!(ccpm::buffer_status(&back), ccpm::buffer_status(&p));
    back.disable_critical_chain().unwrap();
    assert!(back.tasks.iter().all(|t| t.name != "Project buffer"), "turning it off takes the used-up buffer away");
}

#[test]
fn project_xml_feeding_chains_come_back_whole_through_late_tasks() {
    // A → B → Finish on the critical chain; C0 → C1 → B and C0 → X → Finish feed it. Turning
    // the mode on moves only the end of each feeding chain late, leaving a gap behind it.
    let mut p = project();
    let a = task(&mut p, "A", 6, 10);
    let b = task(&mut p, "B", 4, 8);
    let c0 = task(&mut p, "C0", 1, 2);
    let c1 = task(&mut p, "C1", 1, 2);
    let x = task(&mut p, "X", 1, 2);
    let m = milestone(&mut p, "Finish");
    fs(&mut p, a, b);
    fs(&mut p, b, m);
    fs(&mut p, c0, c1);
    fs(&mut p, c1, b);
    fs(&mut p, c0, x);
    fs(&mut p, x, m);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let chains: Vec<Vec<TaskId>> = r.buffers.iter().filter(|b| b.kind == BufferKind::Feeding).map(|b| b.chain.clone()).collect();
    assert!(chains.contains(&vec![c0, c1]) && chains.contains(&vec![c0, x]), "{chains:?}");
    let (back, _) = through_xml(&p);
    assert_eq!(chain_shape(&back), chain_shape(&p));
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
}

#[test]
fn project_xml_stretches_start_after_every_milestone_with_milestone_buffers() {
    // A milestone with nothing to protect in front of it gets no buffer, but the project
    // buffer's chain still starts after it.
    let mut p = project();
    let a = p.add_task("A", None);
    p.set_duration(a, 2 * DAY, false).unwrap();
    let gate = milestone(&mut p, "Gate");
    let b = task(&mut p, "B", 2, 6);
    let end = milestone(&mut p, "End");
    fs(&mut p, a, gate);
    fs(&mut p, gate, b);
    fs(&mut p, b, end);
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings { milestone_buffers: true, ..CcpmSettings::default() }).unwrap();
    assert_eq!(r.buffers.len(), 1, "{r:?}");
    assert_eq!(r.buffers[0].chain, vec![b]);
    let (back, _) = through_xml(&p);
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
}

#[test]
fn project_xml_puts_back_the_durations_tasks_had() {
    let mut p = project();
    // On its focused estimate already (the mode leaves it), and planned longer than its safe one.
    let a = p.add_task("A", None);
    p.set_duration(a, 4 * DAY, false).unwrap();
    p.set_chain_estimates(a, Some(4 * DAY), Some(8 * DAY)).unwrap();
    let b = p.add_task("B", None);
    p.set_duration(b, 10 * DAY, false).unwrap();
    p.set_chain_estimates(b, Some(6 * DAY), Some(8 * DAY)).unwrap();
    fs(&mut p, a, b);
    recalculate(&mut p);
    let mut off = p.clone();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let (mut back, _) = through_xml(&p);
    back.disable_critical_chain().unwrap();
    off.enable_critical_chain(CcpmSettings::default()).unwrap();
    off.disable_critical_chain().unwrap();
    assert_eq!(back.task(a).unwrap().duration, 4 * DAY);
    assert_eq!(back.task(b).unwrap().duration, 10 * DAY);
    assert_eq!(chain_shape(&back), chain_shape(&off));
}

#[test]
fn project_xml_with_thousands_of_buffers_behind_one_chain_stays_bounded() {
    // A hostile file: a long chain, and as many rows marked as feeding buffers, all behind its
    // last task. The chains rebuilt are bounded in all.
    let mut p = project();
    let n = 1_500;
    let mut prev: Option<TaskId> = None;
    for k in 0..n {
        let t = p.add_task(format!("T{k}"), None);
        p.set_duration(t, 60, false).unwrap();
        if let Some(x) = prev {
            fs(&mut p, x, t);
        }
        prev = Some(t);
    }
    let last = prev.unwrap();
    let lone = p.add_task("Lone", None);
    let mut found = Vec::new();
    for k in 0..n {
        let t = p.add_task(format!("Buffer {k}"), None);
        p.set_duration(t, 60, false).unwrap();
        fs(&mut p, last, t);
        found.push(ccpm::FoundBuffer { task: t, kind: BufferKind::Feeding, planned_start: None, planned_size: None });
    }
    recalculate(&mut p);
    let started = std::time::Instant::now();
    p.adopt_critical_chain(CcpmSettings::default(), &found, &[lone], None).unwrap();
    let ids: usize = p.tasks.iter().filter_map(|t| t.buffer.as_ref()).map(|b| b.chain.len()).sum();
    assert!(ids <= plancraft_core::limits::MAX_TASKS * 4 + n, "{ids}");
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    assert!(plancraft_core::limits::check_edit(&mut p).is_ok());
}

#[test]
fn estimates_can_be_filled_in_from_durations() {
    let mut p = project();
    let a = p.add_task("A", None);
    p.set_duration(a, 4 * DAY, false).unwrap();
    let b = task(&mut p, "B", 1, 3);
    let m = milestone(&mut p, "M");
    let manual = p.add_task("Manual", None);
    p.set_duration(manual, 2 * DAY, false).unwrap();
    p.set_schedule_mode(&[manual], ScheduleMode::Manual).unwrap();
    recalculate(&mut p);
    assert_eq!(p.fill_chain_estimates(50), 1, "only A has none and takes one");
    assert_eq!((p.task(a).unwrap().focused_duration, p.task(a).unwrap().safe_duration), (Some(2 * DAY), Some(4 * DAY)));
    assert_eq!(p.task(b).unwrap().focused_duration, Some(DAY), "an estimate given is kept");
    assert!(p.task(m).unwrap().focused_duration.is_none() && p.task(manual).unwrap().focused_duration.is_none());

    // A safe estimate given is kept, and the focused one never exceeds it; 0 counts as 1% and
    // more than 100 as 100%; started and elapsed tasks take none.
    let mut p = project();
    let kept = p.add_task("Kept", None);
    p.set_duration(kept, 4 * DAY, false).unwrap();
    p.set_chain_estimates(kept, None, Some(DAY)).unwrap();
    let whole = p.add_task("Whole", None);
    p.set_duration(whole, 2 * DAY, false).unwrap();
    let elapsed = p.add_task("Elapsed", None);
    p.set_typed_duration(elapsed, TypedDuration { minutes: 3 * 24 * 60, estimated: false, elapsed: true }).unwrap();
    let started = p.add_task("Started", None);
    p.set_duration(started, 2 * DAY, false).unwrap();
    p.set_percent_complete(started, 50).unwrap();
    recalculate(&mut p);
    assert_eq!(p.fill_chain_estimates(200), 2);
    assert_eq!((p.task(kept).unwrap().focused_duration, p.task(kept).unwrap().safe_duration), (Some(DAY), Some(DAY)));
    assert_eq!(p.task(whole).unwrap().focused_duration, Some(2 * DAY));
    assert!(p.task(elapsed).unwrap().focused_duration.is_none() && p.task(started).unwrap().focused_duration.is_none());
    p.set_chain_estimates(whole, None, None).unwrap();
    assert_eq!(p.fill_chain_estimates(0), 1);
    assert_eq!(p.task(whole).unwrap().focused_duration, Some(2 * DAY / 100));
}

/// Regression: with the mode on, a task's duration is its focused one; filling in an estimate
/// cleared meanwhile went by that instead of the duration it had.
#[test]
fn filling_in_while_it_is_on_goes_by_the_duration_a_task_had() {
    let Worked { mut p, b, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_eq!(p.task(b).unwrap().duration, 6 * DAY);
    p.set_chain_estimates(b, None, None).unwrap();
    assert_eq!(p.fill_chain_estimates(50), 1);
    assert_eq!((p.task(b).unwrap().focused_duration, p.task(b).unwrap().safe_duration), (Some(5 * DAY), Some(10 * DAY)));
}

#[test]
fn in_the_mode_the_critical_tasks_are_the_chain_and_buffers_have_no_card() {
    let Worked { mut p, a, b, c, dd, .. } = worked();
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    for id in [a, b, dd] {
        assert!(p.task(id).unwrap().sched.critical);
    }
    assert!(!p.task(c).unwrap().sched.critical, "C has no slack left (as late as possible) but is not on the chain");
    for b in &r.buffers {
        let i = p.task_index(b.id).unwrap();
        assert!(!p.on_board(i), "a buffer is no card on the Task Board");
    }
    p.disable_critical_chain().unwrap();
    assert!(p.task(c).unwrap().sched.critical == (p.task(c).unwrap().sched.total_slack <= p.settings.critical_slack));
}

// Tracking: how much of each buffer its chain has used.

#[test]
fn fever_chart_zones() {
    assert_eq!(Zone::of(0.0, 14.9), Zone::Green);
    assert_eq!(Zone::of(0.0, 15.0), Zone::Yellow);
    assert_eq!(Zone::of(0.0, 30.0), Zone::Red);
    assert_eq!(Zone::of(50.0, 44.0), Zone::Green);
    assert_eq!(Zone::of(50.0, 45.0), Zone::Yellow);
    assert_eq!(Zone::of(50.0, 65.0), Zone::Red);
    assert_eq!(Zone::of(100.0, 74.0), Zone::Green);
    assert_eq!(Zone::of(100.0, 100.0), Zone::Red);
    assert_eq!(Zone::of(f64::NAN, 10.0), Zone::Green);
    assert_eq!(Zone::of(50.0, f64::NAN), Zone::Red);
    assert_eq!(Zone::of(500.0, 80.0), Zone::Yellow, "done is at most 100%");
}

#[test]
fn a_late_task_uses_the_buffer_and_the_committed_finish_holds() {
    let Worked { mut p, a, dd, m, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let status = ccpm::buffer_status(&p);
    assert!(status.iter().all(|s| s.consumed == 0 && s.zone == Zone::Green), "{status:?}");
    let committed = finish(&p, m);
    assert_eq!(committed, dt(2026, 11, 12, 17));

    // A takes 6 days instead of 4: D now ends two days later, into the project buffer.
    p.set_actual_duration(a, 6 * DAY).unwrap();
    recalculate(&mut p);
    let project = |p: &Project| ccpm::buffer_status(p).into_iter().find(|s| s.kind == BufferKind::Project).unwrap();
    let s = project(&p);
    assert_eq!((s.consumed, s.planned_size), (2 * DAY, 6 * DAY));
    assert!((s.consumed_pct - 100.0 / 3.0).abs() < 0.01, "{}", s.consumed_pct);
    // A (6 days) done, B (6) and D (3) not: 40% of the chain.
    assert!((s.complete_pct - 40.0).abs() < 0.01, "{}", s.complete_pct);
    assert_eq!(s.zone, Zone::Green);
    assert_eq!(s.chain_end, Some(finish(&p, dd)));
    assert!(finish(&p, m) > committed, "before updating, the buffer row still has its planned size");

    // Updating the status: the buffer gives up the two days, and the finish holds.
    let day = d(2026, 10, 27);
    p.track_buffers(day).unwrap();
    assert_eq!(p.task(s.id).unwrap().duration, 4 * DAY);
    assert_eq!(finish(&p, m), committed);
    assert_eq!(ccpm::report(&p).unwrap().committed_finish, Some(committed));
    let history = &p.ccpm.as_ref().unwrap().history;
    assert_eq!(history.len(), 2, "one point per buffer");
    assert!(history.iter().any(|h| h.buffer == s.id && h.date == day && (h.consumed - s.consumed_pct).abs() < 0.01));
    // Updating again the same day replaces the day's points; it changes nothing else.
    p.track_buffers(day).unwrap();
    assert_eq!(p.ccpm.as_ref().unwrap().history.len(), 2);
    assert_eq!(p.task(s.id).unwrap().duration, 4 * DAY);
    p.track_buffers(d(2026, 10, 28)).unwrap();
    assert_eq!(p.ccpm.as_ref().unwrap().history.len(), 4);
}

#[test]
fn a_chain_running_past_its_buffer_moves_the_finish_and_turns_red() {
    let Worked { mut p, b, m, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let committed = finish(&p, m);
    // B needs 12 more days instead of 6: 6 days past a 6-day buffer... and then some.
    p.set_remaining_duration(b, 14 * DAY).unwrap();
    recalculate(&mut p);
    let s = ccpm::buffer_status(&p).into_iter().find(|s| s.kind == BufferKind::Project).unwrap();
    assert_eq!(s.consumed, 8 * DAY);
    assert!(s.consumed_pct > 100.0);
    assert_eq!(s.zone, Zone::Red);
    p.track_buffers(d(2026, 10, 20)).unwrap();
    assert_eq!(p.task(s.id).unwrap().duration, 0, "the buffer is used up");
    assert!(finish(&p, m) > committed, "the finish moves once the buffer is gone");
}

#[test]
fn a_feeding_chain_uses_its_own_buffer() {
    let Worked { mut p, c, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let feeding = |p: &Project| ccpm::buffer_status(p).into_iter().find(|s| s.kind == BufferKind::Feeding).unwrap();
    assert_eq!(feeding(&p).consumed, 0);
    // C (2 days, as late as possible) starts when planned and takes 3: it ends a day into its
    // 1-day buffer.
    let begun = start(&p, c);
    p.task_mut(c).unwrap().actual_start = Some(begun);
    p.set_actual_duration(c, 3 * DAY).unwrap();
    recalculate(&mut p);
    let s = feeding(&p);
    assert_eq!((s.consumed, s.planned_size), (DAY, DAY));
    assert_eq!(s.complete_pct, 100.0);
}

#[test]
fn tracking_needs_the_mode_and_turning_it_on_again_starts_afresh() {
    let Worked { mut p, a, .. } = worked();
    assert!(p.track_buffers(d(2026, 10, 20)).is_err());
    assert!(ccpm::buffer_status(&p).is_empty());
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    p.set_actual_duration(a, 6 * DAY).unwrap();
    p.track_buffers(d(2026, 10, 27)).unwrap();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert!(p.ccpm.as_ref().unwrap().history.is_empty());
    assert!(ccpm::buffer_status(&p).iter().all(|s| s.consumed == 0));
}

#[test]
fn hostile_tracking_values_are_brought_into_range() {
    let Worked { mut p, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    p.track_buffers(d(2026, 10, 20)).unwrap();
    let mut json: serde_json::Value = serde_json::from_str(&plancraft_core::io::to_json(&p).unwrap()).unwrap();
    json["ccpm"]["history"][0]["consumed"] = 1e308.into();
    json["ccpm"]["history"][1]["complete"] = (-5.0).into();
    json["ccpm"]["history"][0]["date"] = "9999-01-01".into();
    json["ccpm"]["history"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({ "buffer": 424242, "date": "2026-10-21", "complete": 1.0, "consumed": 1.0 }));
    let buffer = json["tasks"].as_array().unwrap().iter().position(|t| t.get("buffer").is_some()).unwrap();
    json["tasks"][buffer]["buffer"]["planned_size"] = i64::MAX.into();
    let (back, notes) =
        plancraft_core::io::from_json_with_notes(&serde_json::to_string(&json).unwrap(), std::path::Path::new("x.plancraft")).unwrap();
    assert!(notes.iter().any(|n| n.contains("Critical Chain settings")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("buffer history")), "{notes:?}");
    let h = &back.ccpm.as_ref().unwrap().history;
    assert_eq!(h.len(), 2, "the point for a task that does not exist is dropped");
    assert!(h.windows(2).all(|w| w[0].date <= w[1].date), "oldest first once the dates are in range");
    assert!(h.iter().all(|x| (0.0..=100.0).contains(&x.complete) && (-1000.0..=1000.0).contains(&x.consumed) && x.date.year() <= 2300));
    assert!(back.tasks.iter().filter_map(|t| t.buffer.as_ref()).all(|b| b.planned_size <= plancraft_core::limits::MAX_MINUTES));
    assert!(plancraft_core::limits::sanitize(&mut back.clone()).is_empty());
}

/// A plan with buffers placed before buffers remembered their planned start and size.
fn older_plan(p: &Project) -> Project {
    let mut json: serde_json::Value = serde_json::from_str(&plancraft_core::io::to_json(p).unwrap()).unwrap();
    for t in json["tasks"].as_array_mut().unwrap() {
        if let Some(b) = t.get_mut("buffer").and_then(|b| b.as_object_mut()) {
            b.remove("planned_start");
            b.remove("planned_size");
        }
    }
    let (back, notes) = plancraft_core::io::from_json_with_notes(&json.to_string(), std::path::Path::new("old.plancraft")).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    back
}

#[test]
fn buffers_from_an_older_plan_are_tracked_from_where_they_are() {
    let Worked { mut p, a, m, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let committed = finish(&p, m);
    let sizes = |p: &Project| p.tasks.iter().filter(|t| t.buffer.is_some()).map(|t| t.duration).collect::<Vec<_>>();
    let planned = sizes(&p);
    let mut old = older_plan(&p);
    recalculate(&mut old);
    assert!(old.tasks.iter().filter_map(|t| t.buffer.as_ref()).all(|b| b.planned_start.is_none()));
    // Before anything happens: nothing used, sizes as they are.
    assert!(ccpm::buffer_status(&old).iter().all(|s| s.consumed == 0 && s.planned_size > 0), "{:?}", ccpm::buffer_status(&old));
    old.track_buffers(d(2026, 10, 20)).unwrap();
    assert_eq!(sizes(&old), planned, "updating keeps the buffers");
    assert_eq!(finish(&old, m), committed);
    assert!(old.tasks.iter().filter_map(|t| t.buffer.as_ref()).all(|b| b.planned_start.is_some() && b.planned_size > 0));
    // From then on it is tracked as usual: A two days late takes two days of the project buffer.
    old.set_actual_duration(a, 6 * DAY).unwrap();
    old.track_buffers(d(2026, 10, 27)).unwrap();
    assert_eq!(finish(&old, m), committed);
}

#[test]
fn a_slip_its_feeding_buffer_takes_is_not_counted_again_by_the_project_buffer() {
    let Worked { mut p, c, m, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let committed = finish(&p, m);
    let of = |p: &Project, kind| ccpm::buffer_status(p).into_iter().find(|s| s.kind == kind).unwrap();
    let project = of(&p, BufferKind::Project);
    // C takes 3 days instead of 2: a day of its 1-day feeding buffer.
    let begun = start(&p, c);
    p.task_mut(c).unwrap().actual_start = Some(begun);
    p.set_actual_duration(c, 3 * DAY).unwrap();
    recalculate(&mut p);
    let status = p.track_buffers(d(2026, 10, 22)).unwrap();
    let feeding = status.iter().find(|s| s.kind == BufferKind::Feeding).unwrap();
    assert_eq!(feeding.consumed, DAY);
    let after = status.iter().find(|s| s.kind == BufferKind::Project).unwrap();
    assert_eq!(after.consumed, 0, "{status:?}");
    assert_eq!(p.task(project.id).unwrap().duration, project.planned_size);
    assert_eq!(finish(&p, m), committed);
    let h = &p.ccpm.as_ref().unwrap().history;
    assert!(h.iter().any(|x| x.buffer == project.id && x.consumed == 0.0), "{h:?}");
    assert_eq!(of(&p, BufferKind::Feeding).consumed, DAY);
}

#[test]
fn a_buffer_resized_by_hand_keeps_its_size_through_tracking() {
    let Worked { mut p, a, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let id = ccpm::buffer_status(&p).into_iter().find(|s| s.kind == BufferKind::Project).unwrap().id;
    p.set_duration(id, 10 * DAY, false).unwrap();
    p.track_buffers(d(2026, 10, 20)).unwrap();
    assert_eq!(p.task(id).unwrap().duration, 10 * DAY);
    // Two days late: 8 left of 10.
    p.set_actual_duration(a, 6 * DAY).unwrap();
    p.track_buffers(d(2026, 10, 27)).unwrap();
    assert_eq!(p.task(id).unwrap().duration, 8 * DAY);
}

#[test]
fn tracking_later_follows_progress_and_a_chain_catching_up_gives_buffer_back() {
    let Worked { mut p, a, b, m, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let committed = finish(&p, m);
    let id = ccpm::buffer_status(&p).into_iter().find(|s| s.kind == BufferKind::Project).unwrap().id;
    p.set_actual_duration(a, 6 * DAY).unwrap();
    p.track_buffers(d(2026, 10, 27)).unwrap();
    assert_eq!(p.task(id).unwrap().duration, 4 * DAY);
    // B turns out to need 4 days instead of 6: the chain is back on plan.
    p.set_duration(b, 4 * DAY, false).unwrap();
    let status = p.track_buffers(d(2026, 10, 29)).unwrap();
    assert_eq!(p.task(id).unwrap().duration, 6 * DAY, "{status:?}");
    assert_eq!(finish(&p, m), committed);
    let h: Vec<_> = p.ccpm.as_ref().unwrap().history.iter().filter(|x| x.buffer == id).map(|x| (x.date, x.consumed > 0.0)).collect();
    assert_eq!(h, vec![(d(2026, 10, 27), true), (d(2026, 10, 29), false)]);
}

#[test]
fn undoing_a_status_update_puts_the_buffers_and_history_back() {
    let Worked { mut p, a, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    p.set_actual_duration(a, 6 * DAY).unwrap();
    recalculate(&mut p);
    let before = p.clone();
    let mut doc = Document::new(1, p, None);
    doc.try_edit("Update Buffer Status", ChangeSource::User, |p| p.track_buffers(d(2026, 10, 27))).unwrap();
    assert!(!doc.project.ccpm.as_ref().unwrap().history.is_empty());
    assert!(doc.undo());
    assert!(doc.project.ccpm.as_ref().unwrap().history.is_empty());
    assert_eq!(shape(&doc.project), shape(&before));
    assert!(doc.redo());
    assert_eq!(doc.project.ccpm.as_ref().unwrap().history.len(), 2);
}

#[test]
fn tracking_survives_saving_and_opening() {
    let Worked { mut p, a, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    p.set_actual_duration(a, 6 * DAY).unwrap();
    p.track_buffers(d(2026, 10, 27)).unwrap();
    let json = plancraft_core::io::to_json(&p).unwrap();
    let (back, notes) = plancraft_core::io::from_json_with_notes(&json, std::path::Path::new("chain.plancraft")).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(back.ccpm.as_ref().unwrap().history, p.ccpm.as_ref().unwrap().history);
    let buffers = |p: &Project| p.tasks.iter().filter_map(|t| t.buffer.clone()).collect::<Vec<_>>();
    assert_eq!(buffers(&back), buffers(&p));
}

#[test]
fn the_history_keeps_the_newest_points() {
    let Worked { mut p, .. } = worked();
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let first = d(2026, 10, 20);
    // Two buffers a day: one more day than fits.
    let days = ccpm::MAX_HISTORY / 2 + 1;
    for i in 0..days {
        p.track_buffers(plancraft_core::dates::add_days(first, i as i64).unwrap()).unwrap();
    }
    let h = &p.ccpm.as_ref().unwrap().history;
    assert_eq!(h.len(), ccpm::MAX_HISTORY);
    assert!(h.iter().all(|x| x.date > first), "the first day went");
    assert_eq!(h.last().unwrap().date, plancraft_core::dates::add_days(first, days as i64 - 1).unwrap());
}

/// The test plan from issue 48 (its Project 2): five phases of tasks one after another, each
/// ending in a design review, then the submission after the last. Every phase after the first is
/// held by a Start No Earlier Than date where the one before ends with its buffer (half its
/// safety): Feb 8, Mar 17, Apr 20 and May 27, 2027, at 13:00. The day counts are the focused
/// estimates; the safe ones are twice as long. `linked` also links each review to the next
/// phase's first task.
struct Phased {
    p: Project,
    /// Each phase's tasks and its review, in order.
    phases: Vec<Vec<TaskId>>,
    submission: TaskId,
}

const PHASE_DAYS: [&[i64]; 5] = [&[5, 2, 10], &[1, 5, 2, 10], &[10, 5, 1], &[2, 10, 5, 1], &[5, 2, 10]];

fn phase_dates() -> [DateTime; 4] {
    [dt(2027, 2, 8, 13), dt(2027, 3, 17, 13), dt(2027, 4, 20, 13), dt(2027, 5, 27, 13)]
}

fn phased(linked: bool) -> Phased {
    let mut p = Project::new("MedDev", d(2027, 1, 4));
    let (phases, submission) = add_phases(&mut p, 1, linked);
    recalculate(&mut p);
    Phased { p, phases, submission }
}

/// The test plan's five phases at outline level `top` (their tasks one level below), each but the
/// first held by a date, and the submission after the last: each phase's tasks and its review,
/// and the submission.
fn add_phases(p: &mut Project, top: u16, linked: bool) -> (Vec<Vec<TaskId>>, TaskId) {
    let mut phases = Vec::new();
    for (k, days) in PHASE_DAYS.iter().enumerate() {
        let summary = p.add_task(format!("Phase 2.{k}"), None);
        let mut ids: Vec<TaskId> = days.iter().enumerate().map(|(n, f)| task(p, &format!("Task 2.{k}.{}", n + 1), *f, 2 * f)).collect();
        ids.push(milestone(p, &format!("Design Review 2.{k}")));
        for id in &ids {
            p.task_mut(*id).unwrap().outline_level = top + 1;
        }
        p.task_mut(summary).unwrap().outline_level = top;
        for w in ids.windows(2) {
            fs(p, w[0], w[1]);
        }
        if let Some(date) = k.checked_sub(1).map(|i| phase_dates()[i]) {
            p.task_mut(ids[0]).unwrap().constraint = Constraint { kind: ConstraintKind::Snet, date: Some(date) };
        }
        phases.push(ids);
    }
    let submission = milestone(p, "510(k) Submission");
    p.task_mut(submission).unwrap().outline_level = top;
    fs(p, *phases[4].last().unwrap(), submission);
    if linked {
        for k in 0..4 {
            fs(p, *phases[k].last().unwrap(), phases[k + 1][0]);
        }
    }
    (phases, submission)
}

/// Buffers of a kind, in the order of their rows.
fn buffers_of(r: &ccpm::CcpmReport, kind: BufferKind) -> Vec<&ccpm::BufferInfo> {
    r.buffers.iter().filter(|b| b.kind == kind).collect()
}

/// Half-day buffers, as the test plan has them.
fn exact() -> CcpmSettings {
    CcpmSettings { whole_days: false, ..CcpmSettings::default() }
}

#[test]
fn phases_held_by_dates_get_phase_buffers() {
    let Phased { mut p, phases, submission } = phased(false);
    let before = shape(&p);
    let r = p.enable_critical_chain(exact()).unwrap();
    assert!(r.dangling.is_empty(), "every phase is protected: {:?}", r.dangling);
    assert!(r.overlaps.is_empty(), "{:?}", r.overlaps);
    assert!(buffers_of(&r, BufferKind::Feeding).is_empty());
    let phase = buffers_of(&r, BufferKind::Phase);
    // Half the safety of each phase, as the test plan works them out.
    let sizes: Vec<Minutes> = phase.iter().map(|b| b.size).collect();
    assert_eq!(sizes, vec![DAY * 17 / 2, 9 * DAY, 8 * DAY, 9 * DAY]);
    for (k, b) in phase.iter().enumerate() {
        assert_eq!(b.chain, phases[k], "phase {k}: its tasks and review");
        assert_eq!(b.protects, Some(phases[k + 1][0]), "phase {k}: the next phase's first task");
        // Right after the review, ending where the next phase starts (nothing moves).
        assert!(start(&p, b.id) >= finish(&p, *phases[k].last().unwrap()));
        assert_eq!(start(&p, phases[k + 1][0]), phase_dates()[k]);
        assert!(finish(&p, b.id) <= phase_dates()[k]);
        assert_eq!(p.task(b.id).unwrap().deadline, None, "the next phase's start is checked as it is, not copied");
    }
    assert_eq!((start(&p, phase[0].id), finish(&p, phase[0].id)), (dt(2027, 1, 27, 8), dt(2027, 2, 8, 12)));
    // The last phase is the critical chain, with the project buffer before the submission.
    assert_eq!(r.critical_chain, [phases[4].clone(), vec![submission]].concat());
    let pb = buffers_of(&r, BufferKind::Project);
    assert_eq!((pb.len(), pb[0].size, pb[0].protects), (1, DAY * 17 / 2, Some(submission)));
    assert_eq!(finish(&p, submission), dt(2027, 7, 1, 17));
    assert_eq!(r.committed_finish, Some(dt(2027, 7, 1, 17)));

    // Working it out again gives the same buffers; turning it off puts the plan back.
    let again = chain_shape(&p);
    p.enable_critical_chain(exact()).unwrap();
    assert_eq!(chain_shape(&p), again);
    p.disable_critical_chain().unwrap();
    assert_eq!(shape(&p), before);
}

#[test]
fn a_phase_buffer_running_past_the_next_phase_shows_as_an_overlap() {
    // In whole days the half-day buffers round up and run half a day into the next phase.
    let Phased { mut p, phases, .. } = phased(false);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let phase: Vec<TaskId> = buffers_of(&r, BufferKind::Phase).iter().map(|b| b.id).collect();
    assert_eq!(phase.len(), 4);
    assert_eq!(r.overlaps, vec![phase[0]], "the first phase's 8.5-day buffer became 9 days");
    let warned = |p: &Project| p.task(phase[0]).unwrap().sched.warnings.iter().any(|w| w.contains("next phase starts"));
    assert!(warned(&p), "{:?}", p.task(phase[0]).unwrap().sched.warnings);
    for (k, first) in phases.iter().skip(1).map(|ph| ph[0]).enumerate() {
        assert_eq!(start(&p, first), phase_dates()[k], "the dates hold");
    }
    // Regression: moving the next phase's date (as the warning advises) clears it at once, in
    // the report and on the row, without working the chain out again.
    let next = phases[1][0];
    p.task_mut(next).unwrap().constraint.date = Some(dt(2027, 2, 9, 13));
    recalculate(&mut p);
    assert!(!ccpm::report(&p).unwrap().overlaps.contains(&phase[0]));
    assert!(!warned(&p), "{:?}", p.task(phase[0]).unwrap().sched.warnings);
    p.task_mut(next).unwrap().constraint.date = Some(dt(2027, 2, 5, 13));
    recalculate(&mut p);
    assert!(ccpm::report(&p).unwrap().overlaps.contains(&phase[0]));
    assert!(warned(&p));

    // A phase running late runs into the next one, which stays on its date.
    let Phased { mut p, phases, .. } = phased(false);
    p.enable_critical_chain(exact()).unwrap();
    let late = phases[1][1];
    let had = p.task(late).unwrap().duration;
    p.set_duration(late, had + DAY, false).unwrap();
    recalculate(&mut p);
    let r = ccpm::report(&p).unwrap();
    let second = buffers_of(&r, BufferKind::Phase)[1].id;
    assert_eq!(r.overlaps, vec![second]);
    assert_eq!(start(&p, phases[2][0]), phase_dates()[1]);
    // Tracking: the phase has used a day of its buffer, and the buffer shrinks to keep the date.
    let status = p.track_buffers(d(2027, 2, 15)).unwrap();
    let s = status.iter().find(|s| s.id == second).unwrap();
    assert_eq!((s.kind, s.consumed), (BufferKind::Phase, DAY));
    assert_eq!(p.task(second).unwrap().duration, 8 * DAY);
    assert!(ccpm::report(&p).unwrap().overlaps.is_empty());
}

#[test]
fn linked_phases_held_by_dates_get_phase_buffers_too() {
    // Linked as well as held by dates (one by its summary's date): each phase still waits for
    // its date, and gets a phase buffer rather than a feeding one.
    let Phased { mut p, phases, .. } = phased(true);
    held_by_its_summary(&mut p, &phases);
    let r = p.enable_critical_chain(exact()).unwrap();
    assert!(buffers_of(&r, BufferKind::Feeding).is_empty(), "{:?}", r.buffers);
    let phase = buffers_of(&r, BufferKind::Phase);
    assert_eq!(phase.iter().map(|b| b.protects).collect::<Vec<_>>(), (1..5).map(|k| Some(phases[k][0])).collect::<Vec<_>>());
    assert!(r.overlaps.is_empty() && r.dangling.is_empty());
    for (k, first) in phases.iter().skip(1).map(|ph| ph[0]).enumerate() {
        assert_eq!(start(&p, first), phase_dates()[k]);
    }
    // Linked, a phase running late (by more than its buffer) pushes the next one past its date:
    // an overlap all the same, and the next phase, starting late, now runs into its own
    // buffer's due date too. The phase after that still starts on its date.
    let late = phases[1][1];
    let had = p.task(late).unwrap().duration;
    p.set_duration(late, had + 10 * DAY, false).unwrap();
    recalculate(&mut p);
    let r = ccpm::report(&p).unwrap();
    assert_eq!(r.overlaps, vec![phase[1].id, phase[2].id]);
    assert!(start(&p, phases[2][0]) > phase_dates()[1]);
    assert_eq!(start(&p, phases[3][0]), phase_dates()[2]);
}

/// Moves the date holding phase 2.2 from its first task to its summary.
fn held_by_its_summary(p: &mut Project, phases: &[Vec<TaskId>]) {
    let summary = p.tasks[p.tasks.iter().position(|t| t.id == phases[2][0]).unwrap() - 1].id;
    let date = p.task(phases[2][0]).unwrap().constraint;
    p.task_mut(phases[2][0]).unwrap().constraint = Constraint::default();
    p.task_mut(summary).unwrap().constraint = date;
    recalculate(p);
}

#[test]
fn project_xml_carries_phase_buffers_back() {
    for linked in [false, true] {
        let Phased { mut p, phases, .. } = phased(linked);
        if linked {
            held_by_its_summary(&mut p, &phases);
        }
        p.enable_critical_chain(exact()).unwrap();
        let (xml, _) = plancraft_core::mspdi::to_xml(&p);
        assert!(xml.contains("<Value>Phase buffer</Value>"));
        let (back, notes) = through_xml(&p);
        assert!(!notes.iter().any(|n| n.contains("at other times")), "{notes:?}");
        // (A summary's own duration comes back as the span of its subtasks.)
        let leaves = |p: &Project| -> Vec<String> {
            let rows = chain_shape(p);
            p.tasks.iter().zip(rows).filter(|(t, _)| !t.sched.is_summary).map(|(_, r)| r).collect()
        };
        assert_eq!(leaves(&back), leaves(&p), "linked: {linked}");
        assert_eq!(ccpm::report(&back), ccpm::report(&p), "linked: {linked}");
    }
}

fn hold(p: &mut Project, id: TaskId, kind: ConstraintKind, at: DateTime) {
    p.task_mut(id).unwrap().constraint = Constraint { kind, date: Some(at) };
}

fn phase_buffers(p: &Project) -> Vec<(Vec<TaskId>, Option<TaskId>)> {
    p.tasks
        .iter()
        .filter_map(|t| t.buffer.as_ref())
        .filter(|b| b.kind == BufferKind::Phase)
        .map(|b| (b.chain.clone(), b.protects))
        .collect()
}

#[test]
fn a_parallel_stream_of_the_same_phase_is_not_the_next_phase() {
    // Regression: phase 2 (held by its summary's date) runs two streams side by side, C → D and
    // E → F. C → D's buffer protected E, which starts with it, so it "ran into" it at once.
    let mut p = project();
    let a = task(&mut p, "A", 2, 4);
    let b = task(&mut p, "B", 2, 4);
    fs(&mut p, a, b);
    let s2 = p.add_task("Phase 2", None);
    let streams: Vec<TaskId> = ["C", "D", "E", "F"].iter().map(|n| task(&mut p, n, 2, 4)).collect();
    fs(&mut p, streams[0], streams[1]);
    fs(&mut p, streams[2], streams[3]);
    let s3 = p.add_task("Phase 3", None);
    let g = task(&mut p, "G", 4, 8);
    for id in streams.iter().chain([&g]) {
        p.task_mut(*id).unwrap().outline_level = 2;
    }
    hold(&mut p, s2, ConstraintKind::Snet, dt(2026, 11, 9, 8));
    hold(&mut p, s3, ConstraintKind::Snet, dt(2026, 12, 7, 8));
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert!(r.overlaps.is_empty() && r.dangling.is_empty(), "{r:?}");
    let mut got = phase_buffers(&p);
    got.sort();
    let mut want = vec![(vec![a, b], Some(streams[0])), (vec![streams[0], streams[1]], Some(g)), (vec![streams[2], streams[3]], Some(g))];
    want.sort();
    assert_eq!(got, want);
    // Read back from Project XML, each buffer protects the same task.
    let (back, _) = through_xml(&p);
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
}

#[test]
fn another_project_in_the_same_file_is_not_the_next_phase() {
    // Regression (issue 48's two projects in one file): project 1, linked from start to finish,
    // took project 2's second phase (the first held by a date starting after it) as its next
    // phase, so it got a phase buffer after its submission, flagged as running into that phase.
    // Project 2 starts on a date with it, so it runs alongside, not after. A file is one
    // project: project 1 is left unprotected (its warning says so), and project 2's phases, a
    // level down under their project's summary, still get theirs. (Had project 2 no date where
    // it starts, its second phase would look like the next phase: the outline can't tell.)
    let mut p = Project::new("MedDev", d(2027, 1, 4));
    let one = p.add_task("Project 1", None);
    let chain: Vec<TaskId> = [5, 10, 5].iter().enumerate().map(|(n, f)| task(&mut p, &format!("Task 1.{n}"), *f, 2 * f)).collect();
    let submitted = milestone(&mut p, "510(k) Submission - Project 1");
    let chain = [chain, vec![submitted]].concat();
    for w in chain.windows(2) {
        fs(&mut p, w[0], w[1]);
    }
    for id in &chain {
        p.task_mut(*id).unwrap().outline_level = 2;
    }
    let two = p.add_task("Project 2", None);
    p.task_mut(two).unwrap().outline_level = 1;
    let (phases, submission) = add_phases(&mut p, 2, false);
    hold(&mut p, phases[0][0], ConstraintKind::Snet, dt(2027, 1, 4, 8));
    assert_eq!(p.task(one).unwrap().outline_level, 1);
    recalculate(&mut p);
    let r = p.enable_critical_chain(exact()).unwrap();
    assert!(r.overlaps.is_empty(), "{:?}", r.overlaps);
    assert_eq!(r.dangling, vec![submitted], "project 1 has nothing to protect it in this file");
    let want: Vec<(Vec<TaskId>, Option<TaskId>)> = (0..4).map(|k| (phases[k].clone(), Some(phases[k + 1][0]))).collect();
    assert_eq!(phase_buffers(&p), want);
    assert_eq!(r.critical_chain, [phases[4].clone(), vec![submission]].concat());
    let warnings = &p.task(submitted).unwrap().sched.warnings;
    assert!(warnings.iter().all(|w| !w.contains("next phase")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w == ccpm::DANGLING && w.contains("file of its own")), "{warnings:?}");
    // Read back from Project XML, the same.
    let (back, _) = through_xml(&p);
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
}

#[test]
fn undated_work_in_the_next_phase_does_not_hide_it() {
    // Regression (review of the rule above): phase 2 starts on its date (C), but some of its work
    // starts earlier: prep work linked from phase 1, a task already under way, or a manually
    // scheduled one. Phase 2 was passed over (its first task held no date), so phase 1 got no
    // buffer, or one protecting a later phase.
    for how in ["prep", "started", "manual"] {
        let mut p = project();
        let one = p.add_task("Phase 1", None);
        let a = task(&mut p, "A", 4, 8);
        let b = task(&mut p, "B", 2, 4);
        let two = p.add_task("Phase 2", None);
        let early = task(&mut p, "Early", 2, 4);
        let c = task(&mut p, "C", 2, 4);
        let dd = task(&mut p, "D", 2, 4);
        let three = p.add_task("Phase 3", None);
        let e = task(&mut p, "E", 2, 4);
        for (id, level) in [(one, 1), (a, 2), (b, 2), (two, 1), (early, 2), (c, 2), (dd, 2), (three, 1), (e, 2)] {
            p.task_mut(id).unwrap().outline_level = level;
        }
        fs(&mut p, a, b);
        fs(&mut p, c, dd);
        fs(&mut p, early, dd);
        hold(&mut p, c, ConstraintKind::Snet, dt(2026, 11, 16, 8));
        hold(&mut p, e, ConstraintKind::Snet, dt(2026, 12, 14, 8));
        match how {
            "prep" => fs(&mut p, a, early),
            "started" => p.set_percent_complete(early, 50).unwrap(),
            _ => p.set_schedule_mode(&[early], ScheduleMode::Manual).unwrap(),
        }
        recalculate(&mut p);
        assert!(start(&p, early) < start(&p, c), "{how}: the early work starts first");
        let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
        let after_b = phase_buffers(&p).into_iter().find(|(chain, _)| chain.last() == Some(&b));
        assert_eq!(after_b.map(|(_, to)| to), Some(Some(c)), "{how}: {r:?}");
        assert!(!r.dangling.contains(&b), "{how}");
        let (back, _) = through_xml(&p);
        assert_eq!(ccpm::report(&back), ccpm::report(&p), "{how}");
    }
}

#[test]
fn a_chain_deep_in_a_phase_finds_the_next_phase_two_levels_up() {
    // Phase 1 › Stream › A → B, then Phase 2 starting on its date: B climbs past its stream and
    // its phase to find it.
    let mut p = project();
    let one = p.add_task("Phase 1", None);
    let stream = p.add_task("Stream", None);
    let a = task(&mut p, "A", 4, 8);
    let b = task(&mut p, "B", 2, 4);
    let two = p.add_task("Phase 2", None);
    let c = task(&mut p, "C", 2, 4);
    let z = task(&mut p, "Z", 2, 4);
    for (id, level) in [(one, 1), (stream, 2), (a, 3), (b, 3), (two, 1), (c, 2), (z, 2)] {
        p.task_mut(id).unwrap().outline_level = level;
    }
    fs(&mut p, a, b);
    fs(&mut p, c, z);
    hold(&mut p, c, ConstraintKind::Snet, dt(2026, 11, 16, 8));
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert!(r.dangling.is_empty() && r.overlaps.is_empty(), "{r:?}");
    assert_eq!(phase_buffers(&p), vec![(vec![a, b], Some(c))]);
    let (back, _) = through_xml(&p);
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
}

#[test]
fn buffers_placed_at_the_same_row_keep_their_levels() {
    // Regression (found by the outline sweep): B's buffer goes after its whole phase, at the top
    // level (a summary above B has links), and C's right after C, the phase's last task: the same
    // row. C's went in below B's, one level deeper, so B's buffer became a summary of C's (and
    // Project XML read it back as an ordinary task).
    let mut p = project();
    let q = task(&mut p, "Q", 2, 4);
    let phase = p.add_task("Phase 1", None);
    let a = task(&mut p, "A", 2, 4);
    let sub = p.add_task("Linked", None);
    let b = task(&mut p, "B", 2, 4);
    let c = task(&mut p, "C", 2, 4);
    let held = task(&mut p, "H", 4, 8);
    for (id, level) in [(q, 1), (phase, 1), (a, 2), (sub, 2), (b, 3), (c, 2), (held, 1)] {
        p.task_mut(id).unwrap().outline_level = level;
    }
    fs(&mut p, q, sub);
    hold(&mut p, held, ConstraintKind::Snet, dt(2026, 12, 7, 8));
    recalculate(&mut p);
    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let mut after: Vec<TaskId> = phase_buffers(&p).into_iter().filter_map(|(chain, _)| chain.last().copied()).collect();
    after.sort();
    let mut want = vec![a, b, c];
    want.sort();
    assert_eq!(after, want, "{r:?}");
    assert!(p.tasks.iter().all(|t| t.buffer.is_none() || !t.sched.is_summary), "a buffer has subtasks");
    let (back, _) = through_xml(&p);
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
}

#[test]
fn must_start_on_dates_and_milestones_hold_phases_too() {
    for gate_is_milestone in [false, true] {
        let mut p = project();
        let a = task(&mut p, "A", 4, 8);
        let gate = if gate_is_milestone { milestone(&mut p, "Gate") } else { task(&mut p, "B", 2, 4) };
        let kind = if gate_is_milestone { ConstraintKind::Snet } else { ConstraintKind::Mso };
        hold(&mut p, gate, kind, dt(2026, 11, 16, 8));
        let z = task(&mut p, "Z", 2, 4);
        fs(&mut p, gate, z);
        recalculate(&mut p);
        let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
        assert!(r.dangling.is_empty(), "milestone gate: {gate_is_milestone}; {r:?}");
        assert_eq!(phase_buffers(&p), vec![(vec![a], Some(gate))], "milestone gate: {gate_is_milestone}");
        assert_eq!(start(&p, gate), dt(2026, 11, 16, 8));
        p.disable_critical_chain().unwrap();
        assert_eq!(p.task(gate).unwrap().constraint.kind, kind, "its own date comes back");
    }
}

#[test]
fn a_date_that_holds_no_phase_gets_no_phase_buffer() {
    // A manually scheduled task with a date, and a held task above the chain in the outline (not
    // linked to it), are no phase the chain comes before: it stays dangling.
    for manual in [true, false] {
        let mut p = project();
        let (a, b) = if manual {
            let a = task(&mut p, "A", 4, 8);
            let b = task(&mut p, "B", 2, 4);
            (a, b)
        } else {
            let b = task(&mut p, "B", 2, 4);
            let a = task(&mut p, "A", 4, 8);
            (a, b)
        };
        hold(&mut p, b, ConstraintKind::Snet, dt(2026, 11, 16, 8));
        if manual {
            p.task_mut(b).unwrap().mode = ScheduleMode::Manual;
        }
        let z = task(&mut p, "Z", 2, 4);
        fs(&mut p, b, z);
        recalculate(&mut p);
        let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
        assert!(phase_buffers(&p).is_empty(), "manual: {manual}; {:?}", phase_buffers(&p));
        assert!(r.dangling.contains(&a), "manual: {manual}; {r:?}");
    }
}

#[test]
fn project_xml_reads_a_phase_chain_back_as_it_was_made() {
    // Regression: read back, a phase chain walked on through a task already on a feeding chain
    // (F1, feeding H2 through F2), so G's phase buffer held F1's safety twice.
    let mut p = project();
    let f1 = task(&mut p, "F1", 2, 4);
    let f2 = task(&mut p, "F2", 2, 4);
    let g = task(&mut p, "G", 1, 2);
    let h = task(&mut p, "H", 6, 12);
    let h2 = task(&mut p, "H2", 2, 4);
    fs(&mut p, f1, f2);
    fs(&mut p, f2, h2);
    fs(&mut p, f1, g);
    fs(&mut p, h, h2);
    hold(&mut p, h, ConstraintKind::Snet, dt(2026, 11, 2, 8));
    recalculate(&mut p);
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    assert_eq!(phase_buffers(&p), vec![(vec![g], Some(h))]);
    let (back, _) = through_xml(&p);
    assert_eq!(phase_buffers(&back), phase_buffers(&p));
    assert_eq!(ccpm::report(&back), ccpm::report(&p));
}

/// Turning the mode on levels first (with `level: true`), then adds the resource-wait links and
/// clears the chain's own delays. Tasks off the chain kept the delays that first leveling pass
/// gave them, measured against a schedule that has since changed (issue #80): Level All right
/// afterwards removed them and pulled the committed finish in, with no overallocation.
#[test]
fn leveling_delays_off_the_chain_are_measured_again_once_the_chain_stands() {
    let mut p = project();
    // The chain: Ana works S1 → S2 → S3, back to back on focused estimates.
    let s1 = task(&mut p, "S1", 4, 8);
    let s2 = task(&mut p, "S2", 4, 8);
    let s3 = task(&mut p, "S3", 4, 8);
    let m = milestone(&mut p, "Finish");
    fs(&mut p, s1, s2);
    fs(&mut p, s2, s3);
    fs(&mut p, s3, m);
    // Ana is the one resource the chain competes for. Off the chain:
    // - Ben's short task, needing nothing Ana has;
    // - Ana's own side task, sharing her with S2 (first-pass leveling, on the safe estimates,
    //   delays one of them) but finishing long before the chain's end;
    // - Ben's other side task the first pass delayed against Ben's other work.
    let ben = p.add_resource("Ben");
    let side = task(&mut p, "Side", 2, 3);
    fs(&mut p, s1, side);
    p.assign(side, p.resources[0].id, None, None).unwrap();
    let side2 = task(&mut p, "Side 2", 1, 2);
    fs(&mut p, side, side2);
    p.assign(side2, ben, None, None).unwrap();
    let clash = task(&mut p, "Clash", 3, 5);
    p.assign(clash, p.resources[0].id, None, None).unwrap();
    p.assign(clash, ben, None, None).unwrap();
    recalculate(&mut p);

    let r = p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let chain: Vec<TaskId> = r.critical_chain.clone();
    assert_eq!(chain, vec![s1, s2, s3, m], "the chain runs the S tasks to the finish: {:?}", chain);

    // The check the issue proposes: right after turning the mode on, Level All changes nothing.
    let before: Vec<(Minutes, Option<DateTime>, Option<DateTime>)> =
        p.tasks.iter().map(|t| (t.leveling_delay, t.sched.start, t.sched.finish)).collect();
    let finish_before = p.sched.finish;
    let report = level_resources(&mut p, &LevelingOptions::default());
    assert!(
        report.delayed.is_empty() && report.unresolved.is_empty(),
        "a second Level All should have nothing to do: {} delays {:?} {}",
        report.delayed.len(),
        report.delayed,
        report.unresolved.join(", ")
    );
    let after: Vec<(Minutes, Option<DateTime>, Option<DateTime>)> =
        p.tasks.iter().map(|t| (t.leveling_delay, t.sched.start, t.sched.finish)).collect();
    assert_eq!(after, before, "Level All right after enabling changed the schedule");
    assert_eq!(p.sched.finish, finish_before);
}
