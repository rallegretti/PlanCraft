//! *Save Back to Project XML*: writes a plan's changes into the Microsoft Project XML file it is
//! linked to, keeping everything in the file PlanCraft does not read.
//!
//! Safe by construction:
//! - the file must be one the plan is linked to, and unchanged since the plan was last imported
//!   or updated from it (otherwise Project's changes would be overwritten: update first);
//! - only the records the plan changed are rewritten, and within them only the elements
//!   PlanCraft writes (its *owned* elements); every other element of the record, every other
//!   record and every collection PlanCraft does not read are copied from the file unchanged;
//! - elements are placed in the order of Microsoft's published schema;
//! - items the file has that the plan did not take in stay; only items the plan deleted go;
//! - a record whose work changed loses its timephased data (Project would otherwise use the
//!   stale figures);
//! - what was written is read back and compared with the plan before it is offered.
//!
//! The plan is written with the file's own numbering (unique ids, custom field slots, resource
//! calendars), then merged with the file record by record.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use quick_xml::Reader;
use quick_xml::events::Event;

use super::update::{self, Base, Kind, Maps};
use super::write::Numbering;
use super::{codes, xml};
use crate::model::Project;

// ---------------------------------------------------------------------------
// The schema's order
// ---------------------------------------------------------------------------

// Source: https://learn.microsoft.com/en-us/office-project/xml-data-interchange/xml-schema-for-the-project-element
// — the xs:sequence of Project (2007 schema).
const PROJECT_ORDER: &[&str] = &[
    "SaveVersion",
    "UID",
    "Name",
    "Title",
    "Subject",
    "Category",
    "Company",
    "Manager",
    "Author",
    "CreationDate",
    "Revision",
    "LastSaved",
    "ScheduleFromStart",
    "StartDate",
    "FinishDate",
    "FYStartDate",
    "CriticalSlackLimit",
    "CurrencyDigits",
    "CurrencySymbol",
    "CurrencyCode",
    "CurrencySymbolPosition",
    "CalendarUID",
    "DefaultStartTime",
    "DefaultFinishTime",
    "MinutesPerDay",
    "MinutesPerWeek",
    "DaysPerMonth",
    "DefaultTaskType",
    "DefaultFixedCostAccrual",
    "DefaultStandardRate",
    "DefaultOvertimeRate",
    "DurationFormat",
    "WorkFormat",
    "EditableActualCosts",
    "HonorConstraints",
    "EarnedValueMethod",
    "InsertedProjectsLikeSummary",
    "MultipleCriticalPaths",
    "NewTasksEffortDriven",
    "NewTasksEstimated",
    "SplitsInProgressTasks",
    "SpreadActualCost",
    "SpreadPercentComplete",
    "TaskUpdatesResource",
    "FiscalYearStart",
    "WeekStartDay",
    "MoveCompletedEndsBack",
    "MoveRemainingStartsBack",
    "MoveRemainingStartsForward",
    "MoveCompletedEndsForward",
    "BaselineForEarnedValue",
    "AutoAddNewResourcesAndTasks",
    "StatusDate",
    "CurrentDate",
    "MicrosoftProjectServerURL",
    "Autolink",
    "NewTaskStartDate",
    "DefaultTaskEVMethod",
    "ProjectExternallyEdited",
    "ExtendedCreationDate",
    "ActualsInSync",
    "RemoveFileProperties",
    "AdminProject",
    "OutlineCodes",
    "WBSMasks",
    "ExtendedAttributes",
    "Calendars",
    "Tasks",
    "Resources",
    "Assignments",
];

// Source: https://learn.microsoft.com/en-us/office-project/xml-data-interchange/xml-schema-for-the-tasks-element
// — the xs:sequence of Task; GUID, Active and Manual (later versions) where PlanCraft's writer
// puts them.
const TASK_ORDER: &[&str] = &[
    "UID",
    "GUID",
    "ID",
    "Name",
    "Active",
    "Manual",
    "Type",
    "IsNull",
    "CreateDate",
    "Contact",
    "WBS",
    "WBSLevel",
    "OutlineNumber",
    "OutlineLevel",
    "Priority",
    "Start",
    "Finish",
    "Duration",
    "DurationFormat",
    "Work",
    "Stop",
    "Resume",
    "ResumeValid",
    "EffortDriven",
    "Recurring",
    "OverAllocated",
    "Estimated",
    "Milestone",
    "Summary",
    "Critical",
    "IsSubproject",
    "IsSubprojectReadOnly",
    "SubprojectName",
    "ExternalTask",
    "ExternalTaskProject",
    "EarlyStart",
    "EarlyFinish",
    "LateStart",
    "LateFinish",
    "StartVariance",
    "FinishVariance",
    "WorkVariance",
    "FreeSlack",
    "TotalSlack",
    "FixedCost",
    "FixedCostAccrual",
    "PercentComplete",
    "PercentWorkComplete",
    "Cost",
    "OvertimeCost",
    "OvertimeWork",
    "ActualStart",
    "ActualFinish",
    "ActualDuration",
    "ActualCost",
    "ActualOvertimeCost",
    "ActualWork",
    "ActualOvertimeWork",
    "RegularWork",
    "RemainingDuration",
    "RemainingCost",
    "RemainingWork",
    "RemainingOvertimeCost",
    "RemainingOvertimeWork",
    "ACWP",
    "CV",
    "ConstraintType",
    "CalendarUID",
    "ConstraintDate",
    "Deadline",
    "LevelAssignments",
    "LevelingCanSplit",
    "LevelingDelay",
    "LevelingDelayFormat",
    "PreLeveledStart",
    "PreLeveledFinish",
    "Hyperlink",
    "HyperlinkAddress",
    "HyperlinkSubAddress",
    "IgnoreResourceCalendar",
    "Notes",
    "HideBar",
    "Rollup",
    "BCWS",
    "BCWP",
    "PhysicalPercentComplete",
    "EarnedValueMethod",
    "PredecessorLink",
    "ActualWorkProtected",
    "ActualOvertimeWorkProtected",
    "ExtendedAttribute",
    "Baseline",
    "OutlineCode",
    "IsPublished",
    "StatusManager",
    "CommitmentStart",
    "CommitmentFinish",
    "CommitmentType",
    "TimephasedData",
];

// Source: https://learn.microsoft.com/en-us/office-project/xml-data-interchange/xml-schema-for-the-resources-element
const RESOURCE_ORDER: &[&str] = &[
    "UID",
    "GUID",
    "ID",
    "Name",
    "Type",
    "IsNull",
    "Initials",
    "Phonetics",
    "NTAccount",
    "MaterialLabel",
    "Code",
    "Group",
    "WorkGroup",
    "EmailAddress",
    "Hyperlink",
    "HyperlinkAddress",
    "HyperlinkSubAddress",
    "MaxUnits",
    "PeakUnits",
    "OverAllocated",
    "AvailableFrom",
    "AvailableTo",
    "Start",
    "Finish",
    "CanLevel",
    "AccrueAt",
    "Work",
    "RegularWork",
    "OvertimeWork",
    "ActualWork",
    "RemainingWork",
    "ActualOvertimeWork",
    "RemainingOvertimeWork",
    "PercentWorkComplete",
    "StandardRate",
    "StandardRateFormat",
    "Cost",
    "OvertimeRate",
    "OvertimeRateFormat",
    "OvertimeCost",
    "CostPerUse",
    "ActualCost",
    "ActualOvertimeCost",
    "RemainingCost",
    "RemainingOvertimeCost",
    "WorkVariance",
    "CostVariance",
    "SV",
    "CV",
    "ACWP",
    "CalendarUID",
    "Notes",
    "BCWS",
    "BCWP",
    "IsGeneric",
    "IsInactive",
    "IsEnterprise",
    "BookingType",
    "ActualWorkProtected",
    "ActualOvertimeWorkProtected",
    "ActiveDirectoryGUID",
    "CreationDate",
    "ExtendedAttribute",
    "Baseline",
    "OutlineCode",
    "IsCostResource",
    "AssnOwner",
    "AssnOwnerGuid",
    "IsBudget",
    "AvailabilityPeriods",
    "Rates",
    "TimephasedData",
];

