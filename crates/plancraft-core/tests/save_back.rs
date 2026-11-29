#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Save Back to Project XML: writing a plan's changes into the Project XML file it is linked to,
//! keeping everything in the file PlanCraft does not read.

use std::sync::Arc;

use plancraft_core::mspdi::{self, save_back, update};
use plancraft_core::prelude::*;
use plancraft_core::sample::demo_project;

const PATH: &str = "/plans/Launch.xml";

/// The demo plan as Microsoft Project might hold it: with GUIDs, hyperlinks, custom WBS codes,
/// an enterprise custom field, a link to another project, timephased work, WBS masks and a
/// setting PlanCraft does not model, none of which PlanCraft reads.
fn project_file() -> String {
    let xml = mspdi::to_xml(&demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap())).0;
    let mut out = String::new();
    let mut n = 0;
    let mut rest = xml.as_str();
    // A GUID after every record's UID.
    while let Some(i) = rest.find("<UID>") {
        let Some(j) = rest[i..].find("</UID>") else { break };
        let end = i + j + "</UID>".len();
        out.push_str(&rest[..end]);
        n += 1;
        out.push_str(&format!("<GUID>guid-{n}</GUID>"));
        rest = &rest[end..];
    }
    out.push_str(rest);
    let mut xml = out
        .replace("<IgnoreResourceCalendar>", "<Hyperlink>Spec</Hyperlink><HyperlinkAddress>https://example.com/spec</HyperlinkAddress><IgnoreResourceCalendar>")
        .replace("<WBS>", "<WBS>A-")
        .replace("<WeekStartDay>1</WeekStartDay>", "<WeekStartDay>0</WeekStartDay>")
        .replace("<ExtendedAttributes>", "<WBSMasks><WBSMask><Level>1</Level><Mask>0</Mask><Length>0</Length></WBSMask></WBSMasks><ExtendedAttributes>")
        .replace(
            "</Assignment>",
            "<TimephasedData><Type>1</Type><UID>1</UID><Start>2026-10-19T08:00:00</Start><Finish>2026-10-20T08:00:00</Finish><Unit>2</Unit><Value>PT8H0M0S</Value></TimephasedData></Assignment>",
        );
    if !xml.contains("<WBSMasks>") {
        xml = xml
            .replace("<Calendars>", "<WBSMasks><WBSMask><Level>1</Level><Mask>0</Mask><Length>0</Length></WBSMask></WBSMasks><Calendars>");
    }
    // An enterprise field's value in every task, where the schema puts custom values (before
    // the baselines).
    let mut out = String::new();
    for (i, block) in xml.split("</Task>").enumerate() {
        if i > 0 {
            out.push_str("</Task>");
        }
        if block.contains("<Task>") {
            let ea = "<ExtendedAttribute><FieldID>205553999</FieldID><Value>Enterprise</Value></ExtendedAttribute>";
            match block.find("<Baseline>") {
                Some(b) => {
                    out.push_str(&block[..b]);
                    out.push_str(ea);
                    out.push_str(&block[b..]);
                }
                None => {
                    out.push_str(block);
                    out.push_str(ea);
                }
            }
        } else {
            out.push_str(block);
        }
    }
    // A link to a task in another project, on the launch milestone.
    let at = out.find("<Name>Product live</Name>").unwrap();
    let first_link = at + out[at..].find("<PredecessorLink>").unwrap();
    out.insert_str(
        first_link,
        "<PredecessorLink><PredecessorUID>9999</PredecessorUID><Type>1</Type><CrossProject>1</CrossProject><CrossProjectName>Other.mpp\\9</CrossProjectName></PredecessorLink>",
    );
    out
}

/// The plan imported from the file, linked to it.
fn imported(xml: &str) -> Project {
    let (mut p, _) = mspdi::from_xml(xml, "Launch").unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    p.project_xml = Some(Arc::new(update::link_for_import(&p, PATH)));
    p
}

fn id(p: &Project, name: &str) -> TaskId {
    p.tasks.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no task {name}")).id
}

