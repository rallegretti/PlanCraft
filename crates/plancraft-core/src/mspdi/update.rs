//! *Update from Project XML*: brings what changed in a Microsoft Project XML file into a plan.
//!
//! A plan imported from a Project XML file keeps an [`XmlLink`] to it: for every item of the file
//! (each task, resource, assignment, calendar and custom field, and the plan itself) the plan's
//! id for it and a fingerprint of each of its values as the file held them. Updating from the
//! file again:
//!
//! 1. reads the file, and passes the plan itself through Project XML (export, then import), so
//!    both sides hold only what the format carries: what PlanCraft keeps on its own (the Task
//!    Board, views, logged time...) never shows as a change;
//! 2. matches the file's items to the plan's: through the link (Microsoft Project's unique ids),
//!    or, for a file the plan is not linked to, by unique id and name, outline path or name, and
//!    by the pairs the person chose;
//! 3. lists the differences, and with the link's fingerprints says which side changed each: a
//!    value changed only in the file is ticked, one changed on both sides is a conflict left for
//!    the person to settle (unticked: PlanCraft's value stays), one changed only here is kept and
//!    not listed;
//! 4. applies the changes chosen as one edit ([`crate::model::Project::apply_xml_update`]) and
//!    links the plan to the file as it is now, so a change left out is not offered again until
//!    the file changes it once more.
//!
//! Task order and outline levels count as one change ("the outline"); tasks added on one side
//! are placed after the task they follow there.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::dates::DateTime;
use crate::ids::*;
use crate::model::{Project, TaskRef};
use crate::ops::{PlanError, PlanResult};

/// The most items a link records (every list of a plan at its largest, and the plan).
pub const MAX_LINK_ITEMS: usize = crate::limits::MAX_TASKS
    + crate::limits::MAX_RESOURCES
    + crate::limits::MAX_ASSIGNMENTS
    + crate::limits::MAX_CALENDARS
    + crate::custom::MAX_CUSTOM_FIELDS
    + 1;
/// The most values one item of a link records.
pub const MAX_LINK_FIELDS: usize = crate::sync::MAX_ITEM_FIELDS;
/// The longest key or field name a link records.
pub const MAX_LINK_KEY: usize = 200;
/// The longest file path a link records.
pub const MAX_LINK_PATH: usize = 4_096;

/// A plan's link to the Project XML file it was imported or last updated from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct XmlLink {
    /// The file, as an absolute path.
    pub file: String,
    /// When the plan was imported or last updated from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced: Option<DateTime>,
    /// The file's items then, by key (`task:12`, `resource:3`, `assignment:12/3`,
    /// `calendar:standard`, `field:risk`, `plan`): the plan's id for each, and its values'
    /// fingerprints.
    #[serde(default)]
    pub items: BTreeMap<String, LinkItem>,
    /// The file's tasks then, in order: each one's id in the file and outline level.
    #[serde(default)]
    pub order: Vec<(u32, u16)>,
}

/// One item of the file as a link records it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkItem {
    /// The plan's id for it (0: none, the item was not taken in).
    pub id: u32,
    /// A fingerprint of each of its values, by field.
    #[serde(default)]
    pub f: BTreeMap<String, u32>,
}

impl XmlLink {
    /// Keeps a link read from a file within bounds. Returns whether anything was dropped.
    pub fn sanitize(&mut self) -> bool {
        let mut changed = false;
        if self.file.chars().count() > MAX_LINK_PATH {
            self.file = self.file.chars().take(MAX_LINK_PATH).collect();
            changed = true;
        }
        if self.items.len() > MAX_LINK_ITEMS {
            let keep: BTreeMap<String, LinkItem> = std::mem::take(&mut self.items).into_iter().take(MAX_LINK_ITEMS).collect();
            self.items = keep;
            changed = true;
        }
        let before = self.items.len();
        self.items
            .retain(|k, item| k.len() <= MAX_LINK_KEY && item.f.len() <= MAX_LINK_FIELDS && item.f.keys().all(|f| f.len() <= MAX_LINK_KEY));
        changed |= self.items.len() != before;
        if self.order.len() > crate::limits::MAX_TASKS {
            self.order.truncate(crate::limits::MAX_TASKS);
            changed = true;
        }
        changed
    }
}

/// The kinds of items an update compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Plan,
    Calendar,
    CustomField,
    Resource,
    Task,
    Assignment,
}

impl Kind {
    /// The lists compared, in the order they are applied (what others refer to first).
    pub const LISTS: [Kind; 5] = [Kind::Calendar, Kind::CustomField, Kind::Resource, Kind::Task, Kind::Assignment];

    /// The list's field in a saved plan.
    fn list(self) -> &'static str {
        match self {
            Kind::Plan => "",
            Kind::Calendar => "calendars",
            Kind::CustomField => "custom_fields",
            Kind::Resource => "resources",
            Kind::Task => "tasks",
            Kind::Assignment => "assignments",
        }
    }

    /// What one item is called.
    pub fn noun(self) -> &'static str {
        match self {
            Kind::Plan => "plan",
            Kind::Calendar => "calendar",
            Kind::CustomField => "custom field",
            Kind::Resource => "resource",
            Kind::Task => "task",
            Kind::Assignment => "assignment",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Kind::Plan => "plan",
            Kind::Calendar => "calendar",
            Kind::CustomField => "field",
            Kind::Resource => "resource",
            Kind::Task => "task",
            Kind::Assignment => "assignment",
        }
    }

    fn of_key(key: &str) -> Option<Kind> {
        let prefix = key.split(':').next()?;
        [Kind::Plan, Kind::Calendar, Kind::CustomField, Kind::Resource, Kind::Task, Kind::Assignment]
            .into_iter()
            .find(|k| k.prefix() == prefix)
    }
}

/// Which side changed a value since the plan was last updated from the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// The file changed it; this plan did not.
    File,
    /// Both changed it, to different values: the person picks one.
    Both,
    /// Not known: the plan is not linked to this file (or this item was not in it before).
    Unknown,
}

/// What a change does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum What {
    /// One value of an item that both sides have.
    Field { field: String },
    /// An item only the file has.
    Added,
    /// An item the file no longer has.
    Removed,
    /// The order and outline levels of the tasks both sides have.
    Outline { moved: usize },
}

