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
//! 2. matches the file's items to the plan's: through the link (Microsoft Project's unique ids;
//!    calendars and custom fields by the name the file gave them), then items the link does not
//!    know by the same id and name; for a file the plan is not linked to, by unique id and name,
//!    outline path or name, and by the pairs the person chose. A file at another path that holds
//!    the same plan (most of its tasks known to the link by id and name) counts as the linked one;
//! 3. lists the differences, and with the link's fingerprints says which side changed each: a
//!    value changed only in the file is ticked, one changed on both sides is a conflict left for
//!    the person to settle (unticked: PlanCraft's value stays), one changed only here is kept and
//!    not listed;
//! 4. applies the changes chosen as one edit ([`crate::model::Project::apply_xml_update`]) and
//!    links the plan to the file as it is now, so a change left out is not offered again until
//!    the file changes it once more.
//!
//! Task order and outline levels count as one change ("the outline"); tasks added on one side
//! are placed after the task they follow there. What Project XML cannot carry is kept when a
//! value comes from the file: links to other projects' tasks, and logged time (an assignment's
//! actual work in the file includes it).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::dates::DateTime;
use crate::ids::*;
use crate::model::{LinkType, Project, TaskRef};
use crate::ops::{PlanError, PlanResult};

/// The most items a link records (every list of a plan at its largest, and the plan).
pub const MAX_LINK_ITEMS: usize = crate::limits::MAX_TASKS
    + crate::limits::MAX_RESOURCES
    + crate::limits::MAX_ASSIGNMENTS
    + crate::limits::MAX_CALENDARS
    + crate::custom::MAX_CUSTOM_FIELDS
    + 1;
/// The most field names a link records.
pub const MAX_LINK_FIELDS: usize = 4_096;
/// The longest key or field name a link records (longer names are recorded by a hash).
pub const MAX_LINK_KEY: usize = 100;
/// The longest file path a link records.
pub const MAX_LINK_PATH: usize = 4_096;
/// The most text a link's items take: a plan larger than that keeps only the file's path, and
/// is updated from it as from a file it is not linked to.
pub const MAX_LINK_BYTES: usize = 16 * 1024 * 1024;
/// Names longer than this (in bytes) are recorded in keys by a hash.
const LONGEST_NAME_IN_KEY: usize = 64;
/// Hex digits of an id, a field number, a fingerprint and an outline level in packed text.
const ID_DIGITS: usize = 8;
const FIELD_DIGITS: usize = 4;
const PRINT_DIGITS: usize = 8;
const LEVEL_DIGITS: usize = 4;

/// The way links are recorded now (see [`XmlLink::version`]).
pub const LINK_VERSION: u32 = 1;

/// A plan's link to the Project XML file it was imported or last updated from: what the file
/// held then, compactly (see [`XmlLink::items`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct XmlLink {
    /// The file, as an absolute path.
    pub file: String,
    /// How the link is recorded ([`LINK_VERSION`]; 0: before items recorded whether the plan
    /// took them in, which Save Back needs).
    #[serde(default)]
    pub version: u32,
    /// When the plan was imported or last updated from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced: Option<DateTime>,
    /// The names of the fields `items` record values of (items refer to them by number).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// The file's items then, by key (`task:12`, `resource:3`, `assignment:12/3`,
    /// `calendar:standard`, `field:risk`, `plan`): the plan's id for each, then a fingerprint of
    /// each of its values, packed as hexadecimal text (8 digits of id; 4 of field number and 8 of
    /// fingerprint per value).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub items: BTreeMap<String, String>,
    /// The file's tasks then, in order, as hexadecimal text: 8 digits of each task's id in the
    /// file and 4 of its outline level.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub order: String,
}

impl XmlLink {
    /// Whether a link read from a file is within bounds (so [`XmlLink::sanitize`] changes nothing).
    pub fn in_bounds(&self) -> bool {
        let item = |v: &String| {
            v.len() >= ID_DIGITS && v.len().saturating_sub(ID_DIGITS).is_multiple_of(FIELD_DIGITS + PRINT_DIGITS) && v.is_ascii()
        };
        self.file.chars().count() <= MAX_LINK_PATH
            && self.fields.len() <= MAX_LINK_FIELDS
            && self.fields.iter().all(|f| f.len() <= MAX_LINK_KEY)
            && self.items.len() <= MAX_LINK_ITEMS
            && self.order.len() <= crate::limits::MAX_TASKS * (ID_DIGITS + LEVEL_DIGITS)
            && self.order.len().is_multiple_of(ID_DIGITS + LEVEL_DIGITS)
            && self.order.is_ascii()
            && self.bytes() <= MAX_LINK_BYTES
            && self.items.iter().all(|(k, v)| k.len() <= MAX_LINK_KEY && item(v))
    }

    /// Keeps a link read from a file within bounds. Returns whether anything was dropped.
    pub fn sanitize(&mut self) -> bool {
        if self.in_bounds() {
            return false;
        }
        if self.file.chars().count() > MAX_LINK_PATH {
            self.file = self.file.chars().take(MAX_LINK_PATH).collect();
        }
        self.fields.truncate(MAX_LINK_FIELDS);
        for f in &mut self.fields {
            if f.len() > MAX_LINK_KEY {
                f.clear();
            }
        }
        let item = |v: &String| {
            v.len() >= ID_DIGITS && v.len().saturating_sub(ID_DIGITS).is_multiple_of(FIELD_DIGITS + PRINT_DIGITS) && v.is_ascii()
        };
        self.items.retain(|k, v| k.len() <= MAX_LINK_KEY && item(v));
        if self.items.len() > MAX_LINK_ITEMS {
            self.items = std::mem::take(&mut self.items).into_iter().take(MAX_LINK_ITEMS).collect();
        }
        let step = ID_DIGITS + LEVEL_DIGITS;
        if !self.order.is_ascii() {
            self.order.clear();
        }
        let keep = (self.order.len() / step).min(crate::limits::MAX_TASKS) * step;
        self.order.truncate(keep);
        if self.bytes() > MAX_LINK_BYTES {
            self.forget();
        }
        true
    }

    /// The text its items and order take.
    fn bytes(&self) -> usize {
        self.items.iter().map(|(k, v)| k.len().saturating_add(v.len())).sum::<usize>().saturating_add(self.order.len())
    }

    /// Keeps only the file's path (updates then run as from a file the plan is not linked to).
    fn forget(&mut self) {
        self.fields.clear();
        self.items.clear();
        self.order.clear();
    }
}

/// What a link recorded of one item.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct LinkItem {
    /// The plan's id for it.
    pub(super) id: u32,
    /// Whether the plan took it in (an item left out keeps an id, but was never the plan's).
    pub(super) taken: bool,
    /// A fingerprint of each of its values, by field.
    f: HashMap<String, u32>,
}

/// The id bit that marks an item the plan did not take in (ids stay below it, see
/// [`crate::limits::MAX_ID`]).
const NOT_TAKEN: u32 = 0x8000_0000;

/// A link read back: its items by key, and the file's task order.
pub(super) struct Base {
    pub(super) items: HashMap<String, LinkItem>,
    order: Vec<(u32, u16)>,
}

fn hex(text: &str, at: usize, digits: usize) -> Option<u32> {
    u32::from_str_radix(text.get(at..at.checked_add(digits)?)?, 16).ok()
}

