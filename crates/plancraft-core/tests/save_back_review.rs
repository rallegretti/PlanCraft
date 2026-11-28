#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Save Back to Project XML: regressions from the review (each was a confirmed bug).
use std::sync::Arc;

use plancraft_core::mspdi::{self, save_back, update};
use plancraft_core::prelude::*;

const PATH: &str = "/plans/x.xml";

fn start() -> Date {
    plancraft_core::dates::ymd(2026, 10, 19).unwrap()
}

fn imported(xml: &str) -> Project {
    let (mut p, _) = mspdi::from_xml(xml, "X").unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    p.project_xml = Some(Arc::new(update::link_for_import(&p, PATH)));
    p
}

fn id(p: &Project, name: &str) -> TaskId {
    p.tasks.iter().find(|t| t.name == name).unwrap().id
}

fn record<'a>(xml: &'a str, kind: &str, name: &str) -> &'a str {
    let at = xml.find(&format!("<Name>{name}</Name>")).unwrap_or_else(|| panic!("no {name}"));
    let start = xml[..at].rfind(&format!("<{kind}>")).unwrap();
    let end = at + xml[at..].find(&format!("</{kind}>")).unwrap() + kind.len() + 3;
    &xml[start..end]
}

#[test]
fn outline_number_1_10_vs_1_1() {
    let mut plan = Project::new("X", start());
    let s = plan.add_task("S", None);
    let mut kids = vec![];
    for i in 1..=10 {
        let c = plan.add_task(format!("C{i}"), None);
        kids.push(c);
    }
    let _ = s;
    for t in plan.tasks.iter_mut().skip(1) {
        t.outline_level = 2;
    }
    plancraft_core::schedule::recalculate(&mut plan);
    let xml = mspdi::to_xml(&plan).0;
    let mut p = imported(&xml);
    // Move C10 to be the first child.
    let c10 = id(&p, "C10");
    let c1 = id(&p, "C1");
    p.move_tasks_before(&[c10], Some(c1)).unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    let sb = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap();
    println!("read_back {:?}", sb.read_back);
    let rec = record(&sb.xml, "Task", "C10");
    println!("C10: {rec}");
    let rec9 = record(&sb.xml, "Task", "C9");
    println!("C9: {rec9}");
    assert!(rec.contains("<OutlineNumber>1.1</OutlineNumber>"), "C10 kept a stale outline number");
}

#[test]
fn uid0_task_at_level1() {
    // A file without a project summary task, whose first task has UID 0 (outline level 1).
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Name>X</Name>
  <StartDate>2026-10-19T08:00:00</StartDate>
  <Calendars><Calendar><UID>1</UID><Name>Standard</Name><IsBaseCalendar>1</IsBaseCalendar></Calendar></Calendars>
  <Tasks>
    <Task><UID>0</UID><ID>1</ID><Name>Zero</Name><OutlineNumber>1</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration></Task>
    <Task><UID>1</UID><ID>2</ID><Name>One</Name><OutlineNumber>2</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration></Task>
  </Tasks>
</Project>"#;
    let mut p = imported(xml);
    let one = id(&p, "One");
    p.set_duration(one, 960, false).unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    // The importer gave task Zero an id of its own: the file can't be matched safely.
    let e = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap_err();
    assert!(e.message.contains("unique ID"), "{e}");
}

#[test]
fn duplicate_uids() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Name>X</Name>
  <StartDate>2026-10-19T08:00:00</StartDate>
  <Calendars><Calendar><UID>1</UID><Name>Standard</Name><IsBaseCalendar>1</IsBaseCalendar></Calendar></Calendars>
  <Tasks>
    <Task><UID>0</UID><ID>0</ID><Name>X</Name><OutlineLevel>0</OutlineLevel></Task>
    <Task><UID>1</UID><ID>1</ID><Name>First</Name><OutlineNumber>1</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration><Hyperlink>first-only</Hyperlink></Task>
    <Task><UID>1</UID><ID>2</ID><Name>Second</Name><OutlineNumber>2</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration><Hyperlink>second-only</Hyperlink></Task>
  </Tasks>
</Project>"#;
    let mut p = imported(xml);
    let first = id(&p, "First");
    p.set_duration(first, 960, false).unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    let e = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap_err();
    assert!(e.message.contains("unique ID"), "{e}");
}