/// One difference between the plan and the file.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    /// Its number in [`Update::changes`] (what choosing it names).
    pub index: usize,
    pub kind: Kind,
    /// The item's id in the plan (a new item's is provisional; 0 for the plan and the outline).
    pub id: u32,
    /// The item's name.
    pub label: String,
    pub what: What,
    pub origin: Origin,
    /// Whether it is ticked to start with.
    pub default: bool,
    /// The value here and in the file (fields only).
    pub here: Option<Value>,
    pub file: Option<Value>,
}

impl Change {
    /// The field's name as people read it.
    pub fn field_title(&self, u: &Update, p: &Project) -> String {
        match &self.what {
            What::Field { field } => field_title(self.kind, field, u, p),
            What::Added => "added".into(),
            What::Removed => "removed".into(),
            What::Outline { .. } => "task order and outline".into(),
        }
    }
}

/// A task the matching left unmatched (for the person to pair).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Unmatched {
    /// Its id in the file (for a file's task) or in the plan.
    pub id: u32,
    pub name: String,
}

/// What updating a plan from a Project XML file would change (see the module docs).
#[derive(Clone, Debug)]
pub struct Update {
    /// The file (as given).
    pub file: String,
    /// Whether the plan is linked to this file (so it is known which side changed what).
    pub linked: bool,
    pub changes: Vec<Change>,
    /// What reading the file noted (what it could not carry over...).
    pub notes: Vec<String>,
    /// The file's tasks not matched to one of the plan's (they come in as new tasks).
    pub new_in_file: Vec<Unmatched>,
    /// The plan's tasks no task of the file was matched to.
    pub unmatched_here: Vec<Unmatched>,
    /// Tasks paired by hand (the file's id, the plan's; `None`: keep it a new task).
    pub pairs: Vec<(u32, Option<u32>)>,
    /// The file's plan in this plan's ids (new items have provisional ones).
    state: Project,
    /// Each item's key in the link, by kind and id in `state`.
    keys: HashMap<(Kind, u32), String>,
    /// The file's ids of its tasks, in order.
    file_tasks: Vec<u32>,
}

impl Update {
    /// The changes ticked to start with.
    pub fn defaults(&self) -> BTreeSet<usize> {
        self.changes.iter().filter(|c| c.default).map(|c| c.index).collect()
    }

    /// The file's plan, in this plan's ids (for showing its values).
    pub fn file_plan(&self) -> &Project {
        &self.state
    }
}

/// What applying an update did.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Applied {
    pub changed: usize,
    pub added: usize,
    pub removed: usize,
    pub outline: bool,
}

impl Applied {
    /// One line for the person.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.changed > 0 {
            parts.push(plural(self.changed, "value changed", "values changed"));
        }
        if self.added > 0 {
            parts.push(plural(self.added, "item added", "items added"));
        }
        if self.removed > 0 {
            parts.push(plural(self.removed, "item removed", "items removed"));
        }
        if self.outline {
            parts.push("task order and outline updated".into());
        }
        if parts.is_empty() { "No changes taken in; the plan is now linked to the file as it is".into() } else { parts.join(", ") }
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

// ---------------------------------------------------------------------------
// Ids and matching
// ---------------------------------------------------------------------------

/// One id map per kind (file or projected ids → this plan's).
#[derive(Default)]
struct Maps(BTreeMap<Kind, HashMap<u32, u32>>);

impl Maps {
    fn get(&self, kind: Kind, id: u32) -> u32 {
        self.0.get(&kind).and_then(|m| m.get(&id)).copied().unwrap_or(id)
    }
    fn set(&mut self, kind: Kind, from: u32, to: u32) {
        self.0.entry(kind).or_default().insert(from, to);
    }
    fn has(&self, kind: Kind, from: u32) -> bool {
        self.0.get(&kind).is_some_and(|m| m.contains_key(&from))
    }
    fn targets(&self, kind: Kind) -> HashSet<u32> {
        self.0.get(&kind).map(|m| m.values().copied().collect()).unwrap_or_default()
    }
}

/// Rewrites every id in `p` (and every reference to one) through `m`.
fn remap(p: &mut Project, m: &Maps) {
    let task = |id: TaskId| TaskId(m.get(Kind::Task, id.0));
    let cal = |id: CalendarId| CalendarId(m.get(Kind::Calendar, id.0));
    let field = |id: CustomFieldId| CustomFieldId(m.get(Kind::CustomField, id.0));
    let res = |id: ResourceId| ResourceId(m.get(Kind::Resource, id.0));
    p.calendar = cal(p.calendar);
    for c in &mut p.calendars {
        c.id = cal(c.id);
    }
    for f in &mut p.custom_fields {
        f.id = field(f.id);
    }
    for r in &mut p.resources {
        r.id = res(r.id);
        r.calendar = r.calendar.map(cal);
    }
    for t in &mut p.tasks {
        t.id = task(t.id);
        for d in &mut t.predecessors {
            if let TaskRef::Local(id) = &mut d.predecessor {
                *id = task(*id);
            }
        }
        for r in &mut t.members {
            if let TaskRef::Local(id) = r {
                *id = task(*id);
            }
        }
        t.calendar = t.calendar.map(cal);
        t.custom = std::mem::take(&mut t.custom).into_iter().map(|(k, v)| (field(k), v)).collect();
    }
    for a in &mut p.assignments {
        a.id = AssignmentId(m.get(Kind::Assignment, a.id.0));
        a.task = task(a.task);
        a.resource = res(a.resource);
    }
    for e in &mut p.time_entries {
        e.task = task(e.task);
        e.resource = res(e.resource);
    }
}

/// A name as matching compares it: spaces collapsed, any case.
fn name_key(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Each task's outline path (its summaries' names and its own), as matching compares it.
fn outline_paths(p: &Project) -> Vec<(u32, String)> {
    let mut open: Vec<(u16, String)> = Vec::new();
    let mut out = Vec::with_capacity(p.tasks.len());
    for t in &p.tasks {
        while open.last().is_some_and(|(l, _)| *l >= t.outline_level) {
            open.pop();
        }
        let own = name_key(&t.name);
        let path = match open.last() {
            Some((_, above)) => format!("{above} › {own}"),
            None => own,
        };
        out.push((t.id.0, path.clone()));
        open.push((t.outline_level, path));
    }
    out
}

