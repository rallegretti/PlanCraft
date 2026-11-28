#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Update from Project XML: bringing what changed in a Project XML file into a plan.
//!
//! Edits made "in Project" are simulated by editing a copy of the plan and writing it out with
//! PlanCraft's own Project XML writer (which keeps every task's unique id, as Project does).

use std::collections::BTreeSet;

use plancraft_core::mspdi::{self, Kind, Origin, Update, What};
use plancraft_core::prelude::*;
use plancraft_core::sample::demo_project;

const PATH: &str = "/plans/Launch.xml";

fn demo() -> Project {
    demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap())
}

/// A plan as Project would hand it over: written out and read back.
fn through_xml(p: &Project) -> Project {
    let (xml, _) = mspdi::to_xml(p);
    mspdi::from_xml(&xml, "Launch").unwrap().0
}

/// The demo plan imported from a Project XML file, linked to it.
fn imported() -> Project {
    let mut p = through_xml(&demo());
    p.project_xml = Some(mspdi::update::link_for_import(&p, PATH));
    p
}

fn update(here: &Project, file: &Project) -> Update {
    mspdi::update::prepare(here, through_xml(file), PATH, Vec::new(), &[]).unwrap()
}

fn id(p: &Project, name: &str) -> TaskId {
    p.tasks.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no task {name}")).id
}

fn listed(u: &Update) -> Vec<String> {
    u.changes.iter().map(|c| format!("{:?} {} {:?} {:?} default {}", c.kind, c.label, c.what, c.origin, c.default)).collect()
}

/// Applies the changes ticked to start with (or `chosen`), as an edit would, and checks the
/// result is a valid plan.
fn apply(here: &mut Project, u: &Update, chosen: Option<BTreeSet<usize>>) -> mspdi::Applied {
    let done = here.apply_xml_update(u, &chosen.unwrap_or_else(|| u.defaults())).unwrap();
    assert!(plancraft_core::limits::check_edit(here).is_ok(), "the updated plan is in range");
    plancraft_core::schedule::recalculate(here);
    done
}

fn field(u: &Update, label: &str, name: &str) -> Option<mspdi::Change> {
    u.changes.iter().find(|c| c.label == label && c.what == What::Field { field: name.into() }).cloned()
}

#[test]
fn an_unchanged_file_changes_nothing() {
    let here = imported();
    let u = update(&here, &here);
    assert!(u.linked);
    assert!(u.changes.is_empty(), "{:#?}", listed(&u));
}

#[test]
fn a_plan_made_in_plancraft_matches_its_own_export() {
    let here = demo();
    let u = update(&here, &demo());
    assert!(!u.linked);
    assert!(u.changes.is_empty(), "{:#?}", listed(&u));
    assert!(u.new_in_file.is_empty() && u.unmatched_here.is_empty());
}

#[test]
fn changes_made_in_the_file_come_in_and_are_not_offered_again() {
    let mut here = imported();
    let mut file = here.clone();
    let research = id(&file, "Market research");
    let event = id(&file, "Launch event");
    let testing = id(&file, "Integration testing");
    file.set_duration(research, 10 * 480, false).unwrap();
    file.tasks.iter_mut().find(|t| t.id == testing).unwrap().name = "System testing".into();
    let at = file.task_index(testing).unwrap() + 1;
    let qa = file.add_task("QA sign-off", Some(at));
    file.delete_tasks(&[event]).unwrap();

    let u = update(&here, &file);
    let duration = field(&u, "Market research", "duration").expect("the duration change is listed");
    assert_eq!((duration.origin, duration.default), (Origin::File, true));
    assert!(field(&u, "System testing", "name").is_some_and(|c| c.origin == Origin::File), "{:#?}", listed(&u));
    assert!(u.changes.iter().any(|c| c.what == What::Added && c.label == "QA sign-off" && c.default));
    assert!(u.changes.iter().any(|c| c.what == What::Removed && c.label == "Launch event" && c.origin == Origin::File && c.default));
    assert!(u.changes.iter().all(|c| c.origin == Origin::File), "{:#?}", listed(&u));

    let done = apply(&mut here, &u, None);
    assert!(done.added == 1 && done.removed >= 1 && done.changed >= 2, "{done:?}");
    assert_eq!(here.task(research).unwrap().duration, 10 * 480);
    assert_eq!(here.task(testing).unwrap().name, "System testing");
    assert!(here.task(event).is_none());
    let qa_here = id(&here, "QA sign-off");
    assert_eq!(here.task_index(qa_here), here.task_index(testing).map(|i| i + 1), "placed after the task it follows in the file");
    let _ = qa;

    let again = update(&here, &file);
    assert!(again.changes.is_empty(), "{:#?}", listed(&again));
}

