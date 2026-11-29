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
    p.project_xml = Some(std::sync::Arc::new(mspdi::update::link_for_import(&p, PATH)));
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
    assert!(field(&u, "Integration testing", "name").is_some_and(|c| c.origin == Origin::File), "{:#?}", listed(&u));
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
    assert!(
        field(&u, "Define scope and goals", "name").is_some_and(|c| c.origin == Origin::File && c.default),
        "labelled with this plan's name"
    );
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
    let paired = mspdi::update::prepare(&here, through_xml(&file), PATH, Vec::new(), &[(file_id, ours.0)]).unwrap();
    assert!(field(&paired, "Backend", "name").is_some(), "{:#?}", listed(&paired));
    assert_eq!(paired.paired.len(), 1);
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
    let link = std::sync::Arc::make_mut(p.project_xml.as_mut().unwrap());
    link.items.insert("x".repeat(10_000), "00000001".into());
    link.items.insert("task:1".into(), "not hex at all".into());
    link.fields.push("z".repeat(1_000));
    link.order.push_str("123");
    link.file = "y".repeat(100_000);
    let notes = plancraft_core::limits::sanitize(&mut p);
    assert!(!notes.is_empty());
    let link = p.project_xml.as_ref().unwrap();
    assert!(link.items.keys().all(|k| k.len() <= mspdi::update::MAX_LINK_KEY));
    assert!(link.file.chars().count() <= mspdi::update::MAX_LINK_PATH);
    assert!(link.in_bounds());
    assert!(plancraft_core::limits::sanitize(&mut p).is_empty(), "settled once");
}

/// Review: a task, resource and assignment added in PlanCraft and exported to the linked file
/// (export does not refresh the link) came back as new items, and were duplicated.
#[test]
fn items_added_here_and_exported_are_not_duplicated() {
    let mut here = imported();
    let backend = id(&here, "Backend services");
    let mine = here.add_task("Mine", None);
    let zed = here.add_resource("Zed");
    here.assign(mine, zed, None, None).unwrap();
    here.set_duration(backend, 9 * 480, false).unwrap();
    // Exported, then saved again by Project with one change.
    let mut file = here.clone();
    file.tasks.iter_mut().find(|t| t.id == mine).unwrap().notes = "From Project".into();
    let u = update(&here, &file);
    assert!(u.changes.iter().all(|c| c.what != What::Added), "{:#?}", listed(&u));
    assert!(field(&u, "Mine", "notes").is_some(), "{:#?}", listed(&u));
    apply(&mut here, &u, None);
    assert_eq!(here.tasks.iter().filter(|t| t.name == "Mine").count(), 1);
    assert_eq!(here.resources.iter().filter(|r| r.name == "Zed").count(), 1);
    assert!(update(&here, &file).changes.is_empty());
}

/// Review: renaming a calendar or a custom field here, then updating from an unchanged file,
/// lost the task's calendar and every value of the field.
#[test]
fn calendars_and_fields_renamed_here_keep_their_values() {
    let start = plancraft_core::dates::ymd(2026, 10, 19).unwrap();
    let mut plan = Project::new("Fields", start);
    let t = plan.add_task("Work", None);
    let risk = plan.add_custom_field("Risk", CustomFieldKind::Text, &[]).unwrap();
    plan.set_custom_value(t, risk, Some(CustomValue::Text("High".into()))).unwrap();
    let nights = plan.calendars.iter().find(|c| c.name.to_lowercase().contains("night")).unwrap().id;
    plan.tasks.iter_mut().find(|x| x.id == t).unwrap().calendar = Some(nights);
    let mut here = through_xml(&plan);
    here.project_xml = Some(std::sync::Arc::new(mspdi::update::link_for_import(&here, PATH)));
    let file = here.clone();
    let t = id(&here, "Work");
    for f in &mut here.custom_fields {
        f.name = "Danger".into();
    }
    let cal = here.task(t).unwrap().calendar.unwrap();
    here.calendars.iter_mut().find(|c| c.id == cal).unwrap().name = "Late shift".into();
    let u = update(&here, &file);
    assert!(u.changes.is_empty(), "{:#?}", listed(&u));
    apply(&mut here, &u, None);
    assert_eq!(here.task(t).unwrap().calendar, Some(cal));
    let danger = here.custom_fields.iter().find(|f| f.name == "Danger").unwrap().id;
    assert_eq!(here.task(t).unwrap().custom.get(&danger), Some(&CustomValue::Text("High".into())));
}

/// Review: taking the file's predecessors dropped links to other projects' tasks, and logged
/// time was counted twice once the file's actual work was taken.
#[test]
fn what_the_file_cannot_carry_is_kept() {
    let mut here = imported();
    let (design, research) = (id(&here, "Visual design"), id(&here, "Market research"));
    let other = uuid::Uuid::new_v4();
    let external = TaskRef::External { project: other, task: TaskId(7) };
    here.external_projects.push(plancraft_core::model::ExternalProject {
        id: other,
        name: "Other".into(),
        path: "other.plancraft".into(),
        tasks: Vec::new(),
        last_sync: None,
    });
    here.tasks.iter_mut().find(|t| t.id == design).unwrap().predecessors.push(Dependency {
        predecessor: external,
        kind: LinkType::FS,
        lag: Lag::None,
    });
    let mut file = here.clone();
    file.link(TaskRef::Local(research), design, LinkType::FS, Lag::None).unwrap();
    let u = update(&here, &file);
    assert!(field(&u, "Visual design", "predecessors").is_some_and(|c| c.default), "{:#?}", listed(&u));
    apply(&mut here, &u, None);
    let preds = &here.task(design).unwrap().predecessors;
    assert!(preds.iter().any(|d| d.predecessor == external), "the link to the other project stays");
    assert!(preds.iter().any(|d| d.predecessor == TaskRef::Local(research)), "the file's new link comes in");
}