/// Pairs items that have the same key and are the only ones with it on both sides.
fn pair_unique(here: &[(u32, String)], file: &[(u32, String)], m: &mut Maps, kind: Kind, taken: &mut HashSet<u32>) {
    let mut by_here: HashMap<&str, Vec<u32>> = HashMap::new();
    for (id, k) in here.iter().filter(|(id, _)| !taken.contains(id)) {
        by_here.entry(k.as_str()).or_default().push(*id);
    }
    let mut by_file: HashMap<&str, Vec<u32>> = HashMap::new();
    for (id, k) in file.iter().filter(|(id, _)| !m.has(kind, *id)) {
        by_file.entry(k.as_str()).or_default().push(*id);
    }
    for (k, ids) in by_file {
        if let ([f], Some([h])) = (ids.as_slice(), by_here.get(k).map(Vec::as_slice))
            && !k.is_empty()
            && taken.insert(*h)
        {
            m.set(kind, *f, *h);
        }
    }
}

/// Pairs items by name, the first unused of each name, in order.
fn pair_by_name(here: &[(u32, String)], file: &[(u32, String)], m: &mut Maps, kind: Kind) {
    let mut taken = m.targets(kind);
    for (f, k) in file {
        if m.has(kind, *f) {
            continue;
        }
        if let Some((h, _)) = here.iter().find(|(h, hk)| hk == k && !taken.contains(h)) {
            taken.insert(*h);
            m.set(kind, *f, *h);
        }
    }
}

/// The id after the largest a plan uses or has handed out for `kind`.
fn first_free(p: &Project, kind: Kind) -> u32 {
    let (counter, used) = match kind {
        Kind::Plan => (0, None),
        Kind::Calendar => (p.ids.calendar, p.calendars.iter().map(|c| c.id.0).max()),
        Kind::CustomField => (p.ids.custom_field, p.custom_fields.iter().map(|c| c.id.0).max()),
        Kind::Resource => (p.ids.resource, p.resources.iter().map(|c| c.id.0).max()),
        Kind::Task => (p.ids.task, p.tasks.iter().map(|c| c.id.0).max()),
        Kind::Assignment => (p.ids.assignment, p.assignments.iter().map(|c| c.id.0).max()),
    };
    counter.max(used.unwrap_or(0)).saturating_add(1)
}

/// The ids of a project's items of one kind, with their names as matching compares them.
fn named(p: &Project, kind: Kind) -> Vec<(u32, String)> {
    match kind {
        Kind::Plan | Kind::Assignment => Vec::new(),
        Kind::Calendar => p.calendars.iter().map(|c| (c.id.0, name_key(&c.name))).collect(),
        Kind::CustomField => p.custom_fields.iter().map(|c| (c.id.0, name_key(&c.name))).collect(),
        Kind::Resource => p.resources.iter().map(|c| (c.id.0, name_key(&c.name))).collect(),
        Kind::Task => p.tasks.iter().map(|c| (c.id.0, name_key(&c.name))).collect(),
    }
}

/// How the file's items were matched to the plan's.
struct Matching {
    maps: Maps,
    /// Each item's key in the link, by kind and id in this plan (provisional for new items).
    keys: HashMap<(Kind, u32), String>,
}