#[test]
fn a_value_changed_on_both_sides_is_left_to_the_person() {
    let mut here = imported();
    let mut file = here.clone();
    let (research, design, scope) = (id(&here, "Market research"), id(&here, "Visual design"), id(&here, "Define scope and goals"));
    here.set_duration(research, 3 * 480, false).unwrap();
    here.tasks.iter_mut().find(|t| t.id == design).unwrap().notes = "Ours".into();
    file.set_duration(research, 7 * 480, false).unwrap();
    file.tasks.iter_mut().find(|t| t.id == scope).unwrap().name = "Scope".into();

    let u = update(&here, &file);
    let both = field(&u, "Market research", "duration").unwrap();
    assert_eq!((both.origin, both.default), (Origin::Both, false));
    assert!(field(&u, "Scope", "name").is_some_and(|c| c.origin == Origin::File && c.default));
    assert!(field(&u, "Visual design", "notes").is_none(), "changed only here: kept, not listed");

    apply(&mut here, &u, None);
    assert_eq!(here.task(research).unwrap().duration, 3 * 480, "PlanCraft's value stays unless picked");
    assert_eq!(here.task(design).unwrap().notes, "Ours");
    assert_eq!(here.task(scope).unwrap().name, "Scope");
    assert!(update(&here, &file).changes.is_empty(), "settled once");

    // The file changes it again: both sides differ from what the file last held.
    file.set_duration(research, 8 * 480, false).unwrap();
    let u = update(&here, &file);
    assert_eq!(field(&u, "Market research", "duration").map(|c| c.origin), Some(Origin::Both));
    let pick: BTreeSet<usize> = u.changes.iter().map(|c| c.index).collect();
    apply(&mut here, &u, Some(pick));
    assert_eq!(here.task(research).unwrap().duration, 8 * 480, "the file's value, when picked");
}

#[test]
fn tasks_added_here_stay_and_tasks_removed_here_stay_removed() {
    let mut here = imported();
    let mut file = here.clone();
    let event = id(&here, "Launch event");
    here.add_task("Only here", None);
    here.delete_tasks(&[event]).unwrap();
    let u = update(&here, &file);
    assert!(u.changes.is_empty(), "{:#?}", listed(&u));

    // Changed in the file since: offered back, unticked.
    file.set_duration(event, 3 * 480, false).unwrap();
    let u = update(&here, &file);
    let back = u.changes.iter().find(|c| c.label == "Launch event").unwrap();
    assert_eq!((&back.what, back.origin, back.default), (&What::Added, Origin::Both, false));
}

#[test]
fn the_outline_follows_the_file() {
    let mut here = imported();
    let mut file = here.clone();
    let event = id(&file, "Launch event");
    let research = id(&file, "Market research");
    file.move_tasks_before(&[event], Some(research)).unwrap();
    let u = update(&here, &file);
    let outline = u.changes.iter().find(|c| matches!(c.what, What::Outline { .. })).expect("the outline change is listed");
    assert_eq!((outline.origin, outline.default), (Origin::File, true));
    apply(&mut here, &u, None);
    let order = |p: &Project| p.tasks.iter().map(|t| (t.id, t.outline_level)).collect::<Vec<_>>();
    assert_eq!(order(&here), order(&through_xml(&file)));
    assert!(update(&here, &file).changes.is_empty());
}

#[test]
fn a_new_task_left_out_is_not_offered_again() {
    let mut here = imported();
    let mut file = here.clone();
    file.add_task("Not wanted", None);
    let u = update(&here, &file);
    assert_eq!(u.changes.len(), 1, "{:#?}", listed(&u));
    apply(&mut here, &u, Some(BTreeSet::new()));
    assert!(here.tasks.iter().all(|t| t.name != "Not wanted"));
    assert!(update(&here, &file).changes.is_empty());
}

