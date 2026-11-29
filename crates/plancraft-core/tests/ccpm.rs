#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Critical Chain mode: worked examples, contention, dangling chains, turning it off, undo and
//! files.

use plancraft_core::ccpm::{self, BufferKind, BufferMethod, CcpmSettings, buffer_size};
use plancraft_core::dates::prelude::*;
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

/// The plan as people see it: rows, durations, constraints, links, dates.
fn shape(p: &Project) -> Vec<String> {
    p.tasks
        .iter()
        .map(|t| {
            format!(
                "{:?} {} {} {:?} {:?} {:?} {:?} {:?}",
                t.id, t.name, t.duration, t.constraint, t.predecessors, t.leveling_delay, t.sched.start, t.sched.finish
            )
        })
        .chain(p.assignments.iter().map(|a| format!("{:?} {} {}", a.id, a.work, a.units)))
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
    let r = p.enable_critical_chain(CcpmSettings { method: BufferMethod::Percent, percent: 50, ..CcpmSettings::default() }).unwrap();
    // Half of 4 + 6 + 3 focused days = 6.5, rounded up to 7.
    assert_eq!(r.buffers.iter().find(|x| x.kind == BufferKind::Project).unwrap().size, 7 * DAY);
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