/// Matches `file`'s items to `here`'s. `link`: the plan's link to this file (match through it);
/// otherwise tasks match by id and name, outline path, then name, and the rest by name.
/// `identity`: `file` is `here` passed through Project XML (its task, resource and assignment ids
/// are `here`'s). New items get provisional ids above everything `here` uses.
fn match_items(here: &Project, file: &Project, link: Option<&XmlLink>, pairs: &[(u32, Option<u32>)], identity: bool) -> Matching {
    let mut m = Maps::default();
    let here_tasks: HashSet<u32> = here.tasks.iter().map(|t| t.id.0).collect();
    let mut new_tasks: HashSet<u32> = HashSet::new();

    // Calendars and custom fields: by name, always (the file numbers them as it lists them);
    // one the link knows but the plan does not have keeps the id the link gave it.
    let named_keys = |kind: Kind| {
        let mut seen = HashSet::new();
        named(file, kind)
            .into_iter()
            .map(|(id, name)| {
                let key =
                    if seen.insert(name.clone()) { format!("{}:{name}", kind.prefix()) } else { format!("{}:{name}#{id}", kind.prefix()) };
                (id, key)
            })
            .collect::<Vec<_>>()
    };
    for kind in [Kind::Calendar, Kind::CustomField] {
        pair_by_name(&named(here, kind), &named(file, kind), &mut m, kind);
        if let Some(link) = link {
            let mut taken = m.targets(kind);
            let here_ids: HashSet<u32> = named(here, kind).into_iter().map(|(id, _)| id).collect();
            for (f, key) in named_keys(kind) {
                if let Some(item) = link.items.get(&key)
                    && !m.has(kind, f)
                    && item.id != 0
                    && !here_ids.contains(&item.id)
                    && taken.insert(item.id)
                {
                    m.set(kind, f, item.id);
                }
            }
        }
    }

    // Tasks.
    let mut taken: HashSet<u32> = HashSet::new();
    let file_tasks: HashSet<u32> = file.tasks.iter().map(|t| t.id.0).collect();
    for (f, h) in pairs {
        if !file_tasks.contains(f) {
            continue;
        }
        match h {
            Some(h) if here_tasks.contains(h) && taken.insert(*h) => m.set(Kind::Task, *f, *h),
            None => {
                new_tasks.insert(*f);
            }
            _ => {}
        }
    }
    if identity {
        for t in &file.tasks {
            if here_tasks.contains(&t.id.0) && taken.insert(t.id.0) {
                m.set(Kind::Task, t.id.0, t.id.0);
            }
        }
        let here_resources: HashSet<u32> = here.resources.iter().map(|r| r.id.0).collect();
        for r in &file.resources {
            if here_resources.contains(&r.id.0) {
                m.set(Kind::Resource, r.id.0, r.id.0);
            }
        }
    } else if let Some(link) = link {
        // Through the link: the plan's id for each item it knows, also one no longer here (taken
        // out here, or never taken in), so what refers to it reads the same as last time.
        let mut taken_resources: HashSet<u32> = HashSet::new();
        let file_resources: HashSet<u32> = file.resources.iter().map(|r| r.id.0).collect();
        for (kind, ids) in [(Kind::Task, &file_tasks), (Kind::Resource, &file_resources)] {
            for f in ids {
                if m.has(kind, *f) || (kind == Kind::Task && new_tasks.contains(f)) {
                    continue;
                }
                let used = if kind == Kind::Task { &mut taken } else { &mut taken_resources };
                if let Some(item) = link.items.get(&format!("{}:{f}", kind.prefix()))
                    && item.id != 0
                    && used.insert(item.id)
                {
                    m.set(kind, *f, item.id);
                }
            }
        }
    } else {
        let file_names = named(file, Kind::Task);
        let here_named = named(here, Kind::Task);
        let here_by_id: HashMap<u32, &str> = here_named.iter().map(|(id, n)| (*id, n.as_str())).collect();
        // Same unique id and the same name.
        for (f, n) in &file_names {
            if m.has(Kind::Task, *f) || new_tasks.contains(f) {
                continue;
            }
            if here_by_id.get(f).is_some_and(|h| h == n) && taken.insert(*f) {
                m.set(Kind::Task, *f, *f);
            }
        }
        let skip_new = |list: Vec<(u32, String)>| list.into_iter().filter(|(id, _)| !new_tasks.contains(id)).collect::<Vec<_>>();
        pair_unique(&outline_paths(here), &skip_new(outline_paths(file)), &mut m, Kind::Task, &mut taken);
        pair_unique(&here_named, &skip_new(file_names), &mut m, Kind::Task, &mut taken);
        pair_by_name(&named(here, Kind::Resource), &named(file, Kind::Resource), &mut m, Kind::Resource);
    }

    // New items: provisional ids.
    for kind in [Kind::Calendar, Kind::CustomField, Kind::Resource, Kind::Task] {
        let mut next = first_free(here, kind);
        for (f, _) in named(file, kind) {
            if !m.has(kind, f) {
                m.set(kind, f, next);
                next = next.saturating_add(1);
            }
        }
    }

    // Assignments: by the task and resource they join.
    let here_pairs: HashMap<(u32, u32), u32> = here.assignments.iter().map(|a| ((a.task.0, a.resource.0), a.id.0)).collect();
    let mut next = first_free(here, Kind::Assignment);
    let mut used = HashSet::new();
    for a in &file.assignments {
        let pair = (m.get(Kind::Task, a.task.0), m.get(Kind::Resource, a.resource.0));
        match here_pairs.get(&pair) {
            Some(id) if used.insert(*id) => m.set(Kind::Assignment, a.id.0, *id),
            _ => {
                m.set(Kind::Assignment, a.id.0, next);
                next = next.saturating_add(1);
            }
        }
    }

    // Keys, by the ids items get here.
    let mut keys = HashMap::new();
    keys.insert((Kind::Plan, 0), "plan".to_string());
    for kind in [Kind::Calendar, Kind::CustomField] {
        for (id, key) in named_keys(kind) {
            keys.insert((kind, m.get(kind, id)), key);
        }
    }
    for t in &file.tasks {
        keys.insert((Kind::Task, m.get(Kind::Task, t.id.0)), format!("task:{}", t.id.0));
    }
    for r in &file.resources {
        keys.insert((Kind::Resource, m.get(Kind::Resource, r.id.0)), format!("resource:{}", r.id.0));
    }
    for a in &file.assignments {
        keys.insert((Kind::Assignment, m.get(Kind::Assignment, a.id.0)), format!("assignment:{}/{}", a.task.0, a.resource.0));
    }
    Matching { maps: m, keys }
}

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

/// Lists split into one value per entry (a custom field's value, one baseline).
const SPLIT: [&str; 3] = ["custom", "baselines", "interim"];
/// Top-level values of a plan an update never compares: fixed for its lifetime, worked out,
/// lists compared item by item, or what Project XML does not carry.
const PLAN_SKIP: [&str; 16] = [
    "format",
    "version",
    "id",
    "ids",
    "sched",
    "calendars",
    "tasks",
    "resources",
    "assignments",
    "time_entries",
    "external_projects",
    "custom_fields",
    "tables",
    "board_columns",
    "page_setup",
    "project_xml",
];

fn state(p: &Project) -> PlanResult<Map<String, Value>> {
    match serde_json::to_value(p) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(PlanError::Internal("a plan could not be read as values".into())),
    }
}

/// A baseline without the moment it was saved (an import stamps it with the time of reading).
fn without_saved(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(o.iter().filter(|(k, _)| k.as_str() != "saved").map(|(k, v)| (k.clone(), v.clone())).collect()),
        other => other.clone(),
    }
}