// Source: https://learn.microsoft.com/en-us/office-project/xml-data-interchange/xml-schema-for-the-assignments-element
const ASSIGNMENT_ORDER: &[&str] = &[
    "UID",
    "GUID",
    "TaskUID",
    "ResourceUID",
    "PercentWorkComplete",
    "ActualCost",
    "ActualFinish",
    "ActualOvertimeCost",
    "ActualOvertimeWork",
    "ActualStart",
    "ActualWork",
    "ACWP",
    "Confirmed",
    "Cost",
    "CostRateTable",
    "CostVariance",
    "CV",
    "Delay",
    "Finish",
    "FinishVariance",
    "Hyperlink",
    "HyperlinkAddress",
    "HyperlinkSubAddress",
    "WorkVariance",
    "HasFixedRateUnits",
    "FixedMaterial",
    "LevelingDelay",
    "LevelingDelayFormat",
    "LinkedFields",
    "Milestone",
    "Notes",
    "Overallocated",
    "OvertimeCost",
    "OvertimeWork",
    "PeakUnits",
    "RegularWork",
    "RemainingCost",
    "RemainingOvertimeCost",
    "RemainingOvertimeWork",
    "RemainingWork",
    "ResponsePending",
    "Start",
    "Stop",
    "Resume",
    "StartVariance",
    "Summary",
    "SV",
    "Units",
    "UpdateNeeded",
    "VAC",
    "Work",
    "WorkContour",
    "BCWS",
    "BCWP",
    "BookingType",
    "ActualWorkProtected",
    "ActualOvertimeWorkProtected",
    "CreationDate",
    "AssnOwner",
    "AssnOwnerGuid",
    "BudgetCost",
    "BudgetWork",
    "ExtendedAttribute",
    "Baseline",
    "TimephasedData",
];

// Source: https://learn.microsoft.com/en-us/office-project/xml-data-interchange/xml-schema-for-the-calendars-element
const CALENDAR_ORDER: &[&str] = &["UID", "GUID", "Name", "IsBaseCalendar", "BaseCalendarUID", "WeekDays", "Exceptions", "WorkWeeks"];

/// A custom field definition's elements, as PlanCraft writes them (only its name is rewritten in
/// a definition the file has).
const FIELD_ORDER: &[&str] = &["FieldID", "FieldName", "CFType", "Guid", "ElemType", "UserDef", "Alias", "RestrictValues", "ValueList"];

// ---------------------------------------------------------------------------
// What PlanCraft owns (writes, and so rewrites in a record it changed)
// ---------------------------------------------------------------------------

/// The plan's own values. (Not Name, the file's name in Project; not CurrencyCode, which
/// PlanCraft only guesses from the symbol.)
const PROJECT_OWNED: &[&str] = &[
    "Title",
    "Company",
    "Manager",
    "Author",
    "StartDate",
    "FinishDate",
    "CriticalSlackLimit",
    "CurrencySymbol",
    "CalendarUID",
    "DefaultStartTime",
    "DefaultFinishTime",
    "MinutesPerDay",
    "MinutesPerWeek",
    "DaysPerMonth",
    "DurationFormat",
    "BaselineForEarnedValue",
    "StatusDate",
];

/// A task's values (not WBS, which Project may number by its own codes). PredecessorLink,
/// ExtendedAttribute and Baseline are decided one by one (see [`task_owns`]).
const TASK_OWNED: &[&str] = &[
    "ID",
    "Name",
    "Active",
    "Manual",
    "Type",
    "OutlineNumber",
    "OutlineLevel",
    "Priority",
    "Start",
    "Finish",
    "Duration",
    "DurationFormat",
    "Work",
    "Stop",
    "Resume",
    "EffortDriven",
    "Recurring",
    "Estimated",
    "Milestone",
    "Summary",
    "Critical",
    "FixedCost",
    "PercentComplete",
    "Cost",
    "ActualStart",
    "ActualFinish",
    "ActualDuration",
    "ActualWork",
    "RemainingDuration",
    "ConstraintType",
    "CalendarUID",
    "ConstraintDate",
    "Deadline",
    "LevelingDelay",
    "LevelingDelayFormat",
    "IgnoreResourceCalendar",
    "Notes",
    "Hyperlink",
    "HyperlinkAddress",
    "Baseline",
];

const RESOURCE_OWNED: &[&str] = &[
    "ID",
    "Name",
    "Type",
    "Initials",
    "MaterialLabel",
    "Group",
    "EmailAddress",
    "MaxUnits",
    "StandardRate",
    "StandardRateFormat",
    "OvertimeRate",
    "OvertimeRateFormat",
    "CostPerUse",
    "AccrueAt",
    "CalendarUID",
    "Notes",
    "Hyperlink",
    "HyperlinkAddress",
    "IsCostResource",
    "AvailabilityPeriods",
];

const ASSIGNMENT_OWNED: &[&str] = &["TaskUID", "ResourceUID", "ActualWork", "Cost", "Finish", "Start", "Units", "Work", "WorkContour"];

/// A base calendar's working week and exceptions (its work weeks are written as exceptions).
const BASE_CALENDAR_OWNED: &[&str] = &["Name", "WeekDays", "Exceptions", "WorkWeeks"];

/// A resource's own calendar: its base and exceptions (its working week is the file's).
const RESOURCE_CALENDAR_OWNED: &[&str] = &["Name", "BaseCalendarUID", "Exceptions"];

/// Values whose change makes a record's timephased data stale.
const TASK_WORK: &[&str] = &["Duration", "ActualDuration", "ActualWork", "PercentComplete", "Start", "Finish"];
const ASSIGNMENT_WORK: &[&str] = &["Work", "ActualWork", "Units", "WorkContour", "Start", "Finish"];

// ---------------------------------------------------------------------------
// Reading the file's outline
// ---------------------------------------------------------------------------

/// An element of a file: where it is in the text, its children (to [`KEPT_DEPTH`]) and, when it
/// has no child elements, its text.
#[derive(Debug, Default)]
struct Node {
    name: String,
    /// The whole element, tags included.
    outer: Range<usize>,
    /// What is between its tags (empty for `<x/>`).
    inner: Range<usize>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }
    fn value(&self, name: &str) -> Option<&str> {
        self.child(name).map(|c| c.text.trim())
    }
    fn int(&self, name: &str) -> Option<i64> {
        self.value(name).and_then(|v| v.parse().ok())
    }
    fn flag(&self, name: &str) -> Option<bool> {
        self.value(name).map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    }
}

/// Elements kept: the root, its children, records, their children and theirs.
const KEPT_DEPTH: usize = 5;

/// The outline of an MSPDI document (bounded as the importer is), and whether any element it
/// keeps is written with a namespace prefix (Save Back writes names without one).
fn outline(text: &str) -> Result<(Node, bool), String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    let mut stack: Vec<Node> = Vec::new();
    let mut depth = 0usize;
    let mut total = 0usize;
    let mut prefixed = false;
    let mut root: Option<Node> = None;
    let at = |r: &Reader<&[u8]>| usize::try_from(r.buffer_position()).unwrap_or(usize::MAX);
    loop {
        let before = at(&reader);
        let event = reader.read_event().map_err(|e| format!("this is not valid XML (near byte {before}): {e}"))?;
        let after = at(&reader);
        let mut open = |e: &quick_xml::events::BytesStart, empty: bool, stack: &mut Vec<Node>, root: &mut Option<Node>, depth: usize| {
            total = total.saturating_add(1);
            if total > xml::MAX_DOCUMENT_ELEMENTS {
                return Err(format!("the file has more than {} elements", xml::MAX_DOCUMENT_ELEMENTS));
            }
            if depth >= xml::MAX_DEPTH {
                return Err(format!("elements are nested more than {} levels deep", xml::MAX_DEPTH));
            }
            let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
            if depth == 0 {
                if root.is_some() {
                    return Err("there is more than one top-level element".into());
                }
                if name != "Project" {
                    return Err(format!("this is not a Microsoft Project XML file (its top-level element is <{name}>)"));
                }
                if empty {
                    return Err("the file's Project element is empty".into());
                }
            }
            if depth < KEPT_DEPTH {
                prefixed |= e.name().prefix().is_some();
                let node = Node { name, outer: before..after, inner: after..after, ..Node::default() };
                if empty {
                    if let Some(parent) = stack.last_mut() {
                        parent.text.clear();
                        parent.children.push(node);
                    }
                } else {
                    if let Some(parent) = stack.last_mut() {
                        parent.text.clear();
                    }
                    stack.push(node);
                }
            }
            Ok(())
        };
        match event {
            Event::Eof => break,
            Event::Start(e) => {
                open(&e, false, &mut stack, &mut root, depth)?;
                depth = depth.saturating_add(1);
            }
            Event::Empty(e) => open(&e, true, &mut stack, &mut root, depth)?,
            Event::End(_) => {
                depth = depth.checked_sub(1).ok_or("an end tag has no start tag")?;
                if depth < KEPT_DEPTH {
                    let Some(mut node) = stack.pop() else { return Err("an end tag has no start tag".into()) };
                    node.inner.end = before;
                    node.outer.end = after;
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(node),
                        None => root = Some(node),
                    }
                }
            }
            Event::Text(t) if depth == stack.len() => {
                let s = t.xml10_content().map_err(|e| format!("this is not valid UTF-8 text: {e}"))?;
                append(&mut stack, &s)?;
            }
            Event::CData(c) if depth == stack.len() => {
                let s = c.decode().map_err(|e| format!("this is not valid UTF-8 text: {e}"))?;
                append(&mut stack, &s)?;
            }
            Event::GeneralRef(r) if depth == stack.len() => {
                let c = xml::entity(&r)?;
                append(&mut stack, c.encode_utf8(&mut [0u8; 4]))?;
            }
            _ => {}
        }
    }
    let root = root.ok_or("the file ended before the end of the Project element")?;
    Ok((root, prefixed))
}