/// The text of the record of `kind` (`Task`) whose `<Name>` is `name`.
fn record<'a>(xml: &'a str, kind: &str, name: &str) -> &'a str {
    let at = xml.find(&format!("<Name>{name}</Name>")).unwrap_or_else(|| panic!("no {kind} {name}"));
    let start = xml[..at].rfind(&format!("<{kind}>")).unwrap();
    let end = at + xml[at..].find(&format!("</{kind}>")).unwrap() + kind.len() + 3;
    &xml[start..end]
}

/// Saves back, checks the result reads back as the plan holds it, and links the plan to it.
fn save(p: &mut Project, xml: &str) -> String {
    let sb = save_back::prepare(p, PATH, xml.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
    assert!(sb.read_back.is_empty(), "read back differently: {:?}", sb.read_back);
    p.link_saved_back(&sb, PATH).unwrap();
    // Nothing to take in from the file as written.
    let (file, _) = mspdi::from_xml(&sb.xml, "Launch").unwrap();
    let u = update::prepare(p, file, PATH, Vec::new(), &[]).unwrap();
    let listed: Vec<String> = u.changes.iter().map(|c| format!("{} {:?}", c.label, c.what)).collect();
    assert!(listed.is_empty(), "listed after saving back: {listed:#?}");
    sb.xml
}

/// Each record's known elements in the schema's order (the order Project reads).
fn in_schema_order(xml: &str) {
    let task_order = [
        "UID",
        "GUID",
        "ID",
        "Name",
        "Active",
        "Manual",
        "Type",
        "WBS",
        "OutlineNumber",
        "OutlineLevel",
        "Priority",
        "Start",
        "Finish",
        "Duration",
        "PercentComplete",
        "ConstraintType",
        "Deadline",
        "Hyperlink",
        "IgnoreResourceCalendar",
        "Notes",
        "PredecessorLink",
        "ExtendedAttribute",
        "Baseline",
    ];
    for block in xml.split("<Task>").skip(1) {
        let block = &block[..block.find("</Task>").unwrap()];
        let mut last = 0;
        for (i, name) in task_order.iter().enumerate() {
            if let Some(at) = block.find(&format!("<{name}>")) {
                assert!(at >= last, "<{name}> is out of order in {block}");
                if i > 0 {
                    last = last.max(at);
                }
            }
        }
    }
}

#[test]
fn an_unchanged_plan_saves_back_the_file_as_it_was() {
    let xml = project_file();
    let mut p = imported(&xml);
    let out = save(&mut p, &xml);
    let sb = save_back::prepare(&p, PATH, out.as_bytes()).unwrap();
    assert!(sb.changes().is_empty(), "{:?}", sb.changes());
    for kept in [
        "<GUID>guid-",
        "<Hyperlink>Spec</Hyperlink>",
        "<WBS>A-",
        "<WeekStartDay>0</WeekStartDay>",
        "<WBSMasks>",
        "205553999",
        "<CrossProject>1</CrossProject>",
        "<TimephasedData>",
    ] {
        assert_eq!(out.matches(kept).count(), xml.matches(kept).count(), "{kept}");
    }
    // Each task record as it was.
    for t in &p.tasks {
        assert_eq!(record(&out, "Task", &t.name), record(&xml, "Task", &t.name), "{}", t.name);
    }
    in_schema_order(&out);
}

#[test]
fn only_what_the_plan_changed_is_rewritten() {
    let xml = project_file();
    let mut p = imported(&xml);
    let research = id(&p, "Market research");
    p.set_duration(research, 9 * 480, false).unwrap();
    p.tasks.iter_mut().find(|t| t.id == research).unwrap().name = "Market study".into();
    plancraft_core::schedule::recalculate(&mut p);
    let sb = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap();
    assert!(sb.changes().iter().any(|c| c.label == "Market research"), "{:?}", sb.changes().iter().map(|c| &c.label).collect::<Vec<_>>());
    let out = save(&mut p, &xml);
    let rec = record(&out, "Task", "Market study");
    assert!(rec.contains("<Duration>PT72H0M0S</Duration>"), "{rec}");
    // What PlanCraft does not read stays in the changed record.
    for kept in ["<GUID>guid-", "<Hyperlink>Spec</Hyperlink>", "<WBS>A-", "205553999"] {
        assert!(rec.contains(kept), "{kept} in {rec}");
    }
    // A task the plan did not change is as it was, byte for byte.
    assert_eq!(record(&out, "Task", "Define scope and goals"), record(&xml, "Task", "Define scope and goals"));
    // The cross-project link stays on the milestone (whose links PlanCraft rewrites).
    assert!(record(&out, "Task", "Product live").contains("<CrossProject>1</CrossProject>"));
    in_schema_order(&out);
}

#[test]
fn tasks_added_and_deleted_in_the_plan_are_added_and_deleted_in_the_file() {
    let xml = project_file();
    let mut p = imported(&xml);
    let event = id(&p, "Launch event");
    let at = p.task_index(id(&p, "Beta ready")).unwrap() + 1;
    p.add_task("Press kit", Some(at));
    p.delete_tasks(&[event]).unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    let out = save(&mut p, &xml);
    assert!(!out.contains("<Name>Launch event</Name>"));
    let rec = record(&out, "Task", "Press kit");
    let uid: i64 = rec[rec.find("<UID>").unwrap() + 5..rec.find("</UID>").unwrap()].parse().unwrap();
    let max_before = xml.split("<UID>").skip(1).filter_map(|s| s[..s.find("</UID>")?].parse::<i64>().ok()).max().unwrap();
    assert!(uid > 0 && uid <= max_before + 1, "a new unique id after the file's: {uid}");
    // Rows numbered again, in order.
    let ids: Vec<i64> =
        out.split("<Task>").skip(1).filter_map(|b| b.split("<ID>").nth(1).and_then(|s| s[..s.find("</ID>")?].parse().ok())).collect();
    assert_eq!(ids, (0..ids.len() as i64).collect::<Vec<_>>());
    in_schema_order(&out);
}

#[test]
fn tasks_the_plan_did_not_take_in_stay_in_the_file() {
    let xml = project_file();
    let mut p = imported(&xml);
    // Project adds a task; the plan leaves it out.
    let mut theirs = imported(&xml);
    theirs.add_task("Theirs only", None);
    let changed = mspdi::to_xml(&theirs).0;
    let (file, _) = mspdi::from_xml(&changed, "Launch").unwrap();
    let u = update::prepare(&p, file, PATH, Vec::new(), &[]).unwrap();
    p.apply_xml_update(&u, &Default::default()).unwrap();
    // Then the plan changes, and is saved back into that file.
    let research = id(&p, "Market research");
    p.set_duration(research, 7 * 480, false).unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    let out = save(&mut p, &changed);
    assert!(out.contains("<Name>Theirs only</Name>"), "left as it was");
    // And again: still there.
    p.set_duration(research, 8 * 480, false).unwrap();
    let again = save(&mut p, &out);
    assert!(again.contains("<Name>Theirs only</Name>"));
}

#[test]
fn a_file_changed_in_project_must_be_taken_in_first() {
    let xml = project_file();
    let p = imported(&xml);
    let changed = xml.replace("<Name>Market research</Name>", "<Name>Research</Name>");
    let e = save_back::prepare(&p, PATH, changed.as_bytes()).unwrap_err();
    assert!(e.update_first && e.message.contains("update from it first"), "{e}");
    let mut unlinked = p.clone();
    unlinked.project_xml = None;
    let e = save_back::prepare(&unlinked, PATH, xml.as_bytes()).unwrap_err();
    assert!(e.message.contains("isn't linked"), "{e}");
}

#[test]
fn custom_fields_keep_their_slots_and_new_ones_take_free_ones() {
    let start = plancraft_core::dates::ymd(2026, 10, 19).unwrap();
    let mut plan = Project::new("Fields", start);
    let t = plan.add_task("Work", None);
    let risk = plan.add_custom_field("Risk", CustomFieldKind::Text, &[]).unwrap();
    plan.set_custom_value(t, risk, Some(CustomValue::Text("High".into()))).unwrap();
    // In the file, Risk is Text5 (Project's numbering, not PlanCraft's).
    let text1 = mspdi::codes::field_id(mspdi::codes::Slot { kind: CustomFieldKind::Text, number: 1 }).unwrap();
    let text5 = mspdi::codes::field_id(mspdi::codes::Slot { kind: CustomFieldKind::Text, number: 5 }).unwrap();
    let xml = mspdi::to_xml(&plan)
        .0
        .replace(&format!("<FieldID>{text1}</FieldID>"), &format!("<FieldID>{text5}</FieldID>"))
        .replace("<FieldName>Text1</FieldName>", "<FieldName>Text5</FieldName>");
    let mut p = imported(&xml);
    let risk = p.custom_fields[0].id;
    p.custom_fields[0].name = "Danger".into();
    let owner = p.add_custom_field("Owner", CustomFieldKind::Text, &[]).unwrap();
    let t = id(&p, "Work");
    p.set_custom_value(t, owner, Some(CustomValue::Text("Dana".into()))).unwrap();
    let out = save(&mut p, &xml);
    assert!(out.contains(&format!("<FieldID>{text5}</FieldID>")) && out.contains("<Alias>Danger</Alias>"), "{out}");
    assert_eq!(out.matches(&format!("<FieldID>{text5}</FieldID>")).count(), 2, "the definition and the task's value");
    assert!(out.contains("<Alias>Owner</Alias>"));
    let (back, _) = mspdi::from_xml(&out, "x").unwrap();
    let names: Vec<&str> = back.custom_fields.iter().map(|f| f.name.as_str()).collect();
    assert!(names.contains(&"Danger") && names.contains(&"Owner"), "{names:?}");
    let _ = risk;
}

#[test]
fn writing_refuses_a_file_changed_since_it_was_read_and_links_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("Launch.xml");
    let xml = project_file();
    std::fs::write(&source, &xml).unwrap();
    let src = source.to_string_lossy().to_string();
    let (mut p, _) = mspdi::from_xml(&xml, "Launch").unwrap();
    p.project_xml = Some(Arc::new(update::link_for_import(&p, &src)));
    let research = id(&p, "Market research");
    p.set_duration(research, 4 * 480, false).unwrap();
    let sb = save_back::prepare_file(&p).unwrap();
    std::fs::write(&source, xml.replace("Spec", "Spec2")).unwrap();
    let e = save_back::write(&sb, &source).unwrap_err();
    assert!(e.message.contains("changed the file since"), "{e}");
    std::fs::write(&source, &xml).unwrap();
    let target = dir.path().join("Launch (updated).xml");
    save_back::write(&sb, &target).unwrap();
    p.link_saved_back(&sb, &target.to_string_lossy()).unwrap();
    assert_eq!(std::fs::read_to_string(&source).unwrap(), xml, "the source is untouched");
    let u = update::prepare_file(&p, &target, &[]).unwrap();
    assert!(u.linked && u.changes.is_empty());
}