/// An item's values as an update compares them, by field (`custom/7`: one custom field's value).
fn item_fields(kind: Kind, item: &Map<String, Value>) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for (k, v) in item {
        match (kind, k.as_str()) {
            (_, "id" | "sched") | (Kind::Task, "outline_level") | (Kind::Assignment, "task" | "resource") => {}
            (Kind::Task, "baseline") => {
                out.insert(k.clone(), without_saved(v));
            }
            (_, list) if SPLIT.contains(&list) => {
                if let Value::Object(entries) = v {
                    for (ek, ev) in entries {
                        let value = if list == "baselines" { without_saved(ev) } else { ev.clone() };
                        out.insert(format!("{list}/{ek}"), value);
                    }
                }
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

/// A plan's own values as an update compares them (`settings/time`: one group of settings).
fn plan_fields(top: &Map<String, Value>) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for (k, v) in top {
        if PLAN_SKIP.contains(&k.as_str()) {
            continue;
        }
        match (k.as_str(), v) {
            ("settings", Value::Object(s)) => {
                for (sk, sv) in s {
                    out.insert(format!("settings/{sk}"), sv.clone());
                }
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

/// A short fingerprint of a value (FNV-1a over its JSON text).
fn fingerprint(v: &Value) -> u32 {
    let text = serde_json::to_string(v).unwrap_or_default();
    let mut h: u32 = 0x811c_9dc5;
    for b in text.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn fingerprints(fields: &BTreeMap<String, Value>) -> BTreeMap<String, u32> {
    fields.iter().map(|(k, v)| (k.clone(), fingerprint(v))).collect()
}

/// Whether `fields` are what `item` recorded.
fn unchanged(fields: &BTreeMap<String, Value>, item: &LinkItem) -> bool {
    fields.len() == item.f.len() && fields.iter().all(|(k, v)| item.f.get(k) == Some(&fingerprint(v)))
}

/// The items of one list, by id.
fn items_of(top: &Map<String, Value>, kind: Kind) -> Vec<(u32, &Map<String, Value>)> {
    let Some(Value::Array(list)) = top.get(kind.list()) else { return Vec::new() };
    list.iter()
        .filter_map(|v| {
            let o = v.as_object()?;
            let id = o.get("id")?.as_u64().and_then(|i| u32::try_from(i).ok())?;
            Some((id, o))
        })
        .collect()
}

/// The value at `field` of an item (`custom/7` looks inside `custom`).
fn get_path<'a>(item: &'a Map<String, Value>, field: &str) -> Option<&'a Value> {
    match field.split_once('/') {
        Some((list, key)) => item.get(list)?.as_object()?.get(key),
        None => item.get(field),
    }
}

/// Sets (or, with `None`, removes) the value at `field` of an item.
fn set_path(item: &mut Map<String, Value>, field: &str, value: Option<&Value>) {
    match field.split_once('/') {
        Some((list, key)) => {
            let entry = item.entry(list.to_string()).or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            if let Some(o) = entry.as_object_mut() {
                match value {
                    Some(v) => {
                        o.insert(key.to_string(), v.clone());
                    }
                    None => {
                        o.remove(key);
                    }
                }
            }
        }
        None => match value {
            Some(v) => {
                item.insert(field.to_string(), v.clone());
            }
            None => {
                item.remove(field);
            }
        },
    }
}

// ---------------------------------------------------------------------------
// Working out an update
// ---------------------------------------------------------------------------

/// The plan passed through Project XML (only what the format carries), in the plan's ids.
fn projection(here: &Project) -> PlanResult<Project> {
    let (xml, _) = super::to_xml(here);
    let (mut p, _) = super::from_xml(&xml, &here.name).map_err(PlanError::Invalid)?;
    let m = match_items(here, &p, None, &[], true);
    remap(&mut p, &m.maps);
    Ok(p)
}

/// Which side changed a value (`None`: only this plan did, so it is kept and not listed).
fn classify(base: Option<&LinkItem>, field: &str, here: Option<&Value>, file: Option<&Value>) -> Option<(Origin, bool)> {
    let Some(b) = base else { return Some((Origin::Unknown, true)) };
    let was = b.f.get(field).copied();
    let (file_changed, here_changed) = (file.map(fingerprint) != was, here.map(fingerprint) != was);
    match (file_changed, here_changed) {
        (true, false) => Some((Origin::File, true)),
        (true, true) => Some((Origin::Both, false)),
        (false, true) => None,
        (false, false) => Some((Origin::Unknown, true)),
    }
}

/// An item's name for a change.
fn label(kind: Kind, item: &Map<String, Value>, here: &Project, file: &Project) -> String {
    let text = |k: &str| item.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    match kind {
        Kind::Plan => "Plan".into(),
        Kind::Assignment => {
            let id = |k: &str| item.get(k).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
            let task = [here, file].iter().find_map(|p| p.task(TaskId(id("task"))).map(|t| t.name.clone())).unwrap_or_default();
            let res = [here, file].iter().find_map(|p| p.resource(ResourceId(id("resource"))).map(|r| r.name.clone())).unwrap_or_default();
            format!("{res} on {task}")
        }
        _ => text("name"),
    }
}

/// Works out what updating `here` from a file's plan (`file`, as read from `path`, with what
/// reading it noted) would change. `pairs`: tasks paired by hand.
pub fn prepare(here: &Project, file: Project, path: &str, notes: Vec<String>, pairs: &[(u32, Option<u32>)]) -> PlanResult<Update> {
    let link = here.project_xml.as_ref().filter(|l| l.file == path);
    let proj = projection(here)?;
    let matching = match_items(here, &file, link, pairs, false);
    let file_tasks: Vec<u32> = file.tasks.iter().map(|t| t.id.0).collect();
    let file_names: HashMap<u32, String> = file.tasks.iter().map(|t| (t.id.0, t.name.clone())).collect();
    let mut st = file;
    remap(&mut st, &matching.maps);

    let (ps, fs, here_top) = (state(&proj)?, state(&st)?, state(here)?);
    let here_ids: HashMap<Kind, HashSet<u32>> =
        Kind::LISTS.iter().map(|k| (*k, items_of(&here_top, *k).iter().map(|(id, _)| *id).collect())).collect();
    let base = |kind: Kind, id: u32| link.and_then(|l| matching.keys.get(&(kind, id)).and_then(|k| l.items.get(k)));
    // The plan's ids the link maps to, with what it recorded.
    let mut linked: HashMap<(Kind, u32), &LinkItem> = HashMap::new();
    if let Some(l) = link {
        for (k, item) in &l.items {
            if let Some(kind) = Kind::of_key(k)
                && item.id != 0
            {
                linked.insert((kind, item.id), item);
            }
        }
    }

    let mut changes: Vec<Change> = Vec::new();
    let mut push =
        |kind: Kind, id: u32, label: String, what: What, origin: Origin, default: bool, here: Option<Value>, file: Option<Value>| {
            let index = changes.len();
            changes.push(Change { index, kind, id, label, what, origin, default, here, file });
        };

    // The plan's own values.
    let (hf, ff) = (plan_fields(&ps), plan_fields(&fs));
    let plan_base = link.and_then(|l| l.items.get("plan"));
    for field in hf.keys().chain(ff.keys()).collect::<BTreeSet<_>>() {
        let (h, f) = (hf.get(field), ff.get(field));
        if h == f {
            continue;
        }
        if let Some((origin, default)) = classify(plan_base, field, h, f) {
            push(Kind::Plan, 0, "Plan".into(), What::Field { field: field.clone() }, origin, default, h.cloned(), f.cloned());
        }
    }

    for kind in Kind::LISTS {
        let here_items: HashMap<u32, &Map<String, Value>> = items_of(&ps, kind).into_iter().collect();
        let file_items = items_of(&fs, kind);
        let file_ids: HashSet<u32> = file_items.iter().map(|(id, _)| *id).collect();
        for (id, item) in &file_items {
            let ff = item_fields(kind, item);
            if let Some(h) = here_items.get(id) {
                let hf = item_fields(kind, h);
                let b = base(kind, *id);
                for field in hf.keys().chain(ff.keys()).collect::<BTreeSet<_>>() {
                    let (hv, fv) = (hf.get(field), ff.get(field));
                    if hv == fv {
                        continue;
                    }
                    if let Some((origin, default)) = classify(b, field, hv, fv) {
                        let name = label(kind, item, here, &st);
                        push(kind, *id, name, What::Field { field: field.clone() }, origin, default, hv.cloned(), fv.cloned());
                    }
                }
            } else if !here_ids.get(&kind).is_some_and(|s| s.contains(id)) {
                let name = label(kind, item, here, &st);
                match base(kind, *id) {
                    // Known before, not here now: taken out here (or never taken in).
                    Some(b) if unchanged(&ff, b) => {}
                    Some(_) => push(kind, *id, name, What::Added, Origin::Both, false, None, None),
                    None => {
                        let origin = if link.is_some() { Origin::File } else { Origin::Unknown };
                        push(kind, *id, name, What::Added, origin, true, None, None);
                    }
                }
            }
        }
        for (id, item) in items_of(&ps, kind) {
            if file_ids.contains(&id) || !here_ids.get(&kind).is_some_and(|s| s.contains(&id)) {
                continue;
            }
            let name = label(kind, item, here, &st);
            match (link, linked.get(&(kind, id))) {
                (Some(_), Some(b)) => {
                    if unchanged(&item_fields(kind, item), b) {
                        push(kind, id, name, What::Removed, Origin::File, true, None, None);
                    } else {
                        push(kind, id, name, What::Removed, Origin::Both, false, None, None);
                    }
                }
                // Added here since: kept.
                (Some(_), None) => {}
                (None, _) => push(kind, id, name, What::Removed, Origin::Unknown, false, None, None),
            }
        }
    }

    // The outline: the order and levels of the tasks on both sides (and, linked, in the link).
    let seq = |p: &Project| p.tasks.iter().map(|t| (t.id.0, t.outline_level)).collect::<Vec<_>>();
    let (here_seq, file_seq) = (seq(&proj), seq(&st));
    let base_seq: Option<Vec<(u32, u16)>> = link.map(|l| {
        l.order
            .iter()
            .filter_map(|(uid, level)| l.items.get(&format!("task:{uid}")).filter(|i| i.id != 0).map(|i| (i.id, *level)))
            .collect()
    });
    let mut common: HashSet<u32> = here_seq.iter().map(|(id, _)| *id).collect();
    common.retain(|id| file_seq.iter().any(|(f, _)| f == id));
    if let Some(b) = &base_seq {
        common.retain(|id| b.iter().any(|(f, _)| f == id));
    }
    let only = |s: &[(u32, u16)]| s.iter().copied().filter(|(id, _)| common.contains(id)).collect::<Vec<_>>();
    let (h, f) = (only(&here_seq), only(&file_seq));
    let moved = h.iter().zip(&f).filter(|(a, b)| a != b).count();
    let outline = match &base_seq {
        Some(b) => {
            let b = only(b);
            match (f != b, h != b) {
                (true, false) => Some((Origin::File, true)),
                (true, true) => Some((Origin::Both, false)),
                _ => None,
            }
        }
        None => (h != f).then_some((Origin::Unknown, true)),
    };
    if let Some((origin, default)) = outline {
        push(Kind::Task, 0, "All tasks".into(), What::Outline { moved: moved.max(1) }, origin, default, None, None);
    }

    let matched_here = matching.maps.targets(Kind::Task);
    let here_tasks = here_ids.get(&Kind::Task).cloned().unwrap_or_default();
    let new_in_file = file_tasks
        .iter()
        .filter(|f| !here_tasks.contains(&matching.maps.get(Kind::Task, **f)))
        .map(|f| Unmatched { id: *f, name: file_names.get(f).cloned().unwrap_or_default() })
        .collect();
    let unmatched_here =
        here.tasks.iter().filter(|t| !matched_here.contains(&t.id.0)).map(|t| Unmatched { id: t.id.0, name: t.name.clone() }).collect();
    Ok(Update {
        file: path.to_string(),
        linked: link.is_some(),
        changes,
        notes,
        new_in_file,
        unmatched_here,
        pairs: pairs.to_vec(),
        state: st,
        keys: matching.keys,
        file_tasks,
    })
}

/// Reads a Project XML file and works out what updating `here` from it would change. `path`
/// should be absolute (it is what the plan's link records).
pub fn prepare_file(here: &Project, path: &std::path::Path, pairs: &[(u32, Option<u32>)]) -> Result<Update, String> {
    let (file, notes) = super::load(path).map_err(|e| e.to_string())?;
    prepare(here, file, &path.to_string_lossy(), notes, pairs).map_err(|e| e.to_string())
}

/// The link a plan just imported from `path` starts with: every item is its own.
pub fn link_for_import(p: &Project, path: &str) -> XmlLink {
    let m = match_items(p, p, None, &[], true);
    let keys = m.keys;
    let file_tasks: Vec<u32> = p.tasks.iter().map(|t| t.id.0).collect();
    let mut link = new_link(p, &keys, &|_, id| id, path, &file_tasks).unwrap_or_default();
    link.file = path.to_string();
    link
}

/// A link to `path` recording `file` (in the plan's ids), with each item's key from `keys` (by
/// its id in `keyed`, which `id_of` turns into the plan's id: 0 for an item not taken in).
fn new_link(
    file: &Project,
    keys: &HashMap<(Kind, u32), String>,
    id_of: &dyn Fn(Kind, u32) -> u32,
    path: &str,
    file_tasks: &[u32],
) -> PlanResult<XmlLink> {
    let top = state(file)?;
    let mut items = BTreeMap::new();
    items.insert("plan".to_string(), LinkItem { id: 0, f: fingerprints(&plan_fields(&top)) });
    for kind in Kind::LISTS {
        // Id 0: items not taken in, recorded by the caller.
        for (id, item) in items_of(&top, kind).into_iter().filter(|(id, _)| *id != 0) {
            let Some(key) = keys.get(&(kind, id)) else { continue };
            items.insert(key.clone(), LinkItem { id: id_of(kind, id), f: fingerprints(&item_fields(kind, item)) });
        }
    }
    let order = file_tasks.iter().zip(&file.tasks).map(|(uid, t)| (*uid, t.outline_level)).collect();
    Ok(XmlLink { file: path.to_string(), synced: Some(crate::dates::now_minute()), items, order })
}

// ---------------------------------------------------------------------------
// Applying
// ---------------------------------------------------------------------------

/// Inserts each of `extra` (in their own order) into `seq` after the nearest item before it in
/// `order` that `seq` holds (at the start when there is none).
fn insert_after_anchors(seq: &mut Vec<u32>, extra: &[u32], order: &[u32]) {
    let at: HashMap<u32, usize> = order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut placed: HashSet<u32> = seq.iter().copied().collect();
    // Each one's anchor: the nearest item before it in `order` that is placed by then.
    let mut after: Vec<(Option<u32>, u32)> = Vec::with_capacity(extra.len());
    for x in extra {
        let anchor = at.get(x).and_then(|i| order.get(..*i)).and_then(|before| before.iter().rev().find(|y| placed.contains(y))).copied();
        placed.insert(*x);
        after.push((anchor, *x));
    }
    // Insert in one pass: each anchor's followers in their own order, the anchorless first.
    let mut followers: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut first = Vec::new();
    for (anchor, x) in after {
        match anchor {
            Some(a) => followers.entry(a).or_default().push(x),
            None => first.push(x),
        }
    }
    let mut out = Vec::with_capacity(seq.len().saturating_add(extra.len()));
    let mut stack: Vec<u32> = first.into_iter().rev().collect();
    stack.extend(seq.iter().rev().copied());
    while let Some(id) = stack.pop() {
        out.push(id);
        if let Some(next) = followers.remove(&id) {
            stack.extend(next.into_iter().rev());
        }
    }
    *seq = out;
}

/// The values to set on one item: each field and the file's value (`None`: removed).
type FieldValues<'a> = Vec<(&'a String, Option<Value>)>;

/// Applies the changes `chosen` (by index) of `u` to `p` and links it to the file as it is now
/// (see [`crate::model::Project::apply_xml_update`]).
pub fn apply(p: &mut Project, u: &Update, chosen: &BTreeSet<usize>) -> PlanResult<Applied> {
    let picked: Vec<&Change> = u.changes.iter().filter(|c| chosen.contains(&c.index)).collect();
    let added: HashSet<(Kind, u32)> = picked.iter().filter(|c| c.what == What::Added).map(|c| (c.kind, c.id)).collect();
    let removed: HashSet<(Kind, u32)> = picked.iter().filter(|c| c.what == What::Removed).map(|c| (c.kind, c.id)).collect();
    let outline = picked.iter().any(|c| matches!(c.what, What::Outline { .. }));

    // A fresh id for each of the file's items not in the plan, also those not taken in: the link
    // records it, so what refers to one reads the same next time (what refers to one not taken
    // in is dropped from the plan).
    let mut real = Maps::default();
    let st_top = state(&u.state)?;
    let here_top = state(p)?;
    for kind in Kind::LISTS {
        let here: HashSet<u32> = items_of(&here_top, kind).iter().map(|(id, _)| *id).collect();
        for (id, _) in items_of(&st_top, kind).into_iter().filter(|(id, _)| !here.contains(id)) {
            let to = match kind {
                Kind::Calendar => p.ids.next_calendar().0,
                Kind::CustomField => p.ids.next_custom_field().0,
                Kind::Resource => p.ids.next_resource().0,
                Kind::Task => p.ids.next_task().0,
                Kind::Assignment => p.ids.next_assignment().0,
                Kind::Plan => 0,
            };
            real.set(kind, id, to);
        }
    }
    let mut st = u.state.clone();
    remap(&mut st, &real);
    let id_of = |kind: Kind, id: u32| real.get(kind, id);
    let added_real: HashSet<(Kind, u32)> = added.iter().map(|(k, id)| (*k, id_of(*k, *id))).collect();
    let keys_real: HashMap<(Kind, u32), String> = u.keys.iter().map(|((k, id), key)| ((*k, id_of(*k, *id)), key.clone())).collect();
    let link = new_link(&st, &keys_real, &|_, id| id, &u.file, &u.file_tasks)?;

    let mut top = state(p)?;
    let fs = state(&st)?;
    let mut done = Applied { outline, ..Applied::default() };
    let file_items: HashMap<(Kind, u32), &Map<String, Value>> =
        Kind::LISTS.iter().flat_map(|k| items_of(&fs, *k).into_iter().map(move |(id, item)| ((*k, id), item))).collect();
    let mut fields: HashMap<(Kind, u32), FieldValues> = HashMap::new();
    for c in &picked {
        let What::Field { field } = &c.what else { continue };
        if c.kind == Kind::Plan {
            set_path(&mut top, field, get_path(&fs, field));
            done.changed = done.changed.saturating_add(1);
            continue;
        }
        let value = file_items.get(&(c.kind, c.id)).and_then(|f| get_path(f, field)).cloned();
        fields.entry((c.kind, c.id)).or_default().push((field, value));
    }
    for kind in Kind::LISTS {
        let Some(Value::Array(list)) = top.get_mut(kind.list()) else { continue };
        for item in list.iter_mut().filter_map(Value::as_object_mut) {
            let id = item.get("id").and_then(Value::as_u64).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
            for (field, value) in fields.remove(&(kind, id)).unwrap_or_default() {
                set_path(item, field, value.as_ref());
                done.changed = done.changed.saturating_add(1);
            }
        }
    }

    for kind in Kind::LISTS {
        let Some(Value::Array(list)) = top.get_mut(kind.list()) else { continue };
        let before = list.len();
        list.retain(|v| {
            let id = v.get("id").and_then(Value::as_u64).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
            !removed.contains(&(kind, id))
        });
        done.removed = done.removed.saturating_add(before.saturating_sub(list.len()));
        let new_items: Vec<(u32, Value)> = items_of(&fs, kind)
            .into_iter()
            .filter(|(id, _)| *id != 0 && added_real.contains(&(kind, *id)))
            .map(|(id, item)| {
                let mut item = item.clone();
                item.remove("sched");
                (id, Value::Object(item))
            })
            .collect();
        done.added = done.added.saturating_add(new_items.len());
        if kind != Kind::Task {
            list.extend(new_items.into_iter().map(|(_, v)| v));
            continue;
        }
        // Tasks: in the file's order (the outline taken in) or this plan's, the others placed
        // after the task they follow on their side.
        let file_order: Vec<u32> = st.tasks.iter().map(|t| t.id.0).filter(|id| *id != 0).collect();
        let file_levels: HashMap<u32, u16> = st.tasks.iter().map(|t| (t.id.0, t.outline_level)).collect();
        let mut items: HashMap<u32, Value> = HashMap::new();
        let mut here_order = Vec::with_capacity(list.len());
        for v in list.drain(..) {
            let id = v.get("id").and_then(Value::as_u64).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
            here_order.push(id);
            items.insert(id, v);
        }
        let new_ids: Vec<u32> = new_items.iter().map(|(id, _)| *id).collect();
        items.extend(new_items);
        let seq = if outline {
            let mut seq: Vec<u32> = file_order.iter().copied().filter(|id| items.contains_key(id)).collect();
            let extra: Vec<u32> = here_order.iter().copied().filter(|id| !seq.contains(id)).collect();
            insert_after_anchors(&mut seq, &extra, &here_order);
            for id in &seq {
                if let (Some(level), Some(Value::Object(item))) = (file_levels.get(id), items.get_mut(id)) {
                    item.insert("outline_level".into(), Value::from(*level));
                }
            }
            seq
        } else {
            let mut seq = here_order.clone();
            insert_after_anchors(&mut seq, &new_ids, &file_order);
            seq
        };
        list.extend(seq.iter().filter_map(|id| items.remove(id)));
    }

    let mut out: Project = serde_json::from_value(Value::Object(top))
        .map_err(|e| PlanError::Internal(format!("the updated plan could not be read back ({e})")))?;
    out.project_xml = Some(link);
    let _ = crate::limits::sanitize(&mut out);
    *p = out;
    Ok(done)
}

// ---------------------------------------------------------------------------
// Showing changes
// ---------------------------------------------------------------------------

/// A field's name as people read it.
fn field_title(kind: Kind, field: &str, u: &Update, p: &Project) -> String {
    if let Some(id) = field.strip_prefix("custom/").and_then(|k| k.parse::<u32>().ok()) {
        let name = [p, &u.state].iter().find_map(|q| q.custom_fields.iter().find(|f| f.id.0 == id).map(|f| f.name.clone()));
        return name.unwrap_or_else(|| "a custom field".into());
    }
    if let Some(n) = field.strip_prefix("baselines/") {
        return format!("Baseline {n}");
    }
    if let Some(n) = field.strip_prefix("interim/") {
        return format!("Start{n}/Finish{n}");
    }
    if let Some(s) = field.strip_prefix("settings/") {
        return format!("Settings: {}", s.replace('_', " "));
    }
    let known = match (kind, field) {
        (_, "name") => "Name",
        (_, "notes") => "Notes",
        (Kind::Task, "duration") => "Duration",
        (Kind::Task, "percent_complete") => "% Complete",
        (Kind::Task, "predecessors") => "Predecessors",
        (Kind::Task, "manual_start") => "Start (manually scheduled)",
        (Kind::Task, "manual_finish") => "Finish (manually scheduled)",
        (Kind::Task, "actual_start") => "Actual Start",
        (Kind::Task, "actual_finish") => "Actual Finish",
        (Kind::Task, "constraint") => "Constraint",
        (Kind::Task, "deadline") => "Deadline",
        (Kind::Task, "mode") => "Task Mode",
        (Kind::Task, "kind") => "Milestone or task",
        (Kind::Task, "active") => "Active",
        (Kind::Task, "baseline") => "Baseline",
        (Kind::Task, "fixed_cost") => "Fixed Cost",
        (Kind::Task, "priority") => "Priority",
        (Kind::Task, "calendar") => "Task Calendar",
        (Kind::Assignment, "units") => "Units",
        (Kind::Assignment, "work") => "Work",
        (Kind::Assignment, "actual_work") => "Actual Work",
        (Kind::Resource, "max_units") => "Max Units",
        (Kind::Resource, "standard_rate") => "Standard Rate",
        (Kind::Resource, "overtime_rate") => "Overtime Rate",
        (Kind::Calendar, "week") => "Working week",
        (Kind::Calendar, "exceptions") => "Exceptions",
        (Kind::Plan, "start") => "Project Start",
        (Kind::Plan, "status_date") => "Status Date",
        (Kind::Plan, "calendar") => "Project Calendar",
        _ => "",
    };
    if known.is_empty() {
        let mut s = field.replace('_', " ");
        if let Some(first) = s.get(..1) {
            let up = first.to_uppercase();
            s.replace_range(..1, &up);
        }
        s
    } else {
        known.to_string()
    }
}

/// A value as people read it (`p` gives the time settings and names of tasks it refers to).
pub fn shown(field: &str, value: Option<&Value>, p: &Project) -> String {
    const LONGEST: usize = 120;
    let Some(v) = value else { return "(none)".into() };
    let s = &p.settings.time;
    let text = match (field, v) {
        ("duration" | "leveling_delay", Value::Number(n)) => match n.as_i64() {
            Some(m) => crate::duration::format_duration(m, crate::duration::best_unit(m, s), s, false),
            None => n.to_string(),
        },
        ("work" | "actual_work", Value::Number(n)) => n.as_i64().map_or_else(|| n.to_string(), crate::duration::format_work),
        ("predecessors", Value::Array(list)) => list
            .iter()
            .map(|d| {
                let id = d.get("predecessor").and_then(Value::as_u64).and_then(|i| u32::try_from(i).ok());
                let name = id.and_then(|i| p.task(TaskId(i))).map_or_else(|| "a task".to_string(), |t| t.name.clone());
                let kind = d.get("kind").and_then(Value::as_str).unwrap_or("FS");
                format!("{name} ({kind})")
            })
            .collect::<Vec<_>>()
            .join(", "),
        (_, Value::String(t)) => t.replace('T', " ").trim_end_matches(":00").to_string(),
        (_, Value::Bool(b)) => (if *b { "yes" } else { "no" }).to_string(),
        (_, Value::Null) => "(none)".into(),
        (_, Value::Number(n)) => n.to_string(),
        (_, other) => serde_json::to_string(other).unwrap_or_default(),
    };
    let text = if matches!(v, Value::String(t) if !looks_like_datetime(t)) { v.as_str().unwrap_or_default().to_string() } else { text };
    if text.chars().count() > LONGEST {
        let cut: String = text.chars().take(LONGEST.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        text
    }
}

/// Whether text reads like a saved date and time (`2026-11-19T08:00:00`).
fn looks_like_datetime(t: &str) -> bool {
    t.len() >= 16 && t.get(4..5) == Some("-") && t.get(10..11) == Some("T")
}