fn append(stack: &mut [Node], s: &str) -> Result<(), String> {
    let Some(top) = stack.last_mut() else { return Ok(()) };
    if !top.children.is_empty() {
        return Ok(());
    }
    if top.text.len().saturating_add(s.len()) > xml::MAX_TEXT_BYTES {
        return Err(format!("the text of a <{}> element is too long", top.name));
    }
    top.text.push_str(s);
    Ok(())
}

// ---------------------------------------------------------------------------
// Records and merging
// ---------------------------------------------------------------------------

/// One child element of a record (or of the root), as XML text, with what merging needs of it.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    name: String,
    xml: String,
    /// Its text (trimmed), for a value.
    text: String,
    /// Its children's names and texts (a link's predecessor, a custom value's field id).
    fields: Vec<(String, String)>,
}

impl Part {
    fn of(text: &str, n: &Node) -> Part {
        Part {
            name: n.name.clone(),
            xml: text.get(n.outer.clone()).unwrap_or_default().to_string(),
            text: n.text.trim().to_string(),
            fields: n.children.iter().map(|c| (c.name.clone(), c.text.trim().to_string())).collect(),
        }
    }

    fn leaf(name: &str, value: impl std::fmt::Display) -> Part {
        let v = value.to_string();
        Part { name: name.to_string(), xml: format!("<{name}>{}</{name}>", xml::escape(&v)), text: v, fields: Vec::new() }
    }

    fn field(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

fn parts(text: &str, n: &Node) -> Vec<Part> {
    n.children.iter().map(|c| Part::of(text, c)).collect()
}

/// A record: its parts, and its text as the file has it while nothing in it changed (so it is
/// written back byte for byte).
#[derive(Clone, Debug)]
struct Rec {
    parts: Vec<Part>,
    raw: Option<String>,
}

impl Rec {
    fn of(text: &str, n: &Node) -> Rec {
        Rec { parts: parts(text, n), raw: text.get(n.outer.clone()).map(str::to_string) }
    }

    fn built(parts: Vec<Part>) -> Rec {
        Rec { parts, raw: None }
    }

    /// Sets the value `name` (as text, exactly): in place in the file's text when it has the
    /// element, else where the schema puts it (the record is then written from its parts).
    fn set(&mut self, name: &str, v: impl std::fmt::Display, order: &[&str]) {
        let leaf = Part::leaf(name, v);
        match self.parts.iter_mut().find(|p| p.name == name) {
            Some(p) if p.text == leaf.text => {}
            Some(p) => {
                self.raw = match &self.raw {
                    Some(raw) if raw.matches(&p.xml).count() == 1 => Some(raw.replacen(&p.xml, &leaf.xml, 1)),
                    _ => None,
                };
                *p = leaf;
            }
            None => {
                place(&mut self.parts, name, vec![leaf], order);
                self.raw = None;
            }
        }
    }
}

impl Rec {
    /// Takes out the parts `gone` picks: from the file's text in place when each is there once,
    /// else the record is written from its parts.
    fn drop_parts(&mut self, gone: &dyn Fn(&Part) -> bool) {
        if !self.parts.iter().any(gone) {
            return;
        }
        if let Some(raw) = &mut self.raw {
            for p in self.parts.iter().filter(|p| gone(p)) {
                if raw.matches(&p.xml).count() == 1 {
                    *raw = raw.replacen(&p.xml, "", 1);
                } else {
                    self.raw = None;
                    break;
                }
            }
        }
        self.parts.retain(|p| !gone(p));
    }
}

fn value<'a>(parts: &'a [Part], name: &str) -> Option<&'a str> {
    parts.iter().find(|p| p.name == name).map(|p| p.text.as_str())
}

fn int(parts: &[Part], name: &str) -> Option<i64> {
    value(parts, name).and_then(|v| v.parse().ok())
}

/// The position of a name in a schema order.
fn rank(order: &[&str], name: &str) -> Option<usize> {
    order.iter().position(|n| *n == name)
}

/// Puts `group` where the schema orders `name`: before the first part ranked after it (a part
/// the order does not name ranks as the one before it), or at the end.
fn place(out: &mut Vec<Part>, name: &str, group: Vec<Part>, order: &[&str]) {
    let Some(r) = rank(order, name) else {
        out.extend(group);
        return;
    };
    let mut current: Option<usize> = None;
    let mut at = out.len();
    for (i, p) in out.iter().enumerate() {
        if let Some(pr) = rank(order, &p.name) {
            current = Some(pr);
        }
        if current.is_some_and(|c| c > r) {
            at = i;
            break;
        }
    }
    let tail = out.split_off(at.min(out.len()));
    out.extend(group);
    out.extend(tail);
}

/// Replaces the parts of `orig` that `owns` says PlanCraft owns by `new`'s owned parts of those
/// names, where they were, keeping every other part where it is; owned parts the file did not
/// have go where the schema puts them.
fn merge(orig: &[Part], new: &[Part], owns: &dyn Fn(&Part) -> bool, order: &[&str]) -> Vec<Part> {
    let mut groups: Vec<(String, Vec<Part>)> = Vec::new();
    for p in new.iter().filter(|p| owns(p)) {
        match groups.iter_mut().find(|(n, _)| *n == p.name) {
            Some((_, g)) => g.push(p.clone()),
            None => groups.push((p.name.clone(), vec![p.clone()])),
        }
    }
    let mut out = Vec::with_capacity(orig.len().max(new.len()));
    let mut done: HashSet<String> = HashSet::new();
    for p in orig {
        if !owns(p) {
            out.push(p.clone());
        } else if done.insert(p.name.clone())
            && let Some((_, g)) = groups.iter().find(|(n, _)| *n == p.name)
        {
            out.extend(g.iter().cloned());
        }
    }
    for (name, g) in groups {
        if !done.contains(&name) {
            place(&mut out, &name, g, order);
        }
    }
    out
}

/// Whether two texts of a value are the same (numbers by value).
fn same_value(a: &str, b: &str) -> bool {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(x), Ok(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
        _ => a.trim() == b.trim(),
    }
}

/// Whether any of `names` differs between two versions of a record.
fn differs(orig: &[Part], new: &[Part], names: &[&str]) -> bool {
    names.iter().any(|n| match (value(orig, n), value(new, n)) {
        (Some(a), Some(b)) => !same_value(a, b),
        (None, None) => false,
        _ => true,
    })
}

/// A record's XML.
fn record_xml(name: &str, rec: &Rec) -> String {
    if let Some(raw) = &rec.raw {
        return format!("    {raw}");
    }
    let mut s = format!("    <{name}>");
    for p in &rec.parts {
        s.push_str("\n      ");
        s.push_str(&p.xml);
    }
    s.push_str(&format!("\n    </{name}>"));
    s
}

/// A collection's XML.
fn collection_xml(name: &str, record: &str, records: &[Rec]) -> String {
    let mut s = format!("<{name}>");
    for r in records {
        s.push('\n');
        s.push_str(&record_xml(record, r));
    }
    s.push_str(&format!("\n  </{name}>"));
    s
}