impl Base {
    pub(super) fn read(link: &XmlLink) -> Base {
        let mut items = HashMap::with_capacity(link.items.len());
        for (key, packed) in &link.items {
            let Some(raw) = hex(packed, 0, ID_DIGITS) else { continue };
            // A link from before items recorded it claims nothing was left out: it is not
            // trusted on that (what the plan holds counts as taken in when it is renewed).
            let (id, taken) = (raw & !NOT_TAKEN, raw & NOT_TAKEN == 0 && link.version >= LINK_VERSION);
            let mut f = HashMap::new();
            let mut at = ID_DIGITS;
            while let (Some(n), Some(print)) = (hex(packed, at, FIELD_DIGITS), hex(packed, at.saturating_add(FIELD_DIGITS), PRINT_DIGITS)) {
                if let Some(name) = usize::try_from(n).ok().and_then(|n| link.fields.get(n)).filter(|n| !n.is_empty()) {
                    f.insert(name.clone(), print);
                }
                at = at.saturating_add(FIELD_DIGITS + PRINT_DIGITS);
            }
            items.insert(key.clone(), LinkItem { id, taken, f });
        }
        let step = ID_DIGITS + LEVEL_DIGITS;
        let order = (0..link.order.len() / step)
            .filter_map(|i| {
                let at = i.checked_mul(step)?;
                Some((hex(&link.order, at, ID_DIGITS)?, u16::try_from(hex(&link.order, at.saturating_add(ID_DIGITS), LEVEL_DIGITS)?).ok()?))
            })
            .collect();
        Base { items, order }
    }

    /// The plan's ids the link maps items of `kind` to.
    fn ids(&self, kind: Kind) -> HashSet<u32> {
        self.items.iter().filter(|(k, i)| i.id != 0 && Kind::of_key(k) == Some(kind)).map(|(_, i)| i.id).collect()
    }

    /// The largest id the link maps items of `kind` to.
    fn max_id(&self, kind: Kind) -> u32 {
        self.items.iter().filter(|(k, _)| Kind::of_key(k) == Some(kind)).map(|(_, i)| i.id).max().unwrap_or(0)
    }
}

/// One item to pack: its key, the plan's id, whether the plan took it in, and its fingerprints.
type Packed = (String, u32, bool, BTreeMap<String, u32>);

/// Packs items and the file's task order as a link to `path`. A link too large keeps only the
/// path.
fn pack(path: &str, items: Vec<Packed>, order: &[(u32, u16)]) -> XmlLink {
    let names: BTreeSet<&String> = items.iter().flat_map(|(_, _, _, f)| f.keys()).collect();
    let fields: Vec<String> = names.iter().map(|n| (*n).clone()).collect();
    let number: HashMap<&String, usize> = names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    let mut packed = BTreeMap::new();
    for (key, id, taken, f) in &items {
        let raw = if *taken { *id & !NOT_TAKEN } else { *id | NOT_TAKEN };
        let mut text = format!("{raw:08x}");
        for (name, print) in f {
            if let Some(n) = number.get(name) {
                text.push_str(&format!("{n:04x}{print:08x}"));
            }
        }
        packed.insert(key.clone(), text);
    }
    let order: String = order.iter().map(|(id, level)| format!("{id:08x}{level:04x}")).collect();
    let mut link =
        XmlLink { file: path.to_string(), version: LINK_VERSION, synced: Some(crate::dates::now_minute()), fields, items: packed, order };
    if link.fields.len() > MAX_LINK_FIELDS || link.bytes() > MAX_LINK_BYTES {
        link.forget();
    }
    link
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
    /// An item only the file has: ticked, it is added to the plan.
    Added,
    /// An item the file does not have: ticked, it is deleted from the plan.
    Removed,
    /// The order and outline levels of the tasks both sides have.
    Outline { moved: usize },
}