#[test]
fn named_resource_uid0() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Name>X</Name>
  <StartDate>2026-10-19T08:00:00</StartDate>
  <Calendars><Calendar><UID>1</UID><Name>Standard</Name><IsBaseCalendar>1</IsBaseCalendar></Calendar></Calendars>
  <Tasks>
    <Task><UID>0</UID><ID>0</ID><Name>X</Name><OutlineLevel>0</OutlineLevel></Task>
    <Task><UID>1</UID><ID>1</ID><Name>A</Name><OutlineNumber>1</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration></Task>
  </Tasks>
  <Resources>
    <Resource><UID>0</UID><ID>0</ID><Name>Zed</Name><Type>1</Type></Resource>
  </Resources>
  <Assignments>
    <Assignment><UID>1</UID><TaskUID>1</TaskUID><ResourceUID>0</ResourceUID><Units>1</Units><Work>PT8H0M0S</Work></Assignment>
  </Assignments>
</Project>"#;
    let mut p = imported(xml);
    println!("resources {:?}", p.resources.iter().map(|r| (r.id, &r.name)).collect::<Vec<_>>());
    let a = id(&p, "A");
    p.tasks.iter_mut().find(|t| t.id == a).unwrap().name = "A2".into();
    let r = p.resources[0].id;
    p.resources.iter_mut().find(|x| x.id == r).unwrap().name = "Zed2".into();
    plancraft_core::schedule::recalculate(&mut p);
    let e = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap_err();
    assert!(e.message.contains("unique ID"), "{e}");
}

#[test]
fn declined_predecessor_link_dropped() {
    let mut plan = Project::new("X", start());
    let a = plan.add_task("A", None);
    let b = plan.add_task("B", None);
    plan.set_duration(a, 480, false).unwrap();
    plan.set_duration(b, 480, false).unwrap();
    plancraft_core::schedule::recalculate(&mut plan);
    let xml0 = mspdi::to_xml(&plan).0;
    let mut p = imported(&xml0);
    // Project adds task N and links B after N; the plan declines N (applies nothing).
    let mut theirs = imported(&xml0);
    let n = theirs.add_task("N", Some(0));
    let tb = id(&theirs, "B");
    theirs.link(TaskRef::Local(n), tb, LinkType::FS, Lag::None).unwrap();
    plancraft_core::schedule::recalculate(&mut theirs);
    let changed = mspdi::to_xml(&theirs).0;
    let (file, _) = mspdi::from_xml(&changed, "X").unwrap();
    let u = update::prepare(&p, file, PATH, Vec::new(), &[]).unwrap();
    println!("changes: {:?}", u.changes.iter().map(|c| format!("{} {:?}", c.label, c.what)).collect::<Vec<_>>());
    // Decline everything: apply with nothing chosen.
    p.apply_xml_update(&u, &Default::default()).unwrap();
    println!("plan tasks {:?}", p.tasks.iter().map(|t| (&t.name, t.predecessors.len())).collect::<Vec<_>>());
    // The plan renames B.
    let pb = id(&p, "B");
    p.tasks.iter_mut().find(|t| t.id == pb).unwrap().notes = "edited".into();
    plancraft_core::schedule::recalculate(&mut p);
    let sb = save_back::prepare(&p, PATH, changed.as_bytes()).unwrap();
    println!("read_back {:?}", sb.read_back);
    println!("diff {:?}", sb.changes().iter().map(|c| format!("{} {:?}", c.label, c.what)).collect::<Vec<_>>());
    let before = record(&changed, "Task", "B");
    let after = record(&sb.xml, "Task", "B");
    println!("before {before}\nafter {after}");
    assert_eq!(before.matches("<PredecessorLink>").count(), after.matches("<PredecessorLink>").count(), "link to declined N lost");
}

#[test]
fn baseline_details_lost_on_changed_task() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Name>X</Name>
  <StartDate>2026-10-19T08:00:00</StartDate>
  <Calendars><Calendar><UID>1</UID><Name>Standard</Name><IsBaseCalendar>1</IsBaseCalendar></Calendar></Calendars>
  <Tasks>
    <Task><UID>0</UID><ID>0</ID><Name>X</Name><OutlineLevel>0</OutlineLevel></Task>
    <Task><UID>1</UID><ID>1</ID><Name>A</Name><OutlineNumber>1</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration>
      <Baseline><Number>0</Number><Start>2026-10-19T08:00:00</Start><Finish>2026-10-19T17:00:00</Finish><Duration>PT8H0M0S</Duration><Work>PT0H0M0S</Work><Cost>0</Cost><BCWS>123</BCWS><FixedCost>55</FixedCost></Baseline>
      <Baseline><Number>3</Number><Cost>777</Cost><Work>PT16H0M0S</Work></Baseline>
    </Task>
  </Tasks>