/// The records of a collection of `root`, with each one's unique id.
fn records(text: &str, root: &Node, collection: &str) -> Vec<(i64, Rec)> {
    let Some(c) = root.child(collection) else { return Vec::new() };
    c.children.iter().map(|r| (r.int("UID").unwrap_or(-1), Rec::of(text, r))).collect()
}

/// Whether the importer reads a task record as a task (blank rows and the project summary task
/// are not).
fn is_task(n: &Node) -> bool {
    n.flag("IsNull") != Some(true)
        && match n.int("OutlineLevel") {
            Some(level) => level > 0,
            None => n.int("UID") != Some(0),
        }
}

/// Whether the importer reads a resource record as a resource.
fn is_resource(n: &Node) -> bool {
    n.flag("IsNull") != Some(true) && !(n.int("UID") == Some(0) && n.value("Name").is_none_or(str::is_empty))
}

/// Whether every task and resource the importer reads has its own unique id, so the plan's link
/// (which names them by the ids the import gave them) names them by their unique ids.
fn ids_are_unique_ids(root: &Node) -> bool {
    let ok = |collection: &str, read: &dyn Fn(&Node) -> bool| {
        let mut seen = HashSet::new();
        root.child(collection).is_none_or(|c| {
            c.children.iter().filter(|n| read(n)).all(|n| {
                n.int("UID").and_then(|u| u32::try_from(u).ok()).is_some_and(|u| (1..=crate::limits::MAX_ID).contains(&u) && seen.insert(u))
            })
        })
    };
    ok("Tasks", &is_task) && ok("Resources", &is_resource)
}