#[test]
fn a_file_the_plan_is_not_linked_to_is_matched_by_name() {
    let mut file = Project::new("Other", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let design = file.add_task("Design", None);
    file.add_task("Build", None);
    file.add_task("Extra", None);
    file.set_duration(design, 4 * 480, false).unwrap();
    let mut here = Project::new("Mine", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    here.add_task("Local", None);
    here.add_task("Build", None);
    let design_here = here.add_task("Design", None);
    let u = update(&here, &file);
    assert!(!u.linked);
    assert!(u.changes.iter().all(|c| c.origin == Origin::Unknown), "{:#?}", listed(&u));
    assert!(u.changes.iter().any(|c| c.what == What::Added && c.label == "Extra" && c.default));
    assert!(u.changes.iter().any(|c| c.what == What::Removed && c.label == "Local" && !c.default), "not removed unless ticked");
    assert!(field(&u, "Design", "duration").is_some_and(|c| c.default));

    apply(&mut here, &u, None);
    assert_eq!(here.task(design_here).unwrap().duration, 4 * 480);
    assert!(here.tasks.iter().any(|t| t.name == "Local"));
    assert_eq!(here.project_xml.as_ref().map(|l| l.file.as_str()), Some(PATH), "linked to the file now");
    let again = update(&here, &file);
    assert!(again.linked);
    assert!(again.changes.is_empty(), "{:#?}", listed(&again));
}

#[test]
fn tasks_can_be_paired_by_hand() {
    let mut file = Project::new("Other", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let theirs = file.add_task("Back-end services", None);
    let mut here = Project::new("Mine", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    here.add_task("Spacer", None);
    let ours = here.add_task("Backend", None);
    let u = update(&here, &file);
    assert!(u.new_in_file.iter().any(|t| t.name == "Back-end services"));
    assert!(u.unmatched_here.iter().any(|t| t.id == ours.0));
    let file_id = u.new_in_file.iter().find(|t| t.name == "Back-end services").unwrap().id;
    assert_eq!(file_id, theirs.0);
    let paired = mspdi::update::prepare(&here, through_xml(&file), PATH, Vec::new(), &[(file_id, Some(ours.0))]).unwrap();
    assert!(field(&paired, "Back-end services", "name").is_some(), "{:#?}", listed(&paired));
    assert!(paired.changes.iter().all(|c| c.what != What::Added));
    apply(&mut here, &paired, None);
    assert_eq!(here.task(ours).unwrap().name, "Back-end services");
}

#[test]
fn resources_assignments_and_custom_fields_come_in() {
    let mut here = imported();
    let mut file = here.clone();
    let backend = id(&file, "Backend services");
    let dana = file.add_resource("Dana");
    file.assign(backend, dana, Some(0.5), None).unwrap();
    let owner = file.add_custom_field("Owner", CustomFieldKind::Text, &[]).unwrap();
    file.set_custom_value(backend, owner, Some(CustomValue::Text("Dana".into()))).unwrap();

    let u = update(&here, &file);
    for (kind, label) in [(Kind::Resource, "Dana"), (Kind::CustomField, "Owner"), (Kind::Assignment, "Dana on Backend services")] {
        assert!(u.changes.iter().any(|c| c.kind == kind && c.what == What::Added && c.label == label), "{label}: {:#?}", listed(&u));
    }
    apply(&mut here, &u, None);
    let dana = here.resources.iter().find(|r| r.name == "Dana").unwrap().id;
    assert!(here.assignments.iter().any(|a| a.task == backend && a.resource == dana && (a.units - 0.5).abs() < 1e-9));
    let owner = here.custom_fields.iter().find(|f| f.name == "Owner").unwrap().id;
    assert_eq!(here.task(backend).unwrap().custom.get(&owner), Some(&CustomValue::Text("Dana".into())));
    assert!(update(&here, &file).changes.is_empty(), "{:#?}", listed(&update(&here, &file)));
}

#[test]
fn a_link_read_from_a_file_is_kept_in_bounds() {
    let mut p = imported();
    let link = p.project_xml.as_mut().unwrap();
    link.items.insert("x".repeat(10_000), mspdi::LinkItem::default());
    link.file = "y".repeat(100_000);
    let notes = plancraft_core::limits::sanitize(&mut p);
    assert!(!notes.is_empty());
    let link = p.project_xml.as_ref().unwrap();
    assert!(link.items.keys().all(|k| k.len() <= mspdi::update::MAX_LINK_KEY));
    assert!(link.file.chars().count() <= mspdi::update::MAX_LINK_PATH);
}
