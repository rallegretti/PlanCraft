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
use crate::ids::IdCounters;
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
    "Baseline",
];

/// What every task record gets, changed or not: its place.
const TASK_PLACE: &[&str] = &["ID", "OutlineNumber", "OutlineLevel"];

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
    "CalendarUID",
    "Notes",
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
}

/// Elements kept: the root, its children, records, their children and theirs.
const KEPT_DEPTH: usize = 5;

/// Reads the outline of an MSPDI document (bounded as the importer is).
fn outline(text: &str) -> Result<Node, String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    let mut stack: Vec<Node> = Vec::new();
    let mut depth = 0usize;
    let mut total = 0usize;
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
                        Some(parent) => {
                            parent.children.push(node);
                        }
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
    root.ok_or_else(|| "the file ended before the end of the Project element".into())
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

    /// Sets the value `name`: in place in the file's text when it has the element, else where
    /// the schema puts it (the record is then written from its parts).
    fn set(&mut self, name: &str, v: impl std::fmt::Display, order: &[&str]) {
        let leaf = Part::leaf(name, v);
        match self.parts.iter_mut().find(|p| p.name == name) {
            Some(p) if same_value(&p.text, &leaf.text) => {}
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

// ---------------------------------------------------------------------------
// Saving back
// ---------------------------------------------------------------------------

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
    /// Values the file, read back, would give differently than the plan holds them (should be
    /// none).
    pub read_back: Vec<String>,
    /// The file as it will be written.
    pub xml: String,
    link: super::XmlLink,
    /// A fingerprint of the file as read: the write is refused if it changed since.
    read: u64,
    /// The plan's id counters when worked out (linking a plan that changed since is refused).
    ids: IdCounters,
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

    /// Whether it was worked out for `p` as it is (the plan has not changed since in a way that
    /// matters to linking it).
    pub fn worked_out_for(&self, p: &Project) -> bool {
        p.ids == self.ids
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

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// The text before the root element, declaring UTF-8 (the file is written in UTF-8 whatever it
/// was read in).
fn prolog(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let Some(at) = lower.find("encoding=") else { return text.to_string() };
    let quote_at = at.saturating_add("encoding=".len());
    let Some(q) = text.get(quote_at..quote_at.saturating_add(1)) else { return text.to_string() };
    if q != "\"" && q != "'" {
        return text.to_string();
    }
    let rest = text.get(quote_at.saturating_add(1)..).unwrap_or_default();
    let Some(end) = rest.find(q) else { return text.to_string() };
    let (Some(head), Some(tail)) = (text.get(..quote_at), rest.get(end..)) else { return text.to_string() };
    format!("{head}{q}UTF-8{tail}")
}

/// Works out writing `here` back into the Project XML file it is linked to (`source`, read as
/// `bytes`). Refused, with the reason, when the plan is not linked to the file or the file
/// changed since the plan was last updated from it.
pub fn prepare(here: &Project, source: &str, bytes: &[u8]) -> Result<SaveBack, String> {
    let text = super::decode(bytes).ok_or("the file is not UTF-8 or UTF-16 text")?;
    let text = text.trim_start_matches('\u{feff}').to_string();
    let (file, file_notes) = super::from_xml(&text, &here.name)?;
    // The plan passed through Project XML once (the slow part), for every comparison below.
    let proj = update::projection(here).map_err(|e| e.to_string())?;
    let u = update::prepare_in(here, &proj, file.clone(), source, file_notes, &[]).map_err(|e| e.to_string())?;
    if !u.linked {
        return Err("the plan isn't linked to this file: update from it first (that links it), so Save Back knows which of its items are the plan's".into());
    }
    if !u.changes.is_empty() {
        return Err(format!(
            "the file changed in Project since the plan was last updated from it ({}): update from it first, so those changes aren't overwritten",
            plural(u.changes.len(), "change", "changes")
        ));
    }
    let link = here.project_xml.as_deref().ok_or("the plan isn't linked to a Project XML file")?;
    let base = Base::read(link);
    let changed = update::here_changes(&proj, &base).map_err(|e| e.to_string())?;
    let root = outline(&text)?;

    // The file's numbering of the plan's items, and fresh numbers for the plan's new ones.
    let key_id = |prefix: &str| {
        base.items
            .iter()
            .filter_map(|(k, i)| Some((k.strip_prefix(prefix)?.parse::<i64>().ok()?, i)))
            .map(|(uid, i)| (i.id, (uid, i.taken)))
            .collect::<Vec<_>>()
    };
    let plan_tasks: HashSet<u32> = here.tasks.iter().map(|t| t.id.0).collect();
    let plan_resources: HashSet<u32> = here.resources.iter().map(|r| r.id.0).collect();
    let file_tasks = records(&text, &root, "Tasks");
    let file_resources = records(&text, &root, "Resources");
    let file_assignments = records(&text, &root, "Assignments");
    let file_calendars = records(&text, &root, "Calendars");
    let mut maps = Maps::default();
    let mut uid_of_task: HashMap<u32, i64> = HashMap::new();
    let mut uid_of_resource: HashMap<u32, i64> = HashMap::new();
    for (kind, prefix, plan, file_recs, uid_of) in [
        (Kind::Task, "task:", &plan_tasks, &file_tasks, &mut uid_of_task),
        (Kind::Resource, "resource:", &plan_resources, &file_resources, &mut uid_of_resource),
    ] {
        for (id, (uid, taken)) in key_id(prefix) {
            if taken && plan.contains(&id) {
                uid_of.insert(id, uid);
            }
        }
        let mut next = file_recs.iter().map(|(u, _)| *u).chain(uid_of.values().copied()).max().unwrap_or(0).max(0);
        let mut ids: Vec<u32> = plan.iter().copied().filter(|id| !uid_of.contains_key(id)).collect();
        ids.sort_unstable();
        for id in ids {
            next = next.saturating_add(1);
            uid_of.insert(id, next);
        }
        for (id, uid) in uid_of.iter() {
            maps.set(kind, *id, u32::try_from(*uid).map_err(|_| "the file's unique ids are out of range")?);
        }
    }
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
    // Calendars: base calendars by the name the link knows them by; resources' own calendars by
    // the resource.
    let is_base = |p: &[Part]| match value(p, "IsBaseCalendar") {
        Some(v) => v == "1" || v.eq_ignore_ascii_case("true"),
        None => int(p, "BaseCalendarUID").is_none_or(|b| b < 0),
    };
    let mut cal_floor = file_calendars.iter().map(|(u, _)| *u).max().unwrap_or(0).max(0);
    let mut uid_of_calendar: HashMap<u32, i64> = HashMap::new();
    for (uid, p) in file_calendars.iter().filter(|(_, p)| is_base(&p.parts)) {
        let key = format!("calendar:{}", update::name_in_key(value(&p.parts, "Name").unwrap_or_default()));
        if let Some(i) = base.items.get(&key).filter(|i| i.taken && here.calendar(crate::ids::CalendarId(i.id)).is_some()) {
            uid_of_calendar.entry(i.id).or_insert(*uid);
        }
    }
    for c in &here.calendars {
        if let std::collections::hash_map::Entry::Vacant(e) = uid_of_calendar.entry(c.id.0) {
            cal_floor = cal_floor.saturating_add(1);
            e.insert(cal_floor);
        }
    }
    for (id, uid) in &uid_of_calendar {
        maps.set(Kind::Calendar, *id, u32::try_from(*uid).map_err(|_| "the file's calendar ids are out of range")?);
    }
    let derived: HashSet<i64> = file_calendars.iter().filter(|(_, p)| !is_base(&p.parts)).map(|(u, _)| *u).collect();
    let mut numbering = Numbering { calendar_floor: cal_floor, ..Numbering::default() };
    let resource_cal: HashMap<i64, i64> =
        file_resources.iter().filter_map(|(uid, p)| Some((*uid, int(&p.parts, "CalendarUID")?))).collect();
    for r in &here.resources {
        if let Some(cal) = uid_of_resource.get(&r.id.0).and_then(|uid| resource_cal.get(uid)).filter(|c| derived.contains(c)) {
            numbering.resource_calendars.insert(r.id, *cal);
        }
    }
    // Custom fields: the slot the file gives the field the link knows by name.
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
            let key = format!("field:{}", update::name_in_key(&name));
            if let Some(i) = base.items.get(&key).filter(|i| i.taken)
                && let Some(f) = here.custom_fields.iter().find(|f| f.id.0 == i.id)
            {
                numbering.fields.insert(f.id, fid);
            }
        }
    }

    // The plan in the file's numbering, written as Project XML.
    let mut numbered = here.clone();
    numbered.project_xml = None;
    update::remap(&mut numbered, &maps);
    let (new_text, notes) = super::write::export_with(&numbered, &numbering);
    let new_root = outline(&new_text)?;

    // Which records the plan changed, by the file's unique ids.
    let uid = |kind: Kind, id: u32| -> Option<i64> {
        match kind {
            Kind::Task => uid_of_task.get(&id).copied(),
            Kind::Resource => uid_of_resource.get(&id).copied(),
            Kind::Assignment => uid_of_assignment.get(&id).copied(),
            Kind::Calendar => uid_of_calendar.get(&id).copied(),
            _ => None,
        }
    };
    let changed_uids =
        |kind: Kind| -> HashSet<i64> { changed.items.iter().filter(|(k, _)| *k == kind).filter_map(|(k, id)| uid(*k, *id)).collect() };
    let (tasks_changed, resources_changed, assignments_changed, calendars_changed) =
        (changed_uids(Kind::Task), changed_uids(Kind::Resource), changed_uids(Kind::Assignment), changed_uids(Kind::Calendar));
    let resource_calendars_changed: HashSet<i64> = here
        .resources
        .iter()
        .filter(|r| uid_of_resource.get(&r.id.0).is_some_and(|u| resources_changed.contains(u)))
        .filter_map(|r| numbering.resource_calendars.get(&r.id).copied())
        .collect();
    // Removed: what the link knows the plan took in and no longer has.
    let removed = |prefix: &str, plan: &HashSet<u32>| -> HashSet<i64> {
        key_id(prefix).into_iter().filter(|(id, (_, taken))| *taken && !plan.contains(id)).map(|(_, (uid, _))| uid).collect()
    };
    let (tasks_removed, resources_removed) = (removed("task:", &plan_tasks), removed("resource:", &plan_resources));

    // Custom field ids PlanCraft writes: the plan's fields' slots, and the interim plans'.
    let mut owned_fids: HashSet<String> = HashSet::new();
    if let Some(defs) = new_root.child("ExtendedAttributes") {
        for d in &defs.children {
            if let Some(f) = d.value("FieldID") {
                owned_fids.insert(f.to_string());
            }
        }
    }
    for n in 1..=10u8 {
        if let Some((s, f)) = codes::interim_ids(n) {
            owned_fids.insert(s.to_string());
            owned_fids.insert(f.to_string());
        }
    }
    let task_owns = |p: &Part| match p.name.as_str() {
        "PredecessorLink" => p.field("CrossProject").is_none_or(|v| v != "1"),
        "ExtendedAttribute" => p.field("FieldID").is_some_and(|f| owned_fids.contains(f)),
        name => TASK_OWNED.contains(&name),
    };

    // Tasks: in the plan's order; the file's tasks the plan did not take in after the task they
    // followed; the project summary task (unique id 0) first.
    let new_tasks: Vec<(i64, Rec)> = records(&new_text, &new_root, "Tasks").into_iter().filter(|(u, _)| *u != 0).collect();
    let orig_tasks: HashMap<i64, &Rec> = file_tasks.iter().map(|(u, p)| (*u, p)).collect();
    let mut tasks: Vec<(i64, Rec)> = Vec::new();
    for (u, np) in &new_tasks {
        let rec = match orig_tasks.get(u) {
            Some(op) if tasks_changed.contains(u) => {
                let mut r = merge(&op.parts, &np.parts, &task_owns, TASK_ORDER);
                if differs(&op.parts, &np.parts, TASK_WORK) {
                    r.retain(|p| p.name != "TimephasedData");
                }
                Rec::built(r)
            }
            // Unchanged: as the file has it, in its new place.
            Some(op) => {
                let mut r = (*op).clone();
                for name in TASK_PLACE.iter().filter(|n| **n != "ID") {
                    if let Some(v) = value(&np.parts, name) {
                        r.set(name, v, TASK_ORDER);
                    }
                }
                r
            }
            None => np.clone(),
        };
        tasks.push((*u, rec));
    }
    let placed: HashSet<i64> = tasks.iter().map(|(u, _)| *u).collect();
    let file_order: Vec<i64> = file_tasks.iter().map(|(u, _)| *u).collect();
    let kept: Vec<i64> = file_order.iter().copied().filter(|u| *u != 0 && !placed.contains(u) && !tasks_removed.contains(u)).collect();
    let mut seq: Vec<i64> = tasks.iter().map(|(u, _)| *u).collect();
    insert_after(&mut seq, &kept, &file_order);
    let mut by_uid: HashMap<i64, Rec> = tasks.into_iter().collect();
    for u in &kept {
        if let Some(p) = orig_tasks.get(u) {
            by_uid.insert(*u, (*p).clone());
        }
    }
    let mut task_records: Vec<Rec> = Vec::new();
    if let Some(p) = orig_tasks.get(&0) {
        task_records.push((*p).clone());
    }
    for u in &seq {
        if let Some(r) = by_uid.remove(u) {
            task_records.push(r);
        }
    }
    let summary = usize::from(orig_tasks.contains_key(&0));
    for (i, r) in task_records.iter_mut().enumerate() {
        if int(&r.parts, "UID") != Some(0) {
            r.set("ID", i.saturating_add(1).saturating_sub(summary), TASK_ORDER);
        }
    }
    let task_uids: HashSet<i64> = task_records.iter().filter_map(|r| int(&r.parts, "UID")).collect();

    // Resources: likewise.
    let new_resources = records(&new_text, &new_root, "Resources");
    let orig_resources: HashMap<i64, &Rec> = file_resources.iter().map(|(u, p)| (*u, p)).collect();
    let resource_owns = |p: &Part| RESOURCE_OWNED.contains(&p.name.as_str());
    let mut resource_records: Vec<Rec> = Vec::new();
    if let Some(p) = orig_resources.get(&0) {
        resource_records.push((*p).clone());
    }
    let mut placed = HashSet::new();
    for (u, np) in &new_resources {
        placed.insert(*u);
        resource_records.push(match orig_resources.get(u) {
            Some(op) if resources_changed.contains(u) => Rec::built(merge(&op.parts, &np.parts, &resource_owns, RESOURCE_ORDER)),
            Some(op) => (*op).clone(),
            None => np.clone(),
        });
    }
    for (u, p) in &file_resources {
        if *u != 0 && !placed.contains(u) && !resources_removed.contains(u) {
            resource_records.push(p.clone());
        }
    }
    let summary = usize::from(orig_resources.contains_key(&0));
    for (i, r) in resource_records.iter_mut().enumerate() {
        if int(&r.parts, "UID") != Some(0) {
            r.set("ID", i.saturating_add(1).saturating_sub(summary), RESOURCE_ORDER);
        }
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

    // Calendars: merged where the plan changed them; the file's others kept; new ones added.
    let new_calendars: HashMap<i64, Rec> = records(&new_text, &new_root, "Calendars").into_iter().collect();
    let base_owns = |p: &Part| BASE_CALENDAR_OWNED.contains(&p.name.as_str());
    let derived_owns = |p: &Part| RESOURCE_CALENDAR_OWNED.contains(&p.name.as_str());
    let mut calendar_records: Vec<Rec> = Vec::new();
    let mut placed = HashSet::new();
    for (u, op) in &file_calendars {
        match new_calendars.get(u) {
            Some(np) if is_base(&op.parts) && calendars_changed.contains(u) => {
                calendar_records.push(Rec::built(merge(&op.parts, &np.parts, &base_owns, CALENDAR_ORDER)))
            }
            Some(np) if !is_base(&op.parts) && resource_calendars_changed.contains(u) => {
                calendar_records.push(Rec::built(merge(&op.parts, &np.parts, &derived_owns, CALENDAR_ORDER)))
            }
            _ => calendar_records.push(op.clone()),
        }
        placed.insert(*u);
    }
    let mut new_list: Vec<(&i64, &Rec)> = new_calendars.iter().filter(|(u, _)| !placed.contains(*u)).collect();
    new_list.sort_by_key(|(u, _)| **u);
    calendar_records.extend(new_list.into_iter().map(|(_, p)| p.clone()));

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
    let root_parts = parts(&text, &root);
    let new_root_parts = parts(&new_text, &new_root);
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

    // Read back: the link to the file as written, what changes in it, and a check that it holds
    // what the plan does.
    let (after, _) = super::from_xml(&out, &here.name).map_err(|e| format!("PlanCraft wrote a file it could not read back ({e})"))?;
    let mut uids: HashMap<String, (u32, bool)> = HashMap::new();
    for (prefix, map) in [("task:", &uid_of_task), ("resource:", &uid_of_resource)] {
        for (id, uid) in map {
            uids.insert(format!("{prefix}{uid}"), (*id, true));
        }
        for (id, (uid, _)) in key_id(prefix) {
            // Kept in the file but not the plan's: never taken in, or deleted (and so not written).
            uids.entry(format!("{prefix}{uid}")).or_insert((id, false));
        }
    }
    let new_link = update::link_for_saved(here, &after, &uids, source).map_err(|e| e.to_string())?;
    let mut linked = here.clone();
    linked.project_xml = Some(std::sync::Arc::new(new_link.clone()));
    let check = update::prepare_in(&linked, &proj, after.clone(), source, Vec::new(), &[]).map_err(|e| e.to_string())?;
    let read_back: Vec<String> =
        check.changes.iter().take(20).map(|c| format!("{} {}: {}", c.kind.noun(), c.label, c.field_title(&check, here))).collect();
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
        ids: here.ids.clone(),
    })
}