/// Outline numbers (`1`, `1.2`, `1.2.1`) for records of these outline levels, in order.
fn outline_numbers(levels: &[i64]) -> Vec<String> {
    let mut counters: Vec<u64> = Vec::new();
    levels
        .iter()
        .map(|level| {
            let depth = usize::try_from((*level).max(1)).unwrap_or(1).min(crate::limits::MAX_OUTLINE_LEVEL.into());
            counters.truncate(depth);
            while counters.len() < depth {
                counters.push(0);
            }
            if let Some(last) = counters.last_mut() {
                *last = last.saturating_add(1);
            }
            counters.iter().map(u64::to_string).collect::<Vec<_>>().join(".")
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Saving back
// ---------------------------------------------------------------------------

/// Why Save Back can't be done.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub message: String,
    /// The file has changes not taken in yet, or the link must be made again: updating from the
    /// file first makes Save Back possible.
    pub update_first: bool,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for Refused {
    fn from(message: String) -> Self {
        Refused { message, update_first: false }
    }
}

impl From<&str> for Refused {
    fn from(message: &str) -> Self {
        Refused { message: message.to_string(), update_first: false }
    }
}

fn update_first(message: impl Into<String>) -> Refused {
    Refused { message: message.into(), update_first: true }
}

/// A Save Back worked out: what the file will hold, and what changes in it.
#[derive(Clone, Debug)]
pub struct SaveBack {
    /// The file the plan is linked to (read).
    pub source: String,
    /// What changes in the file, item by item (`here`: the file now; `file`: once saved), as
    /// an update of the file as it is from the file as it will be.
    pub diff: update::Update,
    /// The file now, read (the values `Change::here` refers to).
    before: Project,
    /// What Project XML has no place for (left out of the file).
    pub notes: Vec<String>,
    /// What the file, read back, would give differently than the plan holds it: Save Back is
    /// not offered unless this is empty.
    pub read_back: Vec<String>,
    /// The file as it will be written.
    pub xml: String,
    link: super::XmlLink,
    /// A fingerprint of the file as read: the write is refused if it changed since.
    read: u64,
    /// A fingerprint of the plan worked out for: linking a plan that changed since is refused.
    plan: u64,
}

impl SaveBack {
    /// The file now, read (the values `Change::here` refers to).
    pub fn file_now(&self) -> &Project {
        &self.before
    }

    /// The file once saved, read (the values `Change::file` refers to).
    pub fn file_after(&self) -> &Project {
        self.diff.file_plan()
    }

    /// What changes in the file.
    pub fn changes(&self) -> &[update::Change] {
        &self.diff.changes
    }

    /// Whether it was worked out for `p` as it is now.
    pub fn worked_out_for(&self, p: &Project) -> bool {
        plan_print(p) == self.plan
    }

    /// A short text naming this Save Back (the plan and the file it was worked out from), so a
    /// choice made from a preview can be checked against the write.
    pub fn token(&self) -> String {
        format!("{:016x}{:016x}", self.plan, self.read)
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// A fingerprint of a plan as saved (its values, schedule aside, and its link).
fn plan_print(p: &Project) -> u64 {
    let mut q = p.clone();
    q.sched = Default::default();
    for t in &mut q.tasks {
        t.sched = Default::default();
    }
    fnv(&serde_json::to_vec(&q).unwrap_or_default())
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// The text before the root element, declaring UTF-8 (the file is written in UTF-8 whatever it
/// was read in). The declaration's `encoding` may have spaces around its `=`.
fn prolog(text: &str) -> String {
    let utf8 = || -> Option<String> {
        let decl = text.get(..text.find("?>")?)?;
        let bytes = decl.as_bytes();
        let mut i = decl.find("encoding")?.checked_add("encoding".len())?;
        let skip = |i: &mut usize| {
            while bytes.get(*i).is_some_and(u8::is_ascii_whitespace) {
                *i = i.saturating_add(1);
            }
        };
        skip(&mut i);
        if bytes.get(i) != Some(&b'=') {
            return None;
        }
        i = i.saturating_add(1);
        skip(&mut i);
        let q = *bytes.get(i).filter(|q| **q == b'"' || **q == b'\'')?;
        let start = i.saturating_add(1);
        let end = start.checked_add(decl.get(start..)?.find(char::from(q))?)?;
        Some(format!("{}UTF-8{}", text.get(..start)?, text.get(end..)?))
    };
    utf8().unwrap_or_else(|| text.to_string())
}

/// Works out writing `here` back into the Project XML file it is linked to (`source`, read as
/// `bytes`). Refused, with the reason, when the plan is not linked to the file, the file changed
/// since the plan was last updated from it, or the file is one Save Back can't write safely.
pub fn prepare(here: &Project, source: &str, bytes: &[u8]) -> Result<SaveBack, Refused> {
    let text = super::decode(bytes).ok_or("the file is not UTF-8 or UTF-16 text")?;
    let text = text.trim_start_matches('\u{feff}').to_string();
    let (root, prefixed) = outline(&text)?;
    if prefixed {
        return Err("the file writes its element names with a namespace prefix, which Save Back does not write; save it from Project again, or export instead".into());
    }
    if !ids_are_unique_ids(&root) {
        return Err("some tasks or resources in the file have no unique ID of their own (a missing, repeated or zero UID), so Save Back can't tell them apart safely; export instead".into());
    }
    let (file, file_notes) = super::from_xml(&text, &here.name)?;
    let link = here
        .project_xml
        .as_deref()
        .ok_or_else(|| update_first("the plan isn't linked to this file: update from it first (that links it)"))?;
    if link.version < update::LINK_VERSION {
        return Err(update_first(
            "the plan's link to this file was made by an earlier PlanCraft: update from the file first (that renews it)",
        ));
    }
    // The plan passed through Project XML once (the slow part), for every comparison below.
    let proj = update::projection(here).map_err(|e| e.to_string())?;
    let u = update::prepare_in(here, &proj, file.clone(), source, file_notes, &[]).map_err(|e| e.to_string())?;
    if !u.linked {
        return Err(update_first("the plan isn't linked to this file: update from it first (that links it)"));
    }
    if !u.changes.is_empty() {
        return Err(update_first(format!(
            "the file changed in Project since the plan was last updated from it ({}): update from it first, so those changes aren't overwritten",
            plural(u.changes.len(), "change", "changes")
        )));
    }
    let base = Base::read(link);
    let changed = update::here_changes(&proj, &base).map_err(|e| e.to_string())?;

    // The file's numbering of the plan's items (through the update's matching, so an item the
    // link does not know but the file has is the same), and fresh numbers for the plan's new ones.
    let keys = u.keys();
    let file_id = |kind: Kind, id: u32, prefix: &str| -> Option<i64> { keys.get(&(kind, id))?.strip_prefix(prefix)?.parse().ok() };
    let file_tasks = records(&text, &root, "Tasks");
    let file_resources = records(&text, &root, "Resources");
    let file_assignments = records(&text, &root, "Assignments");
    let file_calendars = records(&text, &root, "Calendars");
    let mut maps = Maps::default();
    let mut uid_of_task: HashMap<u32, i64> = HashMap::new();
    let mut uid_of_resource: HashMap<u32, i64> = HashMap::new();
    let plan_task_ids: Vec<u32> = here.tasks.iter().map(|t| t.id.0).collect();
    let plan_resource_ids: Vec<u32> = here.resources.iter().map(|r| r.id.0).collect();
    for (kind, prefix, plan, file_recs, uid_of) in [
        (Kind::Task, "task:", &plan_task_ids, &file_tasks, &mut uid_of_task),
        (Kind::Resource, "resource:", &plan_resource_ids, &file_resources, &mut uid_of_resource),
    ] {
        let mut next = file_recs.iter().map(|(u, _)| *u).max().unwrap_or(0).max(0);
        for id in plan {
            let uid = match file_id(kind, *id, prefix) {
                Some(uid) if uid > 0 => uid,
                _ => {
                    next = next.saturating_add(1);
                    next
                }
            };
            uid_of.insert(*id, uid);
            maps.set(kind, *id, u32::try_from(uid).map_err(|_| "the file's unique ids are out of range")?);
        }
    }
    let task_uids_in_plan: HashSet<i64> = uid_of_task.values().copied().collect();
    let resource_uids_in_plan: HashSet<i64> = uid_of_resource.values().copied().collect();
    // Assignments: the file's record joining the same task and resource.
    let by_pair: HashMap<(i64, i64), i64> =
        file_assignments.iter().filter_map(|(uid, p)| Some(((int(&p.parts, "TaskUID")?, int(&p.parts, "ResourceUID")?), *uid))).collect();
    let mut next = file_assignments.iter().map(|(u, _)| *u).max().unwrap_or(0).max(0);
    let mut uid_of_assignment: HashMap<u32, i64> = HashMap::new();
    for a in &here.assignments {
        let pair = (uid_of_task.get(&a.task.0).copied(), uid_of_resource.get(&a.resource.0).copied());
        let uid = match pair {
            (Some(t), Some(r)) if by_pair.contains_key(&(t, r)) => by_pair.get(&(t, r)).copied().unwrap_or(0),
            _ => {
                next = next.saturating_add(1);
                next
            }
        };
        uid_of_assignment.insert(a.id.0, uid);
        maps.set(Kind::Assignment, a.id.0, u32::try_from(uid).map_err(|_| "the file's unique ids are out of range")?);
    }
    // Calendars: the importer numbers base calendars in their order, so the k-th base calendar
    // record is the one the link key of its import id names.
    let is_base = |n: &Rec| match value(&n.parts, "IsBaseCalendar") {
        Some(v) => v == "1" || v.eq_ignore_ascii_case("true"),
        None => int(&n.parts, "BaseCalendarUID").is_none_or(|b| b < 0),
    };
    let import_keys = update::file_keys(&file);
    let base_records: Vec<i64> = file_calendars.iter().filter(|(_, r)| is_base(r)).map(|(u, _)| *u).collect();
    let record_of_key: HashMap<&String, i64> = base_records
        .iter()
        .enumerate()
        .filter_map(|(k, uid)| Some((import_keys.get(&(Kind::Calendar, u32::try_from(k.checked_add(1)?).ok()?))?, *uid)))
        .collect();
    let mut cal_floor = file_calendars.iter().map(|(u, _)| *u).max().unwrap_or(0).max(0);
    let mut uid_of_calendar: HashMap<u32, i64> = HashMap::new();
    for c in &here.calendars {
        let uid = match keys.get(&(Kind::Calendar, c.id.0)).and_then(|k| record_of_key.get(k)) {
            Some(uid) => *uid,
            None => {
                cal_floor = cal_floor.saturating_add(1);
                cal_floor
            }
        };
        uid_of_calendar.insert(c.id.0, uid);
        maps.set(Kind::Calendar, c.id.0, u32::try_from(uid).map_err(|_| "the file's calendar ids are out of range")?);
    }
    let derived: HashSet<i64> = file_calendars.iter().filter(|(_, r)| !is_base(r)).map(|(u, _)| *u).collect();
    let mut numbering = Numbering { calendar_floor: cal_floor, ..Numbering::default() };
    let resource_cal: HashMap<i64, i64> =
        file_resources.iter().filter_map(|(uid, p)| Some((*uid, int(&p.parts, "CalendarUID")?))).collect();
    for r in &here.resources {
        if let Some(cal) = uid_of_resource.get(&r.id.0).and_then(|uid| resource_cal.get(uid)).filter(|c| derived.contains(c)) {
            numbering.resource_calendars.insert(r.id, *cal);
        }
    }
    // Custom fields: every slot the file uses (defined, or only holding values), by the name the
    // importer gives it.
    let mut slot_names: Vec<(u32, String)> = Vec::new();
    let mut chain_slots: HashSet<u32> = HashSet::new();
    if let Some(defs) = root.child("ExtendedAttributes") {
        for d in &defs.children {
            let Some(fid) = d.int("FieldID").and_then(|f| u32::try_from(f).ok()) else { continue };
            numbering.fields_used.insert(fid);
            let Some(slot) = codes::slot_of(fid) else { continue };
            let name = [d.value("Alias"), d.value("FieldName")]
                .into_iter()
                .flatten()
                .find(|n| !n.is_empty())
                .map_or_else(|| slot.field_name(), str::to_string);
            // Critical Chain fields keep their slots (the plan holds their values as its own
            // data); a second definition of one is the plan's to clean up too.
            if let Some(f) = super::chain::ChainField::of(&name, slot.kind) {
                numbering.chain.entry(f).or_insert(fid);
                chain_slots.insert(fid);
            }
            slot_names.push((fid, super::chain::plan_field_name(&name, slot.kind)));
        }
    }
    for collection in ["Tasks", "Resources", "Assignments"] {
        for r in root.child(collection).map(|c| c.children.as_slice()).unwrap_or_default() {
            for ea in r.children.iter().filter(|c| c.name == "ExtendedAttribute") {
                let Some(fid) = ea.int("FieldID").and_then(|f| u32::try_from(f).ok()) else { continue };
                if numbering.fields_used.insert(fid)
                    && let Some(slot) = codes::slot_of(fid)
                {
                    slot_names.push((fid, slot.field_name()));
                }
            }
        }
    }
    for f in &here.custom_fields {
        let Some(key) = keys.get(&(Kind::CustomField, f.id.0)) else { continue };
        if let Some((fid, _)) = slot_names.iter().find(|(_, n)| format!("field:{}", update::name_in_key(n)) == *key) {
            numbering.fields.insert(f.id, *fid);
        }
    }
    // Fields the plan took in and has since deleted: gone from the file too (definition and values).
    let plan_fields: HashSet<u32> = here.custom_fields.iter().map(|f| f.id.0).collect();
    let fields_removed: HashSet<String> = slot_names
        .iter()
        .filter(|(_, n)| {
            base.items.get(&format!("field:{}", update::name_in_key(n))).is_some_and(|i| i.taken && !plan_fields.contains(&i.id))
        })
        .map(|(fid, _)| fid.to_string())
        .collect();
    let removed_value = |p: &Part| p.name == "ExtendedAttribute" && p.field("FieldID").is_some_and(|f| fields_removed.contains(f));

    // The plan in the file's numbering, written as Project XML.
    let mut numbered = here.clone();
    numbered.project_xml = None;
    update::remap(&mut numbered, &maps);
    let (new_text, notes) = super::write::export_with(&numbered, &numbering);
    let (new_root, _) = outline(&new_text)?;

    // Which records the plan changed (also those the link did not know), by unique id.
    let in_base = |kind: Kind, id: u32| keys.get(&(kind, id)).is_some_and(|k| base.items.get(k).is_some_and(|i| i.taken && i.id == id));
    let changed_uids = |kind: Kind, uid: &dyn Fn(u32) -> Option<i64>| -> HashSet<i64> {
        changed.items.iter().filter(|(k, _)| *k == kind).filter_map(|(_, id)| uid(*id)).collect()
    };
    let mut tasks_changed = changed_uids(Kind::Task, &|id| uid_of_task.get(&id).copied());
    tasks_changed.extend(here.tasks.iter().filter(|t| !in_base(Kind::Task, t.id.0)).filter_map(|t| uid_of_task.get(&t.id.0).copied()));
    let mut resources_changed = changed_uids(Kind::Resource, &|id| uid_of_resource.get(&id).copied());
    resources_changed
        .extend(here.resources.iter().filter(|r| !in_base(Kind::Resource, r.id.0)).filter_map(|r| uid_of_resource.get(&r.id.0).copied()));
    let mut assignments_changed = changed_uids(Kind::Assignment, &|id| uid_of_assignment.get(&id).copied());
    assignments_changed.extend(
        here.assignments.iter().filter(|a| !in_base(Kind::Assignment, a.id.0)).filter_map(|a| uid_of_assignment.get(&a.id.0).copied()),
    );
    let mut calendars_changed = changed_uids(Kind::Calendar, &|id| uid_of_calendar.get(&id).copied());
    calendars_changed
        .extend(here.calendars.iter().filter(|c| !in_base(Kind::Calendar, c.id.0)).filter_map(|c| uid_of_calendar.get(&c.id.0).copied()));
    let resource_calendars_changed: HashSet<i64> = here
        .resources
        .iter()
        .filter(|r| uid_of_resource.get(&r.id.0).is_some_and(|u| resources_changed.contains(u)))
        .filter_map(|r| numbering.resource_calendars.get(&r.id).copied())
        .collect();
    // Removed: what the link knows the plan took in and no longer has.
    let removed = |prefix: &str, still: &HashSet<i64>| -> HashSet<i64> {
        base.items
            .iter()
            .filter(|(_, i)| i.taken)
            .filter_map(|(k, _)| k.strip_prefix(prefix)?.parse::<i64>().ok())
            .filter(|uid| !still.contains(uid))
            .collect()
    };
    let (tasks_removed, resources_removed) = (removed("task:", &task_uids_in_plan), removed("resource:", &resource_uids_in_plan));

    // Custom field ids PlanCraft writes: the plan's fields' slots, and the interim plans'.
    let mut owned_fids: HashSet<String> = HashSet::new();
    if let Some(defs) = new_root.child("ExtendedAttributes") {
        for d in &defs.children {
            if let Some(f) = d.value("FieldID") {
                owned_fids.insert(f.to_string());
            }
        }
    }
    // The file's Critical Chain fields too: values the plan no longer has go from the records
    // it rewrites.
    owned_fids.extend(chain_slots.iter().map(u32::to_string));
    for n in 1..=10u8 {
        if let Some((s, f)) = codes::interim_ids(n) {
            owned_fids.insert(s.to_string());
            owned_fids.insert(f.to_string());
        }
    }
    // A link is PlanCraft's when it joins two tasks of the plan (or one it removes); a link to a
    // task in another project, or to one the plan did not take in, is the file's.
    let link_owned = |p: &Part| {
        p.field("CrossProject").is_none_or(|v| v != "1")
            && p.field("PredecessorUID")
                .and_then(|v| v.parse::<i64>().ok())
                .is_some_and(|u| task_uids_in_plan.contains(&u) || tasks_removed.contains(&u))
    };
    let baseline_number = |p: &Part| p.field("Number").map(str::to_string).unwrap_or_default();
    let merge_task = |op: &Rec, np: &Rec| -> Rec {
        // A baseline is rewritten only when the plan's differs; one the plan does not hold (the
        // importer reads only those with dates) is the file's.
        let new_numbers: HashSet<String> = np.parts.iter().filter(|p| p.name == "Baseline").map(baseline_number).collect();
        let dated: HashSet<String> = op
            .parts
            .iter()
            .filter(|p| p.name == "Baseline" && p.field("Start").is_some() && p.field("Finish").is_some())
            .map(baseline_number)
            .collect();
        let same: HashSet<String> = op
            .parts
            .iter()
            .filter(|p| p.name == "Baseline")
            .filter(|o| {
                np.parts.iter().filter(|n| n.name == "Baseline" && baseline_number(n) == baseline_number(o)).any(|n| {
                    ["Start", "Finish", "Duration", "Work", "Cost"].iter().all(|f| match (o.field(f), n.field(f)) {
                        (Some(a), Some(b)) => same_value(a, b),
                        (None, None) => true,
                        _ => false,
                    })
                })
            })
            .map(baseline_number)
            .collect();
        let owns = |p: &Part| match p.name.as_str() {
            "PredecessorLink" => link_owned(p),
            "ExtendedAttribute" => p.field("FieldID").is_some_and(|f| owned_fids.contains(f)),
            "Baseline" => {
                let n = baseline_number(p);
                !same.contains(&n) && (new_numbers.contains(&n) || dated.contains(&n))
            }
            name => TASK_OWNED.contains(&name),
        };
        let mut r = merge(&op.parts, &np.parts, &owns, TASK_ORDER);
        if differs(&op.parts, &np.parts, TASK_WORK) {
            r.retain(|p| p.name != "TimephasedData");
        }
        Rec::built(r)
    };

    // Tasks: in the plan's order; the file's tasks the plan did not take in after the task they
    // followed; the project summary task first.
    let new_tasks: Vec<(i64, Rec)> = records(&new_text, &new_root, "Tasks").into_iter().filter(|(u, _)| *u != 0).collect();
    let task_nodes: Vec<&Node> = root.child("Tasks").map(|c| c.children.iter().collect()).unwrap_or_default();
    let orig_tasks: HashMap<i64, &Rec> = file_tasks.iter().filter(|(u, _)| *u > 0).map(|(u, p)| (*u, p)).collect();
    // A task whose Critical Chain values differ from the file's is rewritten too (whether it is
    // on the critical chain is the plan's record, not the task's).
    let chain_fids: HashSet<String> = chain_slots
        .iter()
        .map(u32::to_string)
        .chain(new_root.child("ExtendedAttributes").into_iter().flat_map(|d| d.children.iter()).filter_map(|d| {
            let fid = d.int("FieldID").and_then(|f| u32::try_from(f).ok())?;
            let slot = codes::slot_of(fid)?;
            super::chain::ChainField::of(d.value("Alias")?, slot.kind).map(|_| fid.to_string())
        }))
        .collect();
    let chain_values = |r: &Rec| -> HashMap<String, String> {
        r.parts
            .iter()
            .filter(|p| p.name == "ExtendedAttribute")
            .filter_map(|p| {
                let fid = p.field("FieldID").filter(|f| chain_fids.contains(*f))?;
                Some((fid.to_string(), p.field("Value").unwrap_or_default().to_string()))
            })
            .collect()
    };
    let same_chain_value = |a: &str, b: &str| {
        same_value(a, b)
            || matches!((codes::duration_of(a), codes::duration_of(b)), (Some(x), Some(y)) if x == y)
            || matches!((codes::datetime_of(a), codes::datetime_of(b)), (Some(x), Some(y)) if x == y)
    };
    for (u, np) in &new_tasks {
        let Some(op) = orig_tasks.get(u) else { continue };
        let (was, now) = (chain_values(op), chain_values(np));
        if was.len() != now.len() || was.iter().any(|(f, v)| now.get(f).is_none_or(|n| !same_chain_value(v, n))) {
            tasks_changed.insert(*u);
        }
    }
    let mut tasks: Vec<(i64, Rec)> = Vec::new();
    for (u, np) in &new_tasks {
        let rec = match orig_tasks.get(u) {
            Some(op) if tasks_changed.contains(u) => merge_task(op, np),
            // Unchanged: as the file has it, at its level in the plan's outline.
            Some(op) => {
                let mut r = (*op).clone();
                if let Some(level) = value(&np.parts, "OutlineLevel") {
                    r.set("OutlineLevel", level, TASK_ORDER);
                }
                r
            }
            None => np.clone(),
        };
        tasks.push((*u, rec));
    }
    let placed: HashSet<i64> = tasks.iter().map(|(u, _)| *u).collect();
    // The file's other task records (not the plan's, not removed), by their place in the file.
    let mut kept_records: Vec<(usize, Rec)> = Vec::new();
    let mut summary: Option<Rec> = None;
    for (i, ((u, rec), node)) in file_tasks.iter().zip(&task_nodes).enumerate() {
        if !is_task(node) && *u == 0 && summary.is_none() {
            summary = Some(rec.clone());
        } else if !placed.contains(u) && !(is_task(node) && tasks_removed.contains(u)) {
            kept_records.push((i, rec.clone()));
        }
    }
    let file_pos: HashMap<i64, usize> = file_tasks.iter().enumerate().filter(|(_, (u, _))| *u > 0).map(|(i, (u, _))| (*u, i)).collect();
    // Each kept record goes after the nearest record before it in the file that is placed.
    let mut order: Vec<Rec> = Vec::new();
    let mut after_task: HashMap<usize, Vec<Rec>> = HashMap::new();
    let placed_pos: Vec<(usize, i64)> = tasks.iter().filter_map(|(u, _)| file_pos.get(u).map(|p| (*p, *u))).collect();
    let mut placed_sorted = placed_pos;
    placed_sorted.sort_unstable();
    let index_of: HashMap<i64, usize> = tasks.iter().enumerate().map(|(i, (u, _))| (*u, i)).collect();
    let mut front: Vec<Rec> = Vec::new();
    for (i, rec) in kept_records {
        let anchor = placed_sorted.partition_point(|(p, _)| *p < i).checked_sub(1).and_then(|k| placed_sorted.get(k)).map(|(_, u)| *u);
        match anchor.and_then(|a| index_of.get(&a).copied()) {
            Some(at) => after_task.entry(at).or_default().push(rec),
            None => front.push(rec),
        }
    }
    order.extend(front);
    for (at, (_, rec)) in tasks.into_iter().enumerate() {
        order.push(rec);
        if let Some(more) = after_task.remove(&at) {
            order.extend(more);
        }
    }
    let mut task_records: Vec<Rec> = summary.into_iter().collect();
    let has_summary = !task_records.is_empty();
    task_records.extend(order);
    // Row numbers over the order written, and outline numbers over its tasks (blank rows have
    // none).
    let outlined: Vec<bool> = task_records.iter().map(|r| int(&r.parts, "OutlineLevel").is_some()).collect();
    let levels: Vec<i64> = task_records.iter().skip(usize::from(has_summary)).filter_map(|r| int(&r.parts, "OutlineLevel")).collect();
    let mut numbers = outline_numbers(&levels).into_iter();
    for (i, r) in task_records.iter_mut().enumerate().skip(usize::from(has_summary)) {
        r.set("ID", i.saturating_add(1).saturating_sub(usize::from(has_summary)), TASK_ORDER);
        if outlined.get(i).copied().unwrap_or(false)
            && let Some(n) = numbers.next()
        {
            r.set("OutlineNumber", n, TASK_ORDER);
        }
    }
    for r in &mut task_records {
        r.drop_parts(&removed_value);
    }
    let task_uids: HashSet<i64> = task_records.iter().filter_map(|r| int(&r.parts, "UID")).collect();

    // Resources: likewise.
    let new_resources = records(&new_text, &new_root, "Resources");
    let resource_nodes: Vec<&Node> = root.child("Resources").map(|c| c.children.iter().collect()).unwrap_or_default();
    let orig_resources: HashMap<i64, &Rec> = file_resources.iter().filter(|(u, _)| *u > 0).map(|(u, p)| (*u, p)).collect();
    let resource_owns = |p: &Part| RESOURCE_OWNED.contains(&p.name.as_str());
    let mut resource_records: Vec<Rec> = Vec::new();
    let mut placed = HashSet::new();
    let mut leading: Vec<Rec> = Vec::new();
    for ((u, rec), node) in file_resources.iter().zip(&resource_nodes) {
        if !is_resource(node) && *u == 0 {
            leading.push(rec.clone());
        }
    }
    let has_leading = leading.len();
    resource_records.extend(leading);
    for (u, np) in &new_resources {
        placed.insert(*u);
        resource_records.push(match orig_resources.get(u) {
            Some(op) if resources_changed.contains(u) => Rec::built(merge(&op.parts, &np.parts, &resource_owns, RESOURCE_ORDER)),
            Some(op) => (*op).clone(),
            None => np.clone(),
        });
    }
    for ((u, p), node) in file_resources.iter().zip(&resource_nodes) {
        let leading = !is_resource(node) && *u == 0;
        if !leading && !placed.contains(u) && !(is_resource(node) && resources_removed.contains(u)) {
            resource_records.push(p.clone());
        }
    }
    for (i, r) in resource_records.iter_mut().skip(has_leading).enumerate() {
        r.set("ID", i.saturating_add(1), RESOURCE_ORDER);
    }
    for r in &mut resource_records {
        r.drop_parts(&removed_value);
    }
    let resource_uids: HashSet<i64> = resource_records.iter().filter_map(|r| int(&r.parts, "UID")).collect();

    // Assignments: the file's, merged where the plan changed them, without those the plan
    // deleted or whose task or resource is gone; then the plan's new ones.
    let new_assignments: HashMap<i64, Rec> = records(&new_text, &new_root, "Assignments").into_iter().collect();
    let plan_pairs: HashSet<(i64, i64)> = here
        .assignments
        .iter()
        .filter_map(|a| Some((uid_of_task.get(&a.task.0).copied()?, uid_of_resource.get(&a.resource.0).copied()?)))
        .collect();
    let known_pairs: HashSet<(i64, i64)> = base
        .items
        .iter()
        .filter(|(_, i)| i.taken)
        .filter_map(|(k, _)| {
            let (t, r) = k.strip_prefix("assignment:")?.split_once('/')?;
            Some((t.parse().ok()?, r.parse().ok()?))
        })
        .collect();
    let assignment_owns = |p: &Part| ASSIGNMENT_OWNED.contains(&p.name.as_str());
    let mut assignment_records: Vec<Rec> = Vec::new();
    let mut placed = HashSet::new();
    for (u, op) in &file_assignments {
        let (t, r) = (int(&op.parts, "TaskUID").unwrap_or(-1), int(&op.parts, "ResourceUID").unwrap_or(-1));
        match new_assignments.get(u) {
            Some(np) => {
                placed.insert(*u);
                if assignments_changed.contains(u) {
                    let mut m = merge(&op.parts, &np.parts, &assignment_owns, ASSIGNMENT_ORDER);
                    if differs(&op.parts, &np.parts, ASSIGNMENT_WORK) {
                        m.retain(|p| p.name != "TimephasedData");
                    }
                    assignment_records.push(Rec::built(m));
                } else {
                    assignment_records.push(op.clone());
                }
            }
            None => {
                let deleted = known_pairs.contains(&(t, r)) && !plan_pairs.contains(&(t, r));
                let orphan = !task_uids.contains(&t) || (r >= 0 && !resource_uids.contains(&r));
                if !deleted && !orphan {
                    assignment_records.push(op.clone());
                }
            }
        }
    }
    let mut new_list: Vec<(&i64, &Rec)> = new_assignments.iter().filter(|(u, _)| !placed.contains(*u)).collect();
    new_list.sort_by_key(|(u, _)| **u);
    assignment_records.extend(new_list.into_iter().map(|(_, p)| p.clone()));
    for r in &mut assignment_records {
        r.drop_parts(&removed_value);
    }

    // Calendars: merged where the plan changed them; the file's others kept; new ones added
    // only when something refers to them.
    let new_calendars: Vec<(i64, Rec)> = records(&new_text, &new_root, "Calendars");
    let new_by_uid: HashMap<i64, &Rec> = new_calendars.iter().map(|(u, r)| (*u, r)).collect();
    let base_owns = |p: &Part| BASE_CALENDAR_OWNED.contains(&p.name.as_str());
    let derived_owns = |p: &Part| RESOURCE_CALENDAR_OWNED.contains(&p.name.as_str());
    let mut calendar_records: Vec<Rec> = Vec::new();
    let mut placed = HashSet::new();
    for (u, op) in &file_calendars {
        match new_by_uid.get(u) {
            Some(np) if is_base(op) && calendars_changed.contains(u) => {
                calendar_records.push(Rec::built(merge(&op.parts, &np.parts, &base_owns, CALENDAR_ORDER)))
            }
            Some(np) if !is_base(op) && resource_calendars_changed.contains(u) => {
                calendar_records.push(Rec::built(merge(&op.parts, &np.parts, &derived_owns, CALENDAR_ORDER)))
            }
            _ => calendar_records.push(op.clone()),
        }
        placed.insert(*u);
    }
    let mut referred: HashSet<i64> = HashSet::new();
    for r in task_records.iter().chain(&resource_records) {
        if let Some(c) = int(&r.parts, "CalendarUID") {
            referred.insert(c);
        }
    }
    let new_root_parts = parts(&new_text, &new_root);
    let root_parts = parts(&text, &root);
    for p in root_parts.iter().chain(&new_root_parts) {
        if p.name == "CalendarUID"
            && let Ok(c) = p.text.parse::<i64>()
        {
            referred.insert(c);
        }
    }
    // Calendars a new one is based on are needed too.
    let mut adding: Vec<&Rec> = Vec::new();
    loop {
        let before = adding.len();
        for (u, r) in &new_calendars {
            if !placed.contains(u) && referred.contains(u) && !adding.iter().any(|a| int(&a.parts, "UID") == Some(*u)) {
                adding.push(r);
                if let Some(b) = int(&r.parts, "BaseCalendarUID") {
                    referred.insert(b);
                }
            }
        }
        if adding.len() == before {
            break;
        }
    }
    adding.sort_by_key(|r| int(&r.parts, "UID").unwrap_or(0));
    calendar_records.extend(adding.into_iter().cloned());

    // Custom field definitions: a field renamed in the plan gets its new name; new ones are added.
    let renamed: HashSet<String> = here
        .custom_fields
        .iter()
        .filter(|f| changed.items.contains(&(Kind::CustomField, f.id.0)))
        .filter_map(|f| numbering.fields.get(&f.id).map(|fid| fid.to_string()))
        .collect();
    let new_defs: Vec<Rec> =
        new_root.child("ExtendedAttributes").map(|d| d.children.iter().map(|c| Rec::of(&new_text, c)).collect()).unwrap_or_default();
    let orig_defs: Vec<Rec> =
        root.child("ExtendedAttributes").map(|d| d.children.iter().map(|c| Rec::of(&text, c)).collect()).unwrap_or_default();
    let alias = |p: &Part| p.name == "Alias";
    let mut def_records: Vec<Rec> = Vec::new();
    let mut placed = HashSet::new();
    for op in &orig_defs {
        let fid = value(&op.parts, "FieldID").unwrap_or_default().to_string();
        if fields_removed.contains(&fid) {
            placed.insert(fid);
            continue;
        }
        match new_defs.iter().find(|n| value(&n.parts, "FieldID") == Some(fid.as_str())) {
            Some(np) if renamed.contains(&fid) => def_records.push(Rec::built(merge(&op.parts, &np.parts, &alias, FIELD_ORDER))),
            _ => def_records.push(op.clone()),
        }
        placed.insert(fid);
    }
    def_records.extend(new_defs.iter().filter(|n| !placed.contains(value(&n.parts, "FieldID").unwrap_or_default())).cloned());

    // The document: the file's root, its values merged where the plan changed its own, the
    // collections rebuilt, everything else as it was.
    let built: Vec<(&str, String, bool)> = vec![
        ("ExtendedAttributes", collection_xml("ExtendedAttributes", "ExtendedAttribute", &def_records), !def_records.is_empty()),
        ("Calendars", collection_xml("Calendars", "Calendar", &calendar_records), !calendar_records.is_empty()),
        ("Tasks", collection_xml("Tasks", "Task", &task_records), !task_records.is_empty()),
        ("Resources", collection_xml("Resources", "Resource", &resource_records), !resource_records.is_empty()),
        ("Assignments", collection_xml("Assignments", "Assignment", &assignment_records), !assignment_records.is_empty()),
    ];
    let plan_owns = |p: &Part| changed.plan && PROJECT_OWNED.contains(&p.name.as_str());
    let mut top = merge(&root_parts, &new_root_parts, &plan_owns, PROJECT_ORDER);
    for (name, xml, any) in built {
        let part = Part { name: name.to_string(), xml, text: String::new(), fields: Vec::new() };
        match top.iter_mut().find(|p| p.name == name) {
            Some(p) => *p = part,
            None if any => place(&mut top, name, vec![part], PROJECT_ORDER),
            None => {}
        }
    }
    let start_tag = text.get(root.outer.start..root.inner.start).unwrap_or("<Project>");
    let end_tag = text.get(root.inner.end..root.outer.end).unwrap_or("</Project>");
    let mut out = prolog(text.get(..root.outer.start).unwrap_or_default());
    out.push_str(start_tag);
    for p in &top {
        out.push_str("\n  ");
        out.push_str(&p.xml);
    }
    out.push('\n');
    out.push_str(end_tag);
    out.push_str(text.get(root.outer.end..).unwrap_or_default());

    // Read back: the file as written must hold the plan; the link to it; what changes in it.
    let (after, _) = super::from_xml(&out, &here.name).map_err(|e| format!("PlanCraft wrote a file it could not read back ({e})"))?;
    let mut uids: HashMap<String, (u32, bool)> = HashMap::new();
    for (prefix, map) in [("task:", &uid_of_task), ("resource:", &uid_of_resource)] {
        for (id, uid) in map {
            uids.insert(format!("{prefix}{uid}"), (*id, true));
        }
    }
    for (k, i) in &base.items {
        if (k.starts_with("task:") || k.starts_with("resource:")) && !i.taken {
            uids.entry(k.clone()).or_insert((i.id, false));
        }
    }
    let read_back = update::verify_saved(here, &proj, &after, &uids).map_err(|e| e.to_string())?;
    let new_link = update::link_for_saved(here, &after, &uids, source).map_err(|e| e.to_string())?;
    let mut now = file.clone();
    now.project_xml = Some(std::sync::Arc::new(update::link_for_import(&file, source)));
    // The file read is already only what Project XML carries: its own projection.
    let diff = update::prepare_in(&now, &file, after, source, Vec::new(), &[]).map_err(|e| e.to_string())?;
    Ok(SaveBack {
        source: source.to_string(),
        diff,
        before: file,
        notes,
        read_back,
        xml: out,
        link: new_link,
        read: fnv(bytes),
        plan: plan_print(here),
    })
}

/// Reads a file (bounded, never blocking on a FIFO).
pub fn read_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let file =
        crate::io::open_regular(path, false, crate::io::Links::Follow).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(crate::limits::MAX_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > crate::limits::MAX_FILE_BYTES {
        return Err(format!("{} is larger than PlanCraft opens", path.display()));
    }
    Ok(bytes)
}

/// The file a plan is linked to, when Save Back may read it there: an absolute path.
pub fn linked_file(here: &Project) -> Result<std::path::PathBuf, Refused> {
    let link = here.project_xml.as_deref().ok_or_else(|| update_first("the plan isn't linked to a Microsoft Project XML file"))?;
    let path = std::path::PathBuf::from(&link.file);
    if !path.is_absolute() {
        return Err(update_first(
            "the plan's link names its file by a relative path: update from the file first (that links it by its full path)",
        ));
    }
    Ok(path)
}

/// Works out writing `here` back into the file it is linked to (read now).
pub fn prepare_file(here: &Project) -> Result<SaveBack, Refused> {
    let path = linked_file(here)?;
    let bytes = read_file(&path).map_err(update_first)?;
    prepare(here, &path.to_string_lossy(), &bytes)
}

/// Writes a Save Back worked out by [`prepare`] to `target` (the linked file itself, or another
/// path), refusing when the linked file changed since it was read (when it is the one written).
/// Saved atomically.
pub fn write(sb: &SaveBack, target: &std::path::Path) -> Result<(), Refused> {
    let source = std::path::Path::new(&sb.source);
    let same = crate::io::canonical(target).ok().is_some_and(|t| crate::io::canonical(source).ok() == Some(t));
    if same {
        let now = read_file(source)?;
        if fnv(&now) != sb.read {
            return Err(update_first("Microsoft Project changed the file since Save Back read it: update from it first"));
        }
    }
    crate::io::write_atomic(target, sb.xml.as_bytes(), crate::io::Privacy::KeepExisting)
        .map_err(|e| Refused::from(format!("could not write {}: {e}", target.display())))
}

impl Project {
    /// After a Save Back was written to `target`: links the plan to that file as written.
    /// Refused when the plan changed since the Save Back was worked out.
    pub fn link_saved_back(&mut self, sb: &SaveBack, target: &str) -> crate::ops::PlanResult<()> {
        if !sb.worked_out_for(self) {
            return Err(crate::ops::PlanError::Invalid("the plan changed since Save Back was worked out; work it out again".into()));
        }
        let mut link = sb.link.clone();
        link.file = target.to_string();
        self.project_xml = Some(std::sync::Arc::new(link));
        Ok(())
    }
}