</Project>"#;
    let mut p = imported(xml);
    let a = id(&p, "A");
    p.tasks.iter_mut().find(|t| t.id == a).unwrap().notes = "n".into();
    let sb = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap();
    let rec = record(&sb.xml, "Task", "A");
    println!("{rec}");
    println!("read_back {:?}", sb.read_back);
    assert!(rec.contains("<BCWS>123</BCWS>"), "baseline BCWS lost");
    assert!(rec.contains("<Cost>777</Cost>"), "baseline 3 (cost only) lost");
}

#[test]
fn orphan_resource_calendars_accumulate() {
    // A resource pointing at the base calendar directly (as some tools write).
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Name>X</Name>
  <StartDate>2026-10-19T08:00:00</StartDate>
  <Calendars><Calendar><UID>1</UID><Name>Standard</Name><IsBaseCalendar>1</IsBaseCalendar></Calendar></Calendars>
  <Tasks>
    <Task><UID>0</UID><ID>0</ID><Name>X</Name><OutlineLevel>0</OutlineLevel></Task>
    <Task><UID>1</UID><ID>1</ID><Name>A</Name><OutlineNumber>1</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration></Task>
  </Tasks>
  <Resources>
    <Resource><UID>1</UID><ID>1</ID><Name>Ann</Name><Type>1</Type><CalendarUID>1</CalendarUID></Resource>
    <Resource><UID>2</UID><ID>2</ID><Name>Bob</Name><Type>1</Type></Resource>
  </Resources>
</Project>"#;
    let mut p = imported(xml);
    let a = id(&p, "A");
    p.tasks.iter_mut().find(|t| t.id == a).unwrap().notes = "n".into();
    let sb = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap();
    println!("read_back {:?}", sb.read_back);
    let n1 = sb.xml.matches("<Calendar>").count();
    p.link_saved_back(&sb, PATH).unwrap();
    p.tasks.iter_mut().find(|t| t.id == a).unwrap().notes = "n2".into();
    let sb2 = save_back::prepare(&p, PATH, sb.xml.as_bytes()).unwrap();
    let n2 = sb2.xml.matches("<Calendar>").count();
    assert_eq!((n1, n2), (1, 1), "calendars added for unchanged resources");
}

#[test]
fn values_without_definition_slot_collision() {
    let text1 = mspdi::codes::field_id(mspdi::codes::Slot { kind: CustomFieldKind::Text, number: 1 }).unwrap();
    let text2 = mspdi::codes::field_id(mspdi::codes::Slot { kind: CustomFieldKind::Text, number: 2 }).unwrap();
    // Text2 values with no definition; the plan adds a field "Owner".
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Name>X</Name>
  <StartDate>2026-10-19T08:00:00</StartDate>
  <Calendars><Calendar><UID>1</UID><Name>Standard</Name><IsBaseCalendar>1</IsBaseCalendar></Calendar></Calendars>
  <Tasks>
    <Task><UID>0</UID><ID>0</ID><Name>X</Name><OutlineLevel>0</OutlineLevel></Task>
    <Task><UID>1</UID><ID>1</ID><Name>A</Name><OutlineNumber>1</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration><ExtendedAttribute><FieldID>{text2}</FieldID><Value>a2</Value></ExtendedAttribute></Task>
    <Task><UID>2</UID><ID>2</ID><Name>B</Name><OutlineNumber>2</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration><ExtendedAttribute><FieldID>{text2}</FieldID><Value>b2</Value></ExtendedAttribute></Task>
  </Tasks>
</Project>"#
    );
    let mut p = imported(&xml);
    println!("fields {:?}", p.custom_fields.iter().map(|f| &f.name).collect::<Vec<_>>());
    let owner = p.add_custom_field("Owner", CustomFieldKind::Text, &[]).unwrap();
    let a = id(&p, "A");
    p.set_custom_value(a, owner, Some(CustomValue::Text("Dana".into()))).unwrap();
    let sb = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap();
    println!("read_back {:?}", sb.read_back);
    let _ = text1;
    let (back, _) = mspdi::from_xml(&sb.xml, "x").unwrap();
    let b = back.tasks.iter().find(|t| t.name == "B").unwrap();
    println!("B custom {:?}", b.custom);
    assert!(sb.read_back.is_empty());
}