/// Inserts each of `extra` into `seq` after the nearest item before it in `order` that is placed
/// by then (at the start when there is none).
fn insert_after(seq: &mut Vec<i64>, extra: &[i64], order: &[i64]) {
    let at: HashMap<i64, usize> = order.iter().enumerate().map(|(i, u)| (*u, i)).collect();
    for x in extra {
        let anchor = at.get(x).and_then(|i| order.get(..*i)).and_then(|before| before.iter().rev().find(|y| seq.contains(y))).copied();
        let pos = anchor.and_then(|a| seq.iter().position(|y| *y == a)).map_or(0, |p| p.saturating_add(1));
        seq.insert(pos.min(seq.len()), *x);
    }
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

/// Works out writing `here` back into the file it is linked to (read now).
pub fn prepare_file(here: &Project) -> Result<SaveBack, String> {
    let link = here.project_xml.as_deref().ok_or("the plan isn't linked to a Microsoft Project XML file")?;
    let path = std::path::PathBuf::from(&link.file);
    let bytes = read_file(&path)?;
    prepare(here, &link.file, &bytes)
}

/// Writes a Save Back worked out by [`prepare`] to `target` (the linked file itself, or another
/// path), refusing when the linked file changed since it was read. Saved atomically.
pub fn write(sb: &SaveBack, target: &std::path::Path) -> Result<(), String> {
    let now = read_file(std::path::Path::new(&sb.source))?;
    if fnv(&now) != sb.read {
        return Err("the file changed since Save Back read it: work it out again".into());
    }
    crate::io::write_atomic(target, sb.xml.as_bytes(), crate::io::Privacy::KeepExisting)
        .map_err(|e| format!("could not write {}: {e}", target.display()))
}

impl Project {
    /// After a Save Back was written to `target`: links the plan to that file as written.
    /// Refused when the plan changed since the Save Back was worked out.
    pub fn link_saved_back(&mut self, sb: &SaveBack, target: &str) -> crate::ops::PlanResult<()> {
        if self.ids != sb.ids {
            return Err(crate::ops::PlanError::Invalid("the plan changed since Save Back was worked out; work it out again".into()));
        }
        let mut link = sb.link.clone();
        link.file = target.to_string();
        self.project_xml = Some(std::sync::Arc::new(link));
        Ok(())
    }
}