#[test]
fn a_utf16_file_is_written_back_as_utf8() {
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\" standalone=\"yes\"?>\n{}",
        project_file().trim_start_matches(|c| c != '<').split_once("?>").map_or(project_file(), |(_, rest)| rest.to_string())
    );
    let mut bytes = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        bytes.extend(u.to_le_bytes());
    }
    let (mut p, _) = mspdi::from_bytes(&bytes, "Launch").unwrap();
    p.project_xml = Some(Arc::new(update::link_for_import(&p, PATH)));
    let research = id(&p, "Market research");
    p.set_duration(research, 4 * 480, false).unwrap();
    let sb = save_back::prepare(&p, PATH, &bytes).unwrap();
    assert!(sb.xml.contains("encoding=\"UTF-8\""), "{}", &sb.xml[..80]);
    assert!(mspdi::from_xml(&sb.xml, "x").is_ok());
}

#[test]
fn critical_chain_saves_back_and_its_fields_keep_their_slots() {
    use plancraft_core::ccpm::CcpmSettings;
    let xml = project_file();
    let mut p = imported(&xml);
    assert!(p.fill_chain_estimates(50) > 0);
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let buffers = p.tasks.iter().filter(|t| t.buffer.is_some()).count();
    assert!(buffers > 0);
    let out = save(&mut p, &xml);
    in_schema_order(&out);
    let (back, _) = mspdi::from_xml(&out, "Launch").unwrap();
    assert_eq!(back.ccpm.as_ref().map(|c| c.critical_chain.clone()), p.ccpm.as_ref().map(|c| c.critical_chain.clone()));
    assert_eq!(back.tasks.iter().filter(|t| t.buffer.is_some()).count(), buffers);
    let slot = |xml: &str| {
        let at = xml.find("<Alias>Focused Duration</Alias>").unwrap();
        let def = &xml[xml[..at].rfind("<ExtendedAttribute>").unwrap()..at];
        def[def.find("<FieldID>").unwrap()..def.find("</FieldID>").unwrap()].to_string()
    };
    // Written back again after a change: the same slots, defined once.
    let research = id(&p, "Market research");
    p.set_chain_estimates(research, Some(480), Some(4 * 480)).unwrap();
    let again = save(&mut p, &out);
    assert_eq!(again.matches("<Alias>Focused Duration</Alias>").count(), 1);
    assert_eq!(slot(&again), slot(&out));
    // Turned off: the buffers go from the file, and the values the plan no longer has.
    p.disable_critical_chain().unwrap();
    let off = save(&mut p, &again);
    let (back, _) = mspdi::from_xml(&off, "Launch").unwrap();
    assert!(back.ccpm.is_none() && back.tasks.iter().all(|t| t.buffer.is_none()));
    assert!(!off.contains("<Value>Project buffer</Value>"));
}