#[test]
fn prefixed_namespace() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:Project xmlns:p="http://schemas.microsoft.com/project">
  <p:Name>X</p:Name>
  <p:StartDate>2026-10-19T08:00:00</p:StartDate>
  <p:Calendars><p:Calendar><p:UID>1</p:UID><p:Name>Standard</p:Name><p:IsBaseCalendar>1</p:IsBaseCalendar></p:Calendar></p:Calendars>
  <p:Tasks>
    <p:Task><p:UID>0</p:UID><p:ID>0</p:ID><p:Name>X</p:Name><p:OutlineLevel>0</p:OutlineLevel></p:Task>
    <p:Task><p:UID>1</p:UID><p:ID>1</p:ID><p:Name>A</p:Name><p:OutlineNumber>1</p:OutlineNumber><p:OutlineLevel>1</p:OutlineLevel><p:Duration>PT8H0M0S</p:Duration></p:Task>
  </p:Tasks>
</p:Project>"#;
    let mut p = imported(xml);
    let a = id(&p, "A");
    p.set_duration(a, 960, false).unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    let e = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap_err();
    assert!(e.message.contains("namespace prefix"), "{e}");
}

#[test]
fn encoding_with_spaces() {
    let mut plan = Project::new("X", start());
    let a = plan.add_task("A", None);
    plan.set_duration(a, 480, false).unwrap();
    let body = mspdi::to_xml(&plan).0;
    let body = body.split_once("?>").unwrap().1.to_string();
    let xml = format!("<?xml version=\"1.0\" encoding = \"UTF-16\"?>{body}");
    let mut bytes = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        bytes.extend(u.to_le_bytes());
    }
    let (mut p, _) = mspdi::from_bytes(&bytes, "X").unwrap();
    p.project_xml = Some(Arc::new(update::link_for_import(&p, PATH)));
    let a = id(&p, "A");
    p.set_duration(a, 960, false).unwrap();
    let sb = save_back::prepare(&p, PATH, &bytes).unwrap();
    println!("{}", &sb.xml[..80]);
    assert!(!sb.xml.contains("UTF-16"), "declares UTF-16 but written as UTF-8");
}

#[test]
fn old_link_without_taken_bit_deletes_declined() {
    let mut plan = Project::new("X", start());
    let a = plan.add_task("A", None);
    plan.set_duration(a, 480, false).unwrap();
    plancraft_core::schedule::recalculate(&mut plan);
    let xml0 = mspdi::to_xml(&plan).0;
    let mut p = imported(&xml0);
    let mut theirs = imported(&xml0);
    theirs.add_task("Theirs", None);
    let changed = mspdi::to_xml(&theirs).0;
    let (file, _) = mspdi::from_xml(&changed, "X").unwrap();
    let u = update::prepare(&p, file, PATH, Vec::new(), &[]).unwrap();
    p.apply_xml_update(&u, &Default::default()).unwrap();
    // As a link written before the taken bit: clear it.
    let mut link = (*p.project_xml.clone().unwrap()).clone();
    for v in link.items.values_mut() {
        let first = u32::from_str_radix(&v[..1], 16).unwrap() & 7;
        v.replace_range(..1, &format!("{first:x}"));
    }
    p.project_xml = Some(Arc::new(link));
    let pa = id(&p, "A");
    p.tasks.iter_mut().find(|t| t.id == pa).unwrap().notes = "x".into();
    // A link from before the taken-in mark: update first (which renews it).
    let mut link = (*p.project_xml.clone().unwrap()).clone();
    link.version = 0;
    p.project_xml = Some(Arc::new(link));
    let e = save_back::prepare(&p, PATH, changed.as_bytes()).unwrap_err();
    assert!(e.update_first, "{e}");
    let (file, _) = mspdi::from_xml(&changed, "X").unwrap();
    let u = update::prepare(&p, file, PATH, Vec::new(), &[]).unwrap();
    p.apply_xml_update(&u, &Default::default()).unwrap();
    let sb = save_back::prepare(&p, PATH, changed.as_bytes()).unwrap();
    assert!(sb.read_back.is_empty(), "{:?}", sb.read_back);
    assert!(sb.xml.contains("<Name>Theirs</Name>"), "declined task deleted");
}