/// Review: every update gave fresh ids to items the plan did not take in, so ids ran out.
#[test]
fn updating_again_uses_no_more_ids() {
    let mut here = imported();
    let file = here.clone();
    for name in ["Launch event", "Beta ready", "Visual design"] {
        let t = id(&here, name);
        here.delete_tasks(&[t]).unwrap();
    }
    let u = update(&here, &file);
    apply(&mut here, &u, None);
    let after_first = here.ids.clone();
    for _ in 0..3 {
        let u = update(&here, &file);
        apply(&mut here, &u, None);
    }
    assert_eq!(here.ids, after_first);
}

/// Review: a deep outline of long names built one path text per task (gigabytes for a file of a
/// few megabytes). Paths are numbered now.
#[test]
fn deep_outlines_with_long_names_match_without_much_memory() {
    let start = plancraft_core::dates::ymd(2026, 10, 19).unwrap();
    let mut file = Project::new("Deep", start);
    for level in 1..=100u16 {
        let t = file.add_task(format!("{level:03} {}", "x".repeat(990)), None);
        file.task_mut(t).unwrap().outline_level = level;
    }
    for i in 0..300 {
        let t = file.add_task(format!("Leaf {i}"), None);
        file.task_mut(t).unwrap().outline_level = 100;
    }
    let here = Project::new("Empty", start);
    let u = mspdi::update::prepare(&here, through_xml(&file), PATH, Vec::new(), &[]).unwrap();
    assert_eq!(u.changes.iter().filter(|c| c.what == What::Added).count(), 400);
}

/// Review: a file moved or renamed since (an attachment saved elsewhere) was not recognised,
/// so every value it differs in was ticked over this plan's own changes.
#[test]
fn the_same_plan_at_another_path_counts_as_linked() {
    let mut here = imported();
    let mut file = here.clone();
    let research = id(&here, "Market research");
    here.set_duration(research, 2 * 480, false).unwrap();
    file.tasks.iter_mut().find(|t| t.name == "Plan approved").unwrap().notes = "Signed".into();
    let u = mspdi::update::prepare(&here, through_xml(&file), "/elsewhere/Launch (2).xml", Vec::new(), &[]).unwrap();
    assert!(u.linked);
    assert_eq!(u.linked_to.as_deref(), Some(PATH));
    assert!(field(&u, "Market research", "duration").is_none(), "changed only here: kept");
    assert!(field(&u, "Plan approved", "notes").is_some_and(|c| c.origin == Origin::File));
    // Another plan entirely is not taken for it.
    let other = Project::new("Other", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let u = mspdi::update::prepare(&here, through_xml(&other), "/elsewhere/Other.xml", Vec::new(), &[]).unwrap();
    assert!(!u.linked);
    assert_eq!(u.linked_to.as_deref(), Some(PATH));
}

/// Changes keep their key however often the update is worked out, so a choice survives new
/// tasks being added meanwhile; an update worked out before the plan changed is refused.
#[test]
fn changes_keep_their_keys_and_stale_updates_are_refused() {
    let mut here = imported();
    let mut file = here.clone();
    file.add_task("QA", None);
    file.add_task("Docs", None);
    let u = update(&here, &file);
    let keys: Vec<String> = u.changes.iter().map(|c| c.key.clone()).collect();
    here.add_task("Meanwhile", None);
    assert!(here.apply_xml_update(&u, &u.defaults()).is_err(), "worked out before the plan changed");
    let again = update(&here, &file);
    assert_eq!(again.changes.iter().map(|c| c.key.clone()).collect::<Vec<_>>(), keys);
    assert_ne!(again.token(), String::new());
    assert_eq!(again.token(), update(&here, &file).token());
}

#[test]
fn critical_chain_records_stay_through_an_update() {
    use plancraft_core::ccpm::CcpmSettings;
    let mut here = imported();
    here.fill_chain_estimates(50);
    here.enable_critical_chain(CcpmSettings::default()).unwrap();
    here.track_buffers(plancraft_core::dates::ymd(2026, 10, 20).unwrap()).unwrap();
    assert!(!here.ccpm.as_ref().unwrap().history.is_empty());
    // The file as Project hands it back, with a new focused estimate typed there.
    let mut file = here.clone();
    let research = id(&file, "Market research");
    let safe = file.task(research).unwrap().safe_duration;
    file.set_chain_estimates(research, Some(480), safe).unwrap();
    let u = update(&here, &file);
    let listed = listed(&u);
    assert!(listed.iter().all(|c| !c.contains("buffer") && !c.contains("ccpm")), "{listed:#?}");
    assert!(field(&u, "Market research", "focused_duration").is_some(), "{listed:#?}");
    let history = here.ccpm.as_ref().unwrap().history.clone();
    apply(&mut here, &u, None);
    assert_eq!(here.task(research).unwrap().focused_duration, Some(480));
    assert_eq!(here.ccpm.as_ref().unwrap().history, history, "the plan keeps its own records");
    assert!(here.tasks.iter().filter_map(|t| t.buffer.as_ref()).all(|b| !b.chain.is_empty()));
    assert!(!u.notes.iter().any(|n| n.contains("Critical Chain")), "{:?}", u.notes);

    // A buffer's kind changed in the file: kept here, and said.
    let mut file = here.clone();
    let b = file.tasks.iter_mut().find(|t| t.buffer.is_some()).unwrap();
    b.buffer.as_mut().unwrap().kind = plancraft_core::ccpm::BufferKind::Milestone;
    let u = update(&here, &file);
    assert!(u.notes.iter().any(|n| n.contains("Critical Chain")), "{:?}", u.notes);
}