/// One difference between the plan and the file.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    /// Its number in [`Update::changes`] (what choosing it names).
    pub index: usize,
    /// The item it is about, the same however often the update is worked out (its key in the
    /// link, or in this plan for an item the file does not have). With `what`, it names the
    /// change.
    pub key: String,
    pub kind: Kind,
    /// The item's id in the plan (a new item's is provisional; 0 for the plan and the outline).
    pub id: u32,
    /// The item's name (this plan's, when it has the item).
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
            What::Added => "added in the file".into(),
            What::Removed => "not in the file".into(),
            What::Outline { .. } => "task order and outline".into(),
        }
    }

    /// Whether `other` is the same change, with the same values and origin (so a tick the
    /// person gave it still means the same).
    pub fn same_as(&self, other: &Change) -> bool {
        self.key == other.key
            && self.what == other.what
            && self.origin == other.origin
            && self.here == other.here
            && self.file == other.file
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
    /// Whether the plan's link was used, so it is known which side changed what.
    pub linked: bool,
    /// The file the plan is linked to, when that is another path: used when the file holds the
    /// same plan (`linked`), otherwise not.
    pub linked_to: Option<String>,
    pub changes: Vec<Change>,
    /// What reading the file noted (what it could not carry over...).
    pub notes: Vec<String>,
    /// The file's tasks not matched to one of the plan's (they come in as new tasks).
    pub new_in_file: Vec<Unmatched>,
    /// The plan's tasks no task of the file was matched to.
    pub unmatched_here: Vec<Unmatched>,
    /// Tasks paired by hand: the file's id and the plan's.
    pub pairs: Vec<(u32, u32)>,
    /// The pairs taken: the file's task and the plan's.
    pub paired: Vec<(Unmatched, Unmatched)>,
    /// The file's plan in this plan's ids (new items have provisional ones).
    state: Project,
    /// Each item's key in the link, by kind and id in `state`.
    keys: HashMap<(Kind, u32), String>,
    /// The first provisional id of each kind: ids from it up are new items.
    first_new: BTreeMap<Kind, u32>,
    /// The file's ids of its tasks, in order.
    file_tasks: Vec<u32>,
    /// The plan's id counters when the update was worked out (applying to another plan, or one
    /// that changed since, is refused).
    ids: IdCounters,
    /// The keys of the items the link recorded as taken in.
    taken_before: HashSet<String>,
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

    /// Each matched item's key in the link, by kind and the plan's id.
    pub(super) fn keys(&self) -> &HashMap<(Kind, u32), String> {
        &self.keys
    }

    /// A short text that is the same exactly when the list of changes is (and their file and
    /// pairs): what a choice made from an earlier list is checked against.
    pub fn token(&self) -> String {
        let mut h = Fnv64::default();
        h.add(self.file.as_bytes());
        for (f, p) in &self.pairs {
            h.add(&f.to_le_bytes());
            h.add(&p.to_le_bytes());
        }
        for c in &self.changes {
            h.add(c.key.as_bytes());
            h.add(serde_json::to_string(&(&c.what, c.origin, &c.here, &c.file)).unwrap_or_default().as_bytes());
        }
        format!("{:016x}", h.0)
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
            parts.push(plural(self.removed, "item deleted", "items deleted"));
        }
        if self.outline {
            parts.push("task order and outline updated".into());
        }
        if parts.is_empty() { "nothing taken in; the plan is now linked to the file as it is".into() } else { parts.join(", ") }
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// FNV-1a, 64 bits.
struct Fnv64(u64);

impl Default for Fnv64 {
    fn default() -> Self {
        Fnv64(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv64 {
    fn add(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

// ---------------------------------------------------------------------------
// Ids and matching
// ---------------------------------------------------------------------------

/// One id map per kind (file or projected ids → this plan's).
#[derive(Default)]
pub(super) struct Maps(BTreeMap<Kind, HashMap<u32, u32>>);

impl Maps {
    pub(super) fn get(&self, kind: Kind, id: u32) -> u32 {
        self.0.get(&kind).and_then(|m| m.get(&id)).copied().unwrap_or(id)
    }
    pub(super) fn set(&mut self, kind: Kind, from: u32, to: u32) {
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
pub(super) fn remap(p: &mut Project, m: &Maps) {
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
        if let Some(b) = t.buffer.as_mut() {
            for id in &mut b.chain {
                *id = task(*id);
            }
            b.protects = b.protects.map(task);
        }
    }
    if let Some(c) = p.ccpm.as_mut() {
        for id in c.critical_chain.iter_mut().chain(c.dangling.iter_mut()).chain(c.pushed.iter_mut()) {
            *id = task(*id);
        }
        for s in &mut c.saved {
            s.task = task(s.task);
            for a in &mut s.assignments {
                a.id = AssignmentId(m.get(Kind::Assignment, a.id.0));
            }
        }
        for (a, b) in &mut c.added_links {
            (*a, *b) = (task(*a), task(*b));
        }
        for h in &mut c.history {
            h.buffer = task(h.buffer);
        }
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

/// A name as a key records it: as it is when short, by a hash when long.
pub(super) fn name_in_key(s: &str) -> String {
    let k = name_key(s);
    if k.len() <= LONGEST_NAME_IN_KEY {
        k
    } else {
        let mut h = Fnv64::default();
        h.add(k.as_bytes());
        format!("#{:016x}", h.0)
    }
}

/// Each task's outline path (its summaries' names and its own) as a number: the same path in
/// either plan gets the same number from `paths`. Tasks without a name are left out.
fn outline_paths(p: &Project, paths: &mut HashMap<(u32, String), u32>) -> Vec<(u32, u32)> {
    let mut open: Vec<(u16, u32)> = Vec::new();
    let mut out = Vec::with_capacity(p.tasks.len());
    for t in &p.tasks {
        while open.last().is_some_and(|(l, _)| *l >= t.outline_level) {
            open.pop();
        }
        let parent = open.last().map_or(0, |(_, id)| *id);
        let next = u32::try_from(paths.len()).unwrap_or(u32::MAX).saturating_add(1);
        let name = name_key(&t.name);
        let empty = name.is_empty();
        let path = *paths.entry((parent, name)).or_insert(next);
        if !empty {
            out.push((t.id.0, path));
        }
        open.push((t.outline_level, path));
    }
    out
}

/// Pairs items that have the same key and are the only ones with it on both sides.
fn pair_unique<K: std::hash::Hash + Eq>(here: &[(u32, K)], file: &[(u32, K)], m: &mut Maps, kind: Kind, taken: &mut HashSet<u32>) {
    let mut by_here: HashMap<&K, Vec<u32>> = HashMap::new();
    for (id, k) in here.iter().filter(|(id, _)| !taken.contains(id)) {
        by_here.entry(k).or_default().push(*id);
    }
    let mut by_file: HashMap<&K, Vec<u32>> = HashMap::new();
    for (id, k) in file.iter().filter(|(id, _)| !m.has(kind, *id)) {
        by_file.entry(k).or_default().push(*id);
    }
    // In the file's order, so the result never depends on hashing.
    for (f, k) in file {
        if let (Some([only]), Some([h])) = (by_file.get(k).map(Vec::as_slice), by_here.get(k).map(Vec::as_slice))
            && only == f
            && !m.has(kind, *f)
            && taken.insert(*h)
        {
            m.set(kind, *f, *h);
        }
    }
}

/// Pairs items by name, the first unused of each name, in order.
fn pair_by_name(here: &[(u32, String)], file: &[(u32, String)], m: &mut Maps, kind: Kind, taken: &mut HashSet<u32>) {
    let mut by_name: HashMap<&str, Vec<u32>> = HashMap::new();
    for (h, k) in here {
        by_name.entry(k.as_str()).or_default().push(*h);
    }
    for (f, k) in file {
        if m.has(kind, *f) || k.is_empty() {
            continue;
        }
        if let Some(h) = by_name.get(k.as_str()).and_then(|ids| ids.iter().find(|h| !taken.contains(h))).copied() {
            taken.insert(h);
            m.set(kind, *f, h);
        }
    }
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

/// The id after the largest a plan uses or has handed out for `kind` (and any its link knows).
fn first_free(p: &Project, kind: Kind, base: Option<&Base>) -> u32 {
    let (counter, used) = match kind {
        Kind::Plan => (0, None),
        Kind::Calendar => (p.ids.calendar, p.calendars.iter().map(|c| c.id.0).max()),
        Kind::CustomField => (p.ids.custom_field, p.custom_fields.iter().map(|c| c.id.0).max()),
        Kind::Resource => (p.ids.resource, p.resources.iter().map(|c| c.id.0).max()),
        Kind::Task => (p.ids.task, p.tasks.iter().map(|c| c.id.0).max()),
        Kind::Assignment => (p.ids.assignment, p.assignments.iter().map(|c| c.id.0).max()),
    };
    counter.max(used.unwrap_or(0)).max(base.map_or(0, |b| b.max_id(kind))).saturating_add(1)
}

/// The link key of each of a file's items, by kind and id in the file.
pub(super) fn file_keys(file: &Project) -> HashMap<(Kind, u32), String> {
    let mut keys = HashMap::new();
    for kind in [Kind::Calendar, Kind::CustomField] {
        let mut seen = HashSet::new();
        for (id, name) in named(file, kind) {
            let part = name_in_key(&name);
            let key =
                if seen.insert(part.clone()) { format!("{}:{part}", kind.prefix()) } else { format!("{}:{part}#{id}", kind.prefix()) };
            keys.insert((kind, id), key);
        }
    }
    for t in &file.tasks {
        keys.insert((Kind::Task, t.id.0), format!("task:{}", t.id.0));
    }
    for r in &file.resources {
        keys.insert((Kind::Resource, r.id.0), format!("resource:{}", r.id.0));
    }
    for a in &file.assignments {
        keys.insert((Kind::Assignment, a.id.0), format!("assignment:{}/{}", a.task.0, a.resource.0));
    }
    keys
}

/// How the file's items were matched to the plan's.
struct Matching {
    maps: Maps,
    /// Each item's key in the link, by kind and id in this plan (provisional for new items).
    keys: HashMap<(Kind, u32), String>,
    first_new: BTreeMap<Kind, u32>,
    /// The pairs taken (file id, plan id).
    paired: Vec<(u32, u32)>,
}

/// Matches `file`'s items to `here`'s (see the module docs). `identity`: `file` is `here` passed
/// through Project XML (its task, resource and assignment ids are `here`'s). New items get
/// provisional ids above everything `here` and its link use.
fn match_items(here: &Project, file: &Project, base: Option<&Base>, pairs: &[(u32, u32)], identity: bool) -> Matching {
    let mut m = Maps::default();
    let keys_in_file = file_keys(file);
    let key = |kind: Kind, id: u32| keys_in_file.get(&(kind, id));
    let linked = |kind: Kind, id: u32| base.and_then(|b| key(kind, id).and_then(|k| b.items.get(k)));
    let here_ids = |kind: Kind| named(here, kind).into_iter().map(|(id, _)| id).collect::<HashSet<u32>>();

    // Calendars and custom fields: through the link when the plan still has the item (renamed
    // here or not), then by name, then the link's id for one no longer here.
    for kind in [Kind::Calendar, Kind::CustomField] {
        let ids = here_ids(kind);
        let mut taken = HashSet::new();
        let file_items = named(file, kind);
        for (f, _) in &file_items {
            if let Some(item) = linked(kind, *f)
                && ids.contains(&item.id)
                && taken.insert(item.id)
            {
                m.set(kind, *f, item.id);
            }
        }
        pair_by_name(&named(here, kind), &file_items, &mut m, kind, &mut taken);
        for (f, _) in &file_items {
            if let Some(item) = linked(kind, *f)
                && !m.has(kind, *f)
                && item.id != 0
                && !ids.contains(&item.id)
                && taken.insert(item.id)
            {
                m.set(kind, *f, item.id);
            }
        }
    }

    // Tasks and resources.
    let mut paired = Vec::new();
    let here_tasks = here_ids(Kind::Task);
    let mut taken: HashSet<u32> = HashSet::new();
    let file_task_ids: HashSet<u32> = file.tasks.iter().map(|t| t.id.0).collect();
    for (f, h) in pairs {
        if file_task_ids.contains(f) && !m.has(Kind::Task, *f) && here_tasks.contains(h) && taken.insert(*h) {
            m.set(Kind::Task, *f, *h);
            paired.push((*f, *h));
        }
    }
    if identity {
        for t in &file.tasks {
            if here_tasks.contains(&t.id.0) && taken.insert(t.id.0) {
                m.set(Kind::Task, t.id.0, t.id.0);
            }
        }
        let here_resources = here_ids(Kind::Resource);
        for r in &file.resources {
            if here_resources.contains(&r.id.0) {
                m.set(Kind::Resource, r.id.0, r.id.0);
            }
        }
    } else if let Some(b) = base {
        // Through the link: the plan's id for each item it knows, also one no longer here (taken
        // out here, or never taken in), so what refers to it reads the same as last time. Then
        // an item the link does not know (added in PlanCraft and exported since) by the same id
        // and name, when the link maps nothing to that id.
        let mut taken_resources: HashSet<u32> = HashSet::new();
        for (kind, used) in [(Kind::Task, &mut taken), (Kind::Resource, &mut taken_resources)] {
            let file_items = named(file, kind);
            for (f, _) in &file_items {
                if !m.has(kind, *f)
                    && let Some(item) = linked(kind, *f)
                    && item.id != 0
                    && used.insert(item.id)
                {
                    m.set(kind, *f, item.id);
                }
            }
            let known = b.ids(kind);
            let here_names: HashMap<u32, String> = named(here, kind).into_iter().collect();
            for (f, name) in &file_items {
                if !m.has(kind, *f)
                    && linked(kind, *f).is_none()
                    && !known.contains(f)
                    && here_names.get(f) == Some(name)
                    && used.insert(*f)
                {
                    m.set(kind, *f, *f);
                }
            }
            // Then by outline path, then by name, each the only one on both sides among the items
            // the link does not know (a task written back from PlanCraft while the plan's link to
            // the file was undone, or never saved).
            let unknown_file: HashSet<u32> =
                file_items.iter().map(|(f, _)| *f).filter(|f| !m.has(kind, *f) && linked(kind, *f).is_none()).collect();
            let unknown_here: HashSet<u32> = here_names.keys().copied().filter(|h| !known.contains(h) && !used.contains(h)).collect();
            let only = |list: Vec<(u32, String)>, keep: &HashSet<u32>| {
                list.into_iter().filter(|(id, n)| keep.contains(id) && !n.is_empty()).collect::<Vec<_>>()
            };
            if kind == Kind::Task {
                let mut paths = HashMap::new();
                let (hp, fp) = (outline_paths(here, &mut paths), outline_paths(file, &mut paths));
                let hp: Vec<(u32, u32)> = hp.into_iter().filter(|(id, _)| unknown_here.contains(id)).collect();
                let fp: Vec<(u32, u32)> = fp.into_iter().filter(|(id, _)| unknown_file.contains(id)).collect();
                pair_unique(&hp, &fp, &mut m, kind, used);
            }
            pair_unique(&only(named(here, kind), &unknown_here), &only(named(file, kind), &unknown_file), &mut m, kind, used);
        }
    } else {
        let file_names = named(file, Kind::Task);
        let here_names = named(here, Kind::Task);
        let here_by_id: HashMap<u32, &str> = here_names.iter().map(|(id, n)| (*id, n.as_str())).collect();
        // Same unique id and the same name.
        for (f, n) in &file_names {
            if !m.has(Kind::Task, *f) && !n.is_empty() && here_by_id.get(f) == Some(&n.as_str()) && taken.insert(*f) {
                m.set(Kind::Task, *f, *f);
            }
        }
        let mut paths = HashMap::new();
        let (here_paths, file_paths) = (outline_paths(here, &mut paths), outline_paths(file, &mut paths));
        pair_unique(&here_paths, &file_paths, &mut m, Kind::Task, &mut taken);
        let nonempty = |list: Vec<(u32, String)>| list.into_iter().filter(|(_, n)| !n.is_empty()).collect::<Vec<_>>();
        pair_unique(&nonempty(here_names), &nonempty(file_names), &mut m, Kind::Task, &mut taken);
        let mut taken_resources = HashSet::new();
        pair_by_name(&named(here, Kind::Resource), &named(file, Kind::Resource), &mut m, Kind::Resource, &mut taken_resources);
    }

    // New items: provisional ids.
    let mut first_new = BTreeMap::new();
    for kind in [Kind::Calendar, Kind::CustomField, Kind::Resource, Kind::Task] {
        let mut next = first_free(here, kind, base);
        first_new.insert(kind, next);
        for (f, _) in named(file, kind) {
            if !m.has(kind, f) {
                m.set(kind, f, next);
                next = next.saturating_add(1);
            }
        }
    }

    // Assignments: by the task and resource they join.
    let here_pairs: HashMap<(u32, u32), u32> = here.assignments.iter().map(|a| ((a.task.0, a.resource.0), a.id.0)).collect();
    let here_assignments: HashSet<u32> = here.assignments.iter().map(|a| a.id.0).collect();
    let mut next = first_free(here, Kind::Assignment, base);
    first_new.insert(Kind::Assignment, next);
    let mut used = HashSet::new();
    for a in &file.assignments {
        let pair = (m.get(Kind::Task, a.task.0), m.get(Kind::Resource, a.resource.0));
        // One the plan does not have keeps the id the link gave it (so it is not new each time).
        let kept = linked(Kind::Assignment, a.id.0).map(|i| i.id).filter(|id| *id != 0 && !here_assignments.contains(id));
        match here_pairs.get(&pair) {
            Some(id) if used.insert(*id) => m.set(Kind::Assignment, a.id.0, *id),
            _ if kept.is_some_and(|id| used.insert(id)) => m.set(Kind::Assignment, a.id.0, kept.unwrap_or_default()),
            _ => {
                m.set(Kind::Assignment, a.id.0, next);
                next = next.saturating_add(1);
            }
        }
    }

    let mut keys: HashMap<(Kind, u32), String> = keys_in_file.into_iter().map(|((kind, id), key)| ((kind, m.get(kind, id)), key)).collect();
    keys.insert((Kind::Plan, 0), "plan".to_string());
    Matching { maps: m, keys, first_new, paired }
}

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

/// Lists split into one value per entry (a custom field's value, one baseline).
const SPLIT: [&str; 3] = ["custom", "baselines", "interim"];
/// Top-level values of a plan an update never compares: fixed for its lifetime, worked out,
/// lists compared item by item, or what Project XML does not carry (of Critical Chain mode, the
/// file has only what reading it rebuilds: the plan keeps its own records).
const PLAN_SKIP: [&str; 17] = [
    "ccpm",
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
            // A buffer's details are rebuilt from the file's links when it is read: the plan's own stay.
            (_, "id" | "sched") | (Kind::Task, "outline_level" | "buffer") | (Kind::Assignment, "task" | "resource") => {}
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
    fields.iter().filter(|(k, _)| k.len() <= MAX_LINK_KEY).map(|(k, v)| (k.clone(), fingerprint(v))).collect()
}

/// Whether `fields` are what `item` recorded.
fn unchanged(fields: &BTreeMap<String, Value>, item: &LinkItem) -> bool {
    let f = fingerprints(fields);
    f.len() == item.f.len() && f.iter().all(|(k, v)| item.f.get(k) == Some(v))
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
pub(super) fn projection(here: &Project) -> PlanResult<Project> {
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

/// Whether a file at another path holds the plan a link recorded: most of its tasks are known
/// to the link by id, with the name the link recorded.
fn same_plan(base: &Base, file: &Project) -> bool {
    let known = file
        .tasks
        .iter()
        .filter(|t| {
            base.items.get(&format!("task:{}", t.id.0)).and_then(|i| i.f.get("name")) == Some(&fingerprint(&Value::String(t.name.clone())))
        })
        .count();
    !file.tasks.is_empty() && known.saturating_mul(2) >= file.tasks.len()
}

/// Names of a plan's tasks and resources, for labels.
struct Names<'a> {
    tasks: HashMap<u32, &'a str>,
    resources: HashMap<u32, &'a str>,
}

impl<'a> Names<'a> {
    fn of(p: &'a Project) -> Self {
        Names {
            tasks: p.tasks.iter().map(|t| (t.id.0, t.name.as_str())).collect(),
            resources: p.resources.iter().map(|r| (r.id.0, r.name.as_str())).collect(),
        }
    }
}

/// An item's name for a change (`item` as `here` holds it when it does, else as the file does).
fn label(kind: Kind, item: &Map<String, Value>, names: [&Names; 2]) -> String {
    match kind {
        Kind::Plan => "Plan".into(),
        Kind::Assignment => {
            let id = |k: &str| item.get(k).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
            let task = names.iter().find_map(|n| n.tasks.get(&id("task"))).copied().unwrap_or_default();
            let res = names.iter().find_map(|n| n.resources.get(&id("resource"))).copied().unwrap_or_default();
            format!("{res} on {task}")
        }
        _ => item.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
    }
}

/// Works out what updating `here` from a file's plan (`file`, as read from `path`, with what
/// reading it noted) would change. `pairs`: tasks paired by hand (the file's id, the plan's).
pub fn prepare(here: &Project, file: Project, path: &str, notes: Vec<String>, pairs: &[(u32, u32)]) -> PlanResult<Update> {
    prepare_in(here, &projection(here)?, file, path, notes, pairs)
}

/// [`prepare`], with `here`'s projection worked out already (it is the slow part).
pub(super) fn prepare_in(
    here: &Project,
    proj: &Project,
    file: Project,
    path: &str,
    notes: Vec<String>,
    pairs: &[(u32, u32)],
) -> PlanResult<Update> {
    let link = here.project_xml.as_deref();
    let read = link.filter(|l| !l.items.is_empty()).map(Base::read);
    let (base, linked_to) = match (link, read) {
        (Some(l), Some(b)) if l.file == path => (Some(b), None),
        (Some(l), Some(b)) if same_plan(&b, &file) => (Some(b), Some(l.file.clone())),
        (Some(l), _) if l.file != path => (None, Some(l.file.clone())),
        _ => (None, None),
    };
    let base = base.as_ref();
    let matching = match_items(here, &file, base, pairs, false);
    let file_tasks: Vec<u32> = file.tasks.iter().map(|t| t.id.0).collect();
    let file_names: HashMap<u32, String> = file.tasks.iter().map(|t| (t.id.0, t.name.clone())).collect();
    let mut st = file;
    remap(&mut st, &matching.maps);
    let first_new = matching.first_new.clone();
    let is_new = |kind: Kind, id: u32| first_new.get(&kind).is_some_and(|f| id >= *f);

    let (ps, fs, here_top) = (state(proj)?, state(&st)?, state(here)?);
    let here_items: HashMap<Kind, HashMap<u32, &Map<String, Value>>> =
        Kind::LISTS.iter().map(|k| (*k, items_of(&here_top, *k).into_iter().collect())).collect();
    let item_base = |kind: Kind, id: u32| base.and_then(|b| matching.keys.get(&(kind, id)).and_then(|k| b.items.get(k)));
    // The plan's ids the link maps to, with what it recorded and the key.
    let mut linked: HashMap<(Kind, u32), (&String, &LinkItem)> = HashMap::new();
    if let Some(b) = base {
        for (k, item) in &b.items {
            if let Some(kind) = Kind::of_key(k)
                && item.id != 0
            {
                linked.insert((kind, item.id), (k, item));
            }
        }
    }
    let (here_names, file_names_of) = (Names::of(here), Names::of(&st));
    let key_of = |kind: Kind, id: u32| matching.keys.get(&(kind, id)).cloned().unwrap_or_else(|| format!("here:{}:{id}", kind.prefix()));

    let mut changes: Vec<Change> = Vec::new();
    let mut push = |key: String,
                    kind: Kind,
                    id: u32,
                    label: String,
                    what: What,
                    (origin, default): (Origin, bool),
                    here: Option<Value>,
                    file: Option<Value>| {
        let index = changes.len();
        changes.push(Change { index, key, kind, id, label, what, origin, default, here, file });
    };

    // The plan's own values.
    let (hf, ff) = (plan_fields(&ps), plan_fields(&fs));
    let plan_base = base.and_then(|b| b.items.get("plan"));
    for field in hf.keys().chain(ff.keys()).collect::<BTreeSet<_>>() {
        let (h, f) = (hf.get(field), ff.get(field));
        if h == f {
            continue;
        }
        if let Some(how) = classify(plan_base, field, h, f) {
            push("plan".into(), Kind::Plan, 0, "Plan".into(), What::Field { field: field.clone() }, how, h.cloned(), f.cloned());
        }
    }

    for kind in Kind::LISTS {
        let proj_items: HashMap<u32, &Map<String, Value>> = items_of(&ps, kind).into_iter().collect();
        let here_list = here_items.get(&kind);
        let file_items = items_of(&fs, kind);
        let file_ids: HashSet<u32> = file_items.iter().map(|(id, _)| *id).collect();
        for (id, item) in &file_items {
            let ff = item_fields(kind, item);
            let in_plan = here_list.and_then(|l| l.get(id));
            if let (Some(h), Some(mine)) = (proj_items.get(id), in_plan) {
                let hf = item_fields(kind, h);
                let b = item_base(kind, *id);
                let name = label(kind, mine, [&here_names, &file_names_of]);
                for field in hf.keys().chain(ff.keys()).collect::<BTreeSet<_>>() {
                    let (hv, fv) = (hf.get(field), ff.get(field));
                    if hv == fv {
                        continue;
                    }
                    if let Some(how) = classify(b, field, hv, fv) {
                        push(
                            key_of(kind, *id),
                            kind,
                            *id,
                            name.clone(),
                            What::Field { field: field.clone() },
                            how,
                            hv.cloned(),
                            fv.cloned(),
                        );
                    }
                }
            } else if in_plan.is_none() {
                let name = label(kind, item, [&file_names_of, &here_names]);
                match item_base(kind, *id) {
                    // Known before, not here now: taken out here (or never taken in).
                    Some(b) if unchanged(&ff, b) => {}
                    Some(_) => push(key_of(kind, *id), kind, *id, name, What::Added, (Origin::Both, false), None, None),
                    None => {
                        let origin = if base.is_some() { Origin::File } else { Origin::Unknown };
                        push(key_of(kind, *id), kind, *id, name, What::Added, (origin, true), None, None);
                    }
                }
            }
        }
        for (id, item) in items_of(&ps, kind) {
            let Some(mine) = here_list.and_then(|l| l.get(&id)) else { continue };
            if file_ids.contains(&id) {
                continue;
            }
            let name = label(kind, mine, [&here_names, &file_names_of]);
            match (base, linked.get(&(kind, id))) {
                (Some(_), Some((key, b))) => {
                    let how = if unchanged(&item_fields(kind, item), b) { (Origin::File, true) } else { (Origin::Both, false) };
                    push((*key).clone(), kind, id, name, What::Removed, how, None, None);
                }
                // Added here since: kept.
                (Some(_), None) => {}
                (None, _) => {
                    push(format!("here:{}:{id}", kind.prefix()), kind, id, name, What::Removed, (Origin::Unknown, false), None, None)
                }
            }
        }
    }

    // The outline: the order and levels of the tasks on both sides (and, linked, in the link).
    let seq = |p: &Project| p.tasks.iter().map(|t| (t.id.0, t.outline_level)).collect::<Vec<_>>();
    let (here_seq, file_seq) = (seq(proj), seq(&st));
    let base_seq: Option<Vec<(u32, u16)>> = base.map(|b| {
        b.order
            .iter()
            .filter_map(|(uid, level)| b.items.get(&format!("task:{uid}")).filter(|i| i.id != 0).map(|i| (i.id, *level)))
            .collect()
    });
    let in_file: HashSet<u32> = file_seq.iter().map(|(id, _)| *id).collect();
    let in_base: Option<HashSet<u32>> = base_seq.as_ref().map(|b| b.iter().map(|(id, _)| *id).collect());
    let common: HashSet<u32> =
        here_seq.iter().map(|(id, _)| *id).filter(|id| in_file.contains(id) && in_base.as_ref().is_none_or(|b| b.contains(id))).collect();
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
    if let Some(how) = outline {
        push("outline".into(), Kind::Task, 0, "All tasks".into(), What::Outline { moved: moved.max(1) }, how, None, None);
    }

    let matched_here = matching.maps.targets(Kind::Task);
    let new_in_file = file_tasks
        .iter()
        .filter(|f| is_new(Kind::Task, matching.maps.get(Kind::Task, **f)))
        .map(|f| Unmatched { id: *f, name: file_names.get(f).cloned().unwrap_or_default() })
        .collect();
    let unmatched_here =
        here.tasks.iter().filter(|t| !matched_here.contains(&t.id.0)).map(|t| Unmatched { id: t.id.0, name: t.name.clone() }).collect();
    let paired = matching
        .paired
        .iter()
        .map(|(f, h)| {
            let theirs = Unmatched { id: *f, name: file_names.get(f).cloned().unwrap_or_default() };
            let ours = Unmatched { id: *h, name: here_names.tasks.get(h).copied().unwrap_or_default().to_string() };
            (theirs, ours)
        })
        .collect();
    // Critical Chain records are the plan's (not compared above): say when the file's differ.
    let mut notes = notes;
    let common: HashSet<u32> = proj.tasks.iter().map(|t| t.id.0).filter(|id| st.tasks.iter().any(|t| t.id.0 == *id)).collect();
    let chain_of = |p: &Project| {
        let chain: Vec<u32> = p.ccpm.iter().flat_map(|c| c.critical_chain.iter().map(|t| t.0)).filter(|id| common.contains(id)).collect();
        let buffers: Vec<(u32, crate::ccpm::BufferKind)> =
            p.tasks.iter().filter(|t| common.contains(&t.id.0)).filter_map(|t| t.buffer.as_ref().map(|b| (t.id.0, b.kind))).collect();
        (p.ccpm.is_some(), chain, buffers)
    };
    if chain_of(proj) != chain_of(&st) {
        notes.push("the file's Critical Chain data (buffers, the critical chain) differs from the plan's: an update keeps the plan's, and Save Back writes it into the file".into());
    }
    Ok(Update {
        file: path.to_string(),
        linked: base.is_some(),
        linked_to,
        changes,
        notes,
        new_in_file,
        unmatched_here,
        pairs: matching.paired.clone(),
        paired,
        state: st,
        keys: matching.keys,
        first_new,
        file_tasks,
        ids: here.ids.clone(),
        taken_before: base.map(|b| b.items.iter().filter(|(_, i)| i.taken).map(|(k, _)| k.clone()).collect()).unwrap_or_default(),
    })
}

/// What the plan changed since its link recorded the file (Save Back writes only those items).
pub(super) struct HereChanges {
    /// Items the link knows whose values the plan changed, by kind and the plan's id.
    pub(super) items: HashSet<(Kind, u32)>,
    /// The plan's own values changed.
    pub(super) plan: bool,
}

/// Which items the plan changed since `base` recorded the file (as Project XML carries them).
pub(super) fn here_changes(proj: &Project, base: &Base) -> PlanResult<HereChanges> {
    let top = state(proj)?;
    let by_id: HashMap<(Kind, u32), &LinkItem> = base
        .items
        .iter()
        .filter(|(_, i)| i.id != 0 && i.taken)
        .filter_map(|(k, i)| Kind::of_key(k).map(|kind| ((kind, i.id), i)))
        .collect();
    let mut items = HashSet::new();
    for kind in Kind::LISTS {
        for (id, item) in items_of(&top, kind) {
            if let Some(b) = by_id.get(&(kind, id))
                && !unchanged(&item_fields(kind, item), b)
            {
                items.insert((kind, id));
            }
        }
    }
    let plan = base.items.get("plan").is_none_or(|b| !unchanged(&plan_fields(&top), b));
    Ok(HereChanges { items, plan })
}

/// What a file Save Back wrote gives differently than the plan holds (nothing, when it holds the
/// plan): every item of the plan must be in it with the values Project XML carries of it (`proj`,
/// the plan passed through Project XML), in the plan's order and outline, and it must hold no
/// task or resource the plan does not, except those `uids` says the plan never took in.
pub(super) fn verify_saved(here: &Project, proj: &Project, file: &Project, uids: &HashMap<String, (u32, bool)>) -> PlanResult<Vec<String>> {
    let items = uids.iter().map(|(k, (id, taken))| (k.clone(), LinkItem { id: *id, taken: *taken, f: HashMap::new() })).collect();
    let base = Base { items, order: Vec::new() };
    let m = match_items(here, file, Some(&base), &[], false);
    let mut st = file.clone();
    remap(&mut st, &m.maps);
    let (ps, fs) = (state(proj)?, state(&st)?);
    let mut out = Vec::new();
    let (hp, fp) = (plan_fields(&ps), plan_fields(&fs));
    for field in hp.keys().chain(fp.keys()).collect::<BTreeSet<_>>() {
        if hp.get(field) != fp.get(field) {
            out.push(format!("the plan's {field}"));
        }
    }
    let names = Names::of(here);
    let plan_ids = |top: &Map<String, Value>, kind: Kind| items_of(top, kind).into_iter().map(|(id, _)| id).collect::<HashSet<u32>>();
    let (plan_tasks, plan_resources) = (plan_ids(&ps, Kind::Task), plan_ids(&ps, Kind::Resource));
    for kind in Kind::LISTS {
        let file_items: HashMap<u32, &Map<String, Value>> = items_of(&fs, kind).into_iter().collect();
        for (id, item) in items_of(&ps, kind) {
            let name = label(kind, item, [&names, &names]);
            match file_items.get(&id) {
                None => out.push(format!("{} {name} is missing", kind.noun())),
                Some(f) => {
                    let (a, b) = (item_fields(kind, item), item_fields(kind, f));
                    let differ: Vec<&String> =
                        a.keys().chain(b.keys()).collect::<BTreeSet<_>>().into_iter().filter(|k| a.get(*k) != b.get(*k)).collect();
                    if !differ.is_empty() {
                        out.push(format!("{} {name}: {}", kind.noun(), differ.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
                    }
                }
            }
        }
        let mine = plan_ids(&ps, kind);
        for (id, item) in items_of(&fs, kind) {
            if mine.contains(&id) {
                continue;
            }
            let kept = |k: Kind, i: u32| m.keys.get(&(k, i)).and_then(|key| uids.get(key)).is_some_and(|(_, taken)| !taken);
            let allowed = match kind {
                // The file's own calendars and fields stay, used or not.
                Kind::Calendar | Kind::CustomField | Kind::Plan => true,
                Kind::Task | Kind::Resource => kept(kind, id),
                Kind::Assignment => {
                    let of = |k: &str| item.get(k).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
                    !plan_tasks.contains(&of("task")) || !plan_resources.contains(&of("resource"))
                }
            };
            if !allowed {
                out.push(format!("an extra {} {}", kind.noun(), label(kind, item, [&names, &names])));
            }
        }
    }
    let seq = |p: &Project, keep: &HashSet<u32>| {
        p.tasks.iter().filter(|t| keep.contains(&t.id.0)).map(|t| (t.id.0, t.outline_level)).collect::<Vec<_>>()
    };
    if seq(proj, &plan_tasks) != seq(&st, &plan_tasks) {
        out.push("the task order or outline".into());
    }
    // Critical Chain records are not compared as values above (an update keeps the plan's own):
    // the mode, the critical chain and the buffers' kinds must read back as written.
    let chain_of = |p: &Project| {
        let buffers: Vec<(u32, crate::ccpm::BufferKind)> =
            p.tasks.iter().filter(|t| plan_tasks.contains(&t.id.0)).filter_map(|t| t.buffer.as_ref().map(|b| (t.id.0, b.kind))).collect();
        (p.ccpm.as_ref().map(|c| c.critical_chain.clone()), buffers)
    };
    if chain_of(proj) != chain_of(&st) {
        out.push("the Critical Chain data".into());
    }
    Ok(out)
}

/// Reads a Project XML file and works out what updating `here` from it would change. `path`
/// should be absolute (it is what the plan's link records).
pub fn prepare_file(here: &Project, path: &std::path::Path, pairs: &[(u32, u32)]) -> Result<Update, String> {
    let (file, notes) = super::load(path).map_err(|e| e.to_string())?;
    prepare(here, file, &path.to_string_lossy(), notes, pairs).map_err(|e| e.to_string())
}

/// The link a plan just imported from `path` starts with: every item is its own.
pub fn link_for_import(p: &Project, path: &str) -> XmlLink {
    let m = match_items(p, p, None, &[], true);
    let file_tasks: Vec<u32> = p.tasks.iter().map(|t| t.id.0).collect();
    new_link(p, &m.keys, &|_, _, _| true, path, &file_tasks).unwrap_or_else(|_| XmlLink { file: path.to_string(), ..XmlLink::default() })
}

/// The link of a plan just saved back to `path` (Save Back to Project XML), recording `file` (the
/// file as written, read back) whose tasks and resources have the unique ids `uids` gives
/// (file id → the plan's id, and whether the plan took it in).
pub(super) fn link_for_saved(here: &Project, file: &Project, uids: &HashMap<String, (u32, bool)>, path: &str) -> PlanResult<XmlLink> {
    let items = uids.iter().map(|(k, (id, taken))| (k.clone(), LinkItem { id: *id, taken: *taken, f: HashMap::new() })).collect();
    let base = Base { items, order: Vec::new() };
    let m = match_items(here, file, Some(&base), &[], false);
    let file_tasks: Vec<u32> = file.tasks.iter().map(|t| t.id.0).collect();
    let mut st = file.clone();
    remap(&mut st, &m.maps);
    // Taken in: what the plan holds (an item the file keeps that the plan never took in, and
    // what refers to one, is not the plan's).
    let top = state(here)?;
    let held: HashSet<(Kind, u32)> = Kind::LISTS.iter().flat_map(|k| items_of(&top, *k).into_iter().map(move |(id, _)| (*k, id))).collect();
    let taken = |kind: Kind, id: u32, key: &str| held.contains(&(kind, id)) || uids.get(key).is_some_and(|(_, t)| *t);
    new_link(&st, &m.keys, &taken, path, &file_tasks)
}

/// A link to `path` recording `file` (in the plan's ids), each item under its key in `keys`;
/// `taken` says whether the plan took an item in.
fn new_link(
    file: &Project,
    keys: &HashMap<(Kind, u32), String>,
    taken: &dyn Fn(Kind, u32, &str) -> bool,
    path: &str,
    file_tasks: &[u32],
) -> PlanResult<XmlLink> {
    let top = state(file)?;
    let mut items: Vec<Packed> = vec![("plan".to_string(), 0, true, fingerprints(&plan_fields(&top)))];
    for kind in Kind::LISTS {
        for (id, item) in items_of(&top, kind) {
            let Some(key) = keys.get(&(kind, id)) else { continue };
            if key.len() <= MAX_LINK_KEY {
                items.push((key.clone(), id, taken(kind, id, key), fingerprints(&item_fields(kind, item))));
            }
        }
    }
    let order: Vec<(u32, u16)> = file_tasks.iter().zip(&file.tasks).map(|(uid, t)| (*uid, t.outline_level)).collect();
    Ok(pack(path, items, &order))
}

// ---------------------------------------------------------------------------
// Applying
// ---------------------------------------------------------------------------

/// Inserts each of `extra` (in their own order) into `seq` after the nearest item before it in
/// `order` that is placed by then (at the start when there is none).
fn insert_after_anchors(seq: &mut Vec<u32>, extra: &[u32], order: &[u32]) {
    let at: HashMap<u32, usize> = order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut placed: HashSet<u32> = seq.iter().copied().collect();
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
    if p.ids != u.ids {
        return Err(PlanError::Invalid("the plan changed since the update was worked out; work it out again".into()));
    }
    let picked: Vec<&Change> = u.changes.iter().filter(|c| chosen.contains(&c.index)).collect();
    let added: HashSet<(Kind, u32)> = picked.iter().filter(|c| c.what == What::Added).map(|c| (c.kind, c.id)).collect();
    let removed: HashSet<(Kind, u32)> = picked.iter().filter(|c| c.what == What::Removed).map(|c| (c.kind, c.id)).collect();
    let outline = picked.iter().any(|c| matches!(c.what, What::Outline { .. }));

    // Fresh ids: for the items taken in, and once for each item new in the file (so what refers
    // to one left out reads the same next time; the link keeps its id). An item the link knew
    // that is not taken in keeps the id the link gave it.
    let mut real = Maps::default();
    let st_top = state(&u.state)?;
    let here_top = state(p)?;
    for kind in Kind::LISTS {
        let here: HashSet<u32> = items_of(&here_top, kind).iter().map(|(id, _)| *id).collect();
        let first = u.first_new.get(&kind).copied().unwrap_or(u32::MAX);
        let mut ids: Vec<u32> = items_of(&st_top, kind).iter().map(|(id, _)| *id).filter(|id| !here.contains(id)).collect();
        ids.sort_unstable();
        for id in ids {
            if added.contains(&(kind, id)) || id >= first {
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
    }
    let mut st = u.state.clone();
    remap(&mut st, &real);
    // The counters past every id the plan now uses or the link keeps for items not taken in, so
    // a new item never takes one of theirs.
    let past = |ids: &mut u32, used: Option<u32>| *ids = (*ids).max(used.unwrap_or(0));
    past(&mut p.ids.task, st.tasks.iter().map(|t| t.id.0).max());
    past(&mut p.ids.resource, st.resources.iter().map(|r| r.id.0).max());
    past(&mut p.ids.assignment, st.assignments.iter().map(|a| a.id.0).max());
    past(&mut p.ids.calendar, st.calendars.iter().map(|c| c.id.0).max());
    past(&mut p.ids.custom_field, st.custom_fields.iter().map(|f| f.id.0).max());
    let id_of = |kind: Kind, id: u32| real.get(kind, id);
    let added_real: HashSet<(Kind, u32)> = added.iter().map(|(k, id)| (*k, id_of(*k, *id))).collect();
    let keys_real: HashMap<(Kind, u32), String> = u.keys.iter().map(|((k, id), key)| ((*k, id_of(*k, *id)), key.clone())).collect();

    let mut top = here_top;
    top.insert("ids".into(), serde_json::to_value(&p.ids).map_err(|e| PlanError::Internal(e.to_string()))?);
    let fs = state(&st)?;
    let mut done = Applied { outline, ..Applied::default() };
    let file_items: HashMap<(Kind, u32), &Map<String, Value>> =
        Kind::LISTS.iter().flat_map(|k| items_of(&fs, *k).into_iter().map(move |(id, item)| ((*k, id), item))).collect();
    let mut fields: HashMap<(Kind, u32), FieldValues> = HashMap::new();
    let mut from_file: HashSet<(Kind, u32, &str)> = HashSet::new();
    for c in &picked {
        let What::Field { field } = &c.what else { continue };
        if c.kind == Kind::Plan {
            set_path(&mut top, field, get_path(&fs, field));
            done.changed = done.changed.saturating_add(1);
            continue;
        }
        let value = file_items.get(&(c.kind, c.id)).and_then(|f| get_path(f, field)).cloned();
        fields.entry((c.kind, c.id)).or_default().push((field, value));
        from_file.insert((c.kind, c.id, field.as_str()));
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
        list.retain(|v| {
            let id = v.get("id").and_then(Value::as_u64).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
            !removed.contains(&(kind, id))
        });
        let new_items: Vec<(u32, Value)> = items_of(&fs, kind)
            .into_iter()
            .filter(|(id, _)| added_real.contains(&(kind, *id)))
            .map(|(id, item)| {
                let mut item = item.clone();
                item.remove("sched");
                (id, Value::Object(item))
            })
            .collect();
        if kind != Kind::Task {
            list.extend(new_items.into_iter().map(|(_, v)| v));
            continue;
        }
        // Tasks: in the file's order (the outline taken in) or this plan's, the others placed
        // after the task they follow on their side.
        let file_order: Vec<u32> = st.tasks.iter().map(|t| t.id.0).collect();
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
            let placed: HashSet<u32> = seq.iter().copied().collect();
            let extra: Vec<u32> = here_order.iter().copied().filter(|id| !placed.contains(id)).collect();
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
    keep_what_the_file_cannot_carry(&mut out, p, &from_file);
    let _ = crate::limits::sanitize(&mut out);
    // Counted as the plan holds them now (an assignment of a resource not taken in is dropped).
    let out_top = state(&out)?;
    let now: HashSet<(Kind, u32)> =
        Kind::LISTS.iter().flat_map(|k| items_of(&out_top, *k).into_iter().map(move |(id, _)| (*k, id))).collect();
    // Taken in: what the plan holds, and what it held before (taken out here since).
    let taken = |kind: Kind, id: u32, key: &str| now.contains(&(kind, id)) || u.taken_before.contains(key);
    let link = new_link(&st, &keys_real, &taken, &u.file, &u.file_tasks)?;
    out.project_xml = Some(std::sync::Arc::new(link));
    done.removed = removed.len();
    done.added = added_real.iter().filter(|k| now.contains(k)).count();
    *p = out;
    Ok(done)
}

/// Puts back what a value taken from the file cannot hold: a task's links to other projects'
/// tasks (the file has only its own tasks), and logged time (a file's actual work includes it).
/// A milestone's members come back from the file as finish-to-start links, which they are not.
fn keep_what_the_file_cannot_carry(out: &mut Project, before: &Project, from_file: &HashSet<(Kind, u32, &str)>) {
    let before_tasks: HashMap<TaskId, &crate::model::Task> = before.tasks.iter().map(|t| (t.id, t)).collect();
    for t in &mut out.tasks {
        if !from_file.contains(&(Kind::Task, t.id.0, "predecessors")) {
            continue;
        }
        let Some(old) = before_tasks.get(&t.id) else { continue };
        let members: HashSet<TaskId> = old.members.iter().filter_map(TaskRef::local).collect();
        t.predecessors
            .retain(|d| !(d.kind == LinkType::FS && d.lag.is_zero() && d.predecessor.local().is_some_and(|id| members.contains(&id))));
        for d in old.predecessors.iter().filter(|d| d.predecessor.local().is_none()) {
            if !t.predecessors.iter().any(|x| x.predecessor == d.predecessor) {
                t.predecessors.push(*d);
            }
        }
    }
    let mut logged: HashMap<(TaskId, ResourceId), i64> = HashMap::new();
    for e in &before.time_entries {
        let sum = logged.entry((e.task, e.resource)).or_insert(0);
        *sum = sum.saturating_add(e.minutes);
    }
    for a in &mut out.assignments {
        if from_file.contains(&(Kind::Assignment, a.id.0, "actual_work"))
            && let Some(minutes) = logged.get(&(a.task, a.resource))
        {
            a.actual_work = a.actual_work.saturating_sub(*minutes).max(0);
        }
    }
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
        ("predecessors", Value::Array(list)) => {
            let names: HashMap<u32, &str> = p.tasks.iter().map(|t| (t.id.0, t.name.as_str())).collect();
            list.iter()
                .take(20)
                .map(|d| {
                    let id = d.get("predecessor").and_then(Value::as_u64).and_then(|i| u32::try_from(i).ok());
                    let name = id.and_then(|i| names.get(&i)).map_or("a task", |n| n);
                    let kind = d.get("kind").and_then(Value::as_str).unwrap_or("FS");
                    format!("{name} ({kind})")
                })
                .collect::<Vec<_>>()
                .join(", ")
        }
        (_, Value::String(t)) if looks_like_datetime(t) => t.replace('T', " ").trim_end_matches(":00").to_string(),
        (_, Value::String(t)) => t.clone(),
        (_, Value::Bool(b)) => (if *b { "yes" } else { "no" }).to_string(),
        (_, Value::Null) => "(none)".into(),
        (_, Value::Number(n)) => n.to_string(),
        (_, other) => serde_json::to_string(other).unwrap_or_default(),
    };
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