#[test]
fn declined_task_outline_numbers() {
    let mut plan = Project::new("X", start());
    let a = plan.add_task("A", None);
    let b = plan.add_task("B", None);
    let _ = (a, b);
    plancraft_core::schedule::recalculate(&mut plan);
    let xml0 = mspdi::to_xml(&plan).0;
    let mut p = imported(&xml0);
    let mut theirs = imported(&xml0);
    theirs.add_task("N", Some(0));
    let changed = mspdi::to_xml(&theirs).0;
    let (file, _) = mspdi::from_xml(&changed, "X").unwrap();
    let u = update::prepare(&p, file, PATH, Vec::new(), &[]).unwrap();
    p.apply_xml_update(&u, &Default::default()).unwrap();
    let pa = id(&p, "A");
    p.tasks.iter_mut().find(|t| t.id == pa).unwrap().notes = "x".into();
    let sb = save_back::prepare(&p, PATH, changed.as_bytes()).unwrap();
    let nums: Vec<&str> = sb.xml.split("<OutlineNumber>").skip(1).map(|s| &s[..s.find('<').unwrap()]).collect();
    println!("{nums:?}");
    let mut d = nums.clone();
    d.sort();
    d.dedup();
    assert_eq!(d.len(), nums.len(), "duplicate outline numbers");
}

#[test]
fn new_task_id_vs_untaken_link_id() {
    let mut plan = Project::new("X", start());
    let a = plan.add_task("A", None);
    plan.set_duration(a, 480, false).unwrap();
    plancraft_core::schedule::recalculate(&mut plan);
    let xml0 = mspdi::to_xml(&plan).0;
    let mut p = imported(&xml0);
    let mut theirs = imported(&xml0);
    theirs.add_task("Theirs", None);
    let changed = mspdi::to_xml(&theirs).0;
    let (file, _) = mspdi::from_xml(&changed, "X").unwrap();
    let u = update::prepare(&p, file, PATH, Vec::new(), &[]).unwrap();
    p.apply_xml_update(&u, &Default::default()).unwrap();
    println!("link {:?}", p.project_xml.as_ref().unwrap().items);
    println!("ids {:?}", p.ids);
    let n = p.add_task("Mine", None);
    println!("new id {n:?}");
    plancraft_core::schedule::recalculate(&mut p);
    let sb = save_back::prepare(&p, PATH, changed.as_bytes()).unwrap();
    println!("diff {:?}", sb.changes().iter().map(|c| format!("{} {:?}", c.label, c.what)).collect::<Vec<_>>());
    println!("read_back {:?}", sb.read_back);
    assert!(sb.xml.contains("<Name>Theirs</Name>") && sb.xml.contains("<Name>Mine</Name>"));
    p.link_saved_back(&sb, PATH).unwrap();
    let (file, _) = mspdi::from_xml(&sb.xml, "X").unwrap();
    let u = update::prepare(&p, file, PATH, Vec::new(), &[]).unwrap();
    println!("after {:?}", u.changes.iter().map(|c| format!("{} {:?}", c.label, c.what)).collect::<Vec<_>>());
    assert!(u.changes.is_empty());
}

#[test]
fn new_task_id_vs_untaken_link_id_second_save() {
    let mut plan = Project::new("X", start());
    let a = plan.add_task("A", None);
    plan.set_duration(a, 480, false).unwrap();
    plancraft_core::schedule::recalculate(&mut plan);
    let xml0 = mspdi::to_xml(&plan).0;
    let mut p = imported(&xml0);
    let mut theirs = imported(&xml0);
    theirs.add_task("Theirs", None);
    let changed = mspdi::to_xml(&theirs).0;
    let (file, _) = mspdi::from_xml(&changed, "X").unwrap();
    let u = update::prepare(&p, file, PATH, Vec::new(), &[]).unwrap();
    p.apply_xml_update(&u, &Default::default()).unwrap();
    let n = p.add_task("Mine", None);
    plancraft_core::schedule::recalculate(&mut p);
    let sb = save_back::prepare(&p, PATH, changed.as_bytes()).unwrap();
    p.link_saved_back(&sb, PATH).unwrap();
    println!(
        "link {:?}",
        p.project_xml
            .as_ref()
            .unwrap()
            .items
            .keys()
            .zip(p.project_xml.as_ref().unwrap().items.values().map(|v| &v[..8]))
            .collect::<Vec<_>>()
    );
    p.tasks.iter_mut().find(|t| t.id == n).unwrap().name = "Mine2".into();
    p.set_duration(n, 960, false).unwrap();
    plancraft_core::schedule::recalculate(&mut p);
    let sb2 = save_back::prepare(&p, PATH, sb.xml.as_bytes());
    match &sb2 {
        Ok(sb2) => {
            println!("diff {:?}", sb2.changes().iter().map(|c| format!("{} {:?}", c.label, c.what)).collect::<Vec<_>>());
            println!("read_back {:?}", sb2.read_back);
            println!("{}", &sb2.xml[sb2.xml.find("<Tasks>").unwrap()..]);
        }
        Err(e) => println!("ERR {e}"),
    }
    let sb2 = sb2.unwrap();
    assert!(sb2.xml.contains("<Name>Theirs</Name>") && sb2.xml.contains("<Name>Mine2</Name>"));
    assert!(sb2.read_back.is_empty());
}