#[test]
fn critical_chain_saves_back_when_task_ids_and_unique_ids_differ() {
    use plancraft_core::ccpm::CcpmSettings;
    let xml = project_file();
    let mut p = imported(&xml);
    // Ids used up (deleted tasks), so a new task's id is not the unique id it gets in the file.
    for _ in 0..2 {
        let gone = p.add_task("Gone", None);
        p.delete_tasks(&[gone]).unwrap();
    }
    let live = id(&p, "Product live");
    let at = p.task_index(live).unwrap();
    let wrap = p.add_task("Wrap-up", Some(at));
    p.set_duration(wrap, 3 * 480, false).unwrap();
    let before_live: Vec<TaskId> = p.task(live).unwrap().predecessors.iter().filter_map(|d| d.predecessor.local()).collect();
    for pred in before_live {
        p.link(pred.into(), wrap, LinkType::FS, Lag::None).unwrap();
    }
    p.link(wrap.into(), live, LinkType::FS, Lag::None).unwrap();
    // A newer task above it takes the first new unique id.
    let prep = p.add_task("Prep", Some(0));
    p.link(prep.into(), wrap, LinkType::FS, Lag::None).unwrap();
    p.fill_chain_estimates(50);
    p.enable_critical_chain(CcpmSettings::default()).unwrap();
    let names =
        |q: &Project| -> Vec<String> { q.ccpm.as_ref().unwrap().critical_chain.iter().map(|t| q.task(*t).unwrap().name.clone()).collect() };
    assert!(names(&p).contains(&"Wrap-up".to_string()), "{:?}", names(&p));
    let out = save(&mut p, &xml);
    let rec = record(&out, "Task", "Wrap-up");
    let uid: u32 = rec[rec.find("<UID>").unwrap() + 5..rec.find("</UID>").unwrap()].parse().unwrap();
    assert_ne!(uid, wrap.0, "the case: its unique id in the file is not its id");
    let (back, _) = mspdi::from_xml(&out, "Launch").unwrap();
    assert_eq!(names(&back), names(&p));
    let kinds = |q: &Project| -> Vec<(String, plancraft_core::ccpm::BufferKind)> {
        q.tasks.iter().filter_map(|t| t.buffer.as_ref().map(|b| (t.name.clone(), b.kind))).collect()
    };
    assert_eq!(kinds(&back), kinds(&p));
}