fn cal_file(cals: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Name>X</Name>
  <StartDate>2026-10-19T08:00:00</StartDate>
  <CalendarUID>1</CalendarUID>
  <Calendars>{cals}</Calendars>
  <Tasks>
    <Task><UID>0</UID><ID>0</ID><Name>X</Name><OutlineLevel>0</OutlineLevel></Task>
    <Task><UID>1</UID><ID>1</ID><Name>A</Name><OutlineNumber>1</OutlineNumber><OutlineLevel>1</OutlineLevel><Duration>PT8H0M0S</Duration><CalendarUID>2</CalendarUID></Task>
  </Tasks>
</Project>"#
    )
}

#[test]
fn nameless_and_duplicate_named_calendars() {
    for cals in [
        "<Calendar><UID>1</UID><Name>Std</Name><IsBaseCalendar>1</IsBaseCalendar></Calendar><Calendar><UID>2</UID><Name>Std</Name><IsBaseCalendar>1</IsBaseCalendar></Calendar>",
        "<Calendar><UID>1</UID><Name>Std</Name><IsBaseCalendar>1</IsBaseCalendar></Calendar><Calendar><UID>2</UID><IsBaseCalendar>1</IsBaseCalendar></Calendar>",
    ] {
        let xml = cal_file(cals);
        let mut p = imported(&xml);
        let a = id(&p, "A");
        p.tasks.iter_mut().find(|t| t.id == a).unwrap().notes = "n".into();
        let sb = save_back::prepare(&p, PATH, xml.as_bytes()).unwrap();
        println!("read_back {:?}", sb.read_back);
        println!("{}", &sb.xml[sb.xml.find("<Calendars>").unwrap()..sb.xml.find("</Calendars>").unwrap()]);
        println!("task: {}", record(&sb.xml, "Task", "A").lines().filter(|l| l.contains("CalendarUID")).collect::<String>());
        assert_eq!(sb.xml.matches("<Calendar>").count(), 2, "calendars added");
    }
}

/// Review: Save Back, then Undo (or closing the plan without saving it) left the plan on its old
/// link, and saving back again wrote every added task a second time.
#[test]
fn saving_back_again_after_the_link_was_undone_adds_nothing_twice() {
    let mut plan = Project::new("X", start());
    let a = plan.add_task("A", None);
    plan.set_duration(a, 480, false).unwrap();
    plancraft_core::schedule::recalculate(&mut plan);
    let xml0 = mspdi::to_xml(&plan).0;
    let mut p = imported(&xml0);
    let old_link = p.project_xml.clone();
    p.add_task("Brand new task", None);
    plancraft_core::schedule::recalculate(&mut p);
    let sb = save_back::prepare(&p, PATH, xml0.as_bytes()).unwrap();
    assert!(sb.read_back.is_empty(), "{:?}", sb.read_back);
    let written = sb.xml.clone();
    // Undo: the link as it was, the file as written.
    p.project_xml = old_link;
    let sb2 = save_back::prepare(&p, PATH, written.as_bytes()).unwrap();
    assert!(sb2.read_back.is_empty(), "{:?}", sb2.read_back);
    assert!(sb2.changes().is_empty(), "{:?}", sb2.changes().iter().map(|c| format!("{} {:?}", c.label, c.what)).collect::<Vec<_>>());
    assert_eq!(sb2.xml.matches("<Name>Brand new task</Name>").count(), 1);
}
