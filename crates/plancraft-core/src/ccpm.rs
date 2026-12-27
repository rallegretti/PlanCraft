//! Critical Chain scheduling (CCPM): an optional mode, off unless a plan turns it on.
//!
//! Each task may have a *focused* estimate (aggressive, about even odds) and a *safe* one (with
//! the usual safety). Turning the mode on ([`Project::enable_critical_chain`]):
//!
//! 1. puts each automatically scheduled, unstarted task on its focused estimate (its work
//!    follows, as when a duration is typed; manual, started and elapsed tasks keep theirs), and,
//!    unless the settings say not to, levels resources on those durations;
//! 2. finds the *critical chain*: from the task that finishes last, back through what drives
//!    each task, a link or a work resource it waits for, the one leaving the smallest gap within
//!    a working day (leveling moves tasks by whole days). Where people are shared it can differ
//!    from the critical path. Steps where a task waits for a resource get a link while the mode
//!    is on, the chain loses its leveling delays, and its first task is held where it starts
//!    (Start No Earlier Than) when links would otherwise move it;
//! 3. finds the *feeding chains*, the chains of other tasks linked into a critical chain task,
//!    and the *dangling* ones, tasks that lead nowhere near it (warned about, as no buffer
//!    protects them);
//! 4. pools the safety taken out of each chain's tasks into a buffer row: a *project buffer*
//!    after the critical chain (before its finish milestone), when asked for a *milestone buffer*
//!    before each milestone on the critical chain, and a *feeding buffer* where each feeding
//!    chain joins it (at the buffer, when it joins a buffered milestone). A feeding buffer only
//!    gets the room there is in front of the chain ([`Buffer::shortened_by`] says what it lacks)
//!    and is due when the chain task starts, so it never pushes the critical chain; the end of
//!    its feeding chain then runs as late as possible, up to a task with other successors or one
//!    sharing a resource with a task it would run into;
//! 5. gives a *phase buffer* to each chain that ends before a task held by a date (a Start No
//!    Earlier Than or Must Start On date of its own, or a summary's Start No Earlier Than date,
//!    with nothing driving it closely): phases planned on fixed dates rather than links. The
//!    task is the one the chain is linked to, or else the first task held by a date of the next
//!    row after the chain's end in the outline (at its level, then its summary's, and so on up)
//!    that has one starting later than the chain: a row whose first such task starts with the
//!    chain runs alongside it (a stream of the same phase, or another project in the same file
//!    starting with it), not after it. The buffer goes right after the chain, at its full size,
//!    and moves nothing: a phase running into the next one's date shows as an overlap
//!    ([`CcpmReport::overlaps`]);
//! 6. reports the *focused finish* (the end of the critical chain) and the *committed finish*
//!    (the end of the project buffer).
//!
//! Buffers are task rows with a duration, no work and no resources ([`crate::model::Task::buffer`]),
//! placed where no summary above them has links. Turning the mode off
//! ([`Project::disable_critical_chain`]) takes them out (rows indented under one are kept) with
//! the links it added, puts back each task's leveling delay, and puts back its duration (with
//! its work) and constraint unless they were changed meanwhile. Both are ordinary edits: undo
//! takes them back.
//!
//! Buffer sizes ([`BufferMethod`]): *cut and paste*, half the chain's safety (the classic
//! default); *root square error*, the square root of the sum of each task's safety squared
//! (smaller for long chains, as not every task overruns at once); or a *percentage* of the
//! chain's focused length. A task's safety is its safe estimate less its focused one (none for a
//! task that keeps its duration).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::calendar::WorkCal;
use crate::dates::{Date, DateTime, add_minutes};
use crate::duration::{Lag, Minutes};
use crate::ids::{AssignmentId, ResourceId, TaskId};
use crate::leveling::{LevelingOptions, level_resources};
use crate::model::{
    Constraint, ConstraintKind, Dependency, LinkType, Project, ResourceType, ScheduleMode, Task, TaskKind, TaskRef, TaskType,
};
use crate::ops::{PlanError, PlanResult};
use crate::schedule::{project_calendar, recalculate};

/// The largest percentage [`BufferMethod::Percent`] takes.
pub const MAX_PERCENT: u16 = 1_000;

/// How a buffer is sized from the chain it protects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BufferMethod {
    /// Half the chain's safety.
    #[default]
    CutAndPaste,
    /// The square root of the sum of each task's safety squared.
    RootSquareError,
    /// A percentage ([`CcpmSettings::percent`]) of the chain's focused length.
    Percent,
}

impl BufferMethod {
    /// Its name as people read it.
    pub fn label(self) -> &'static str {
        match self {
            BufferMethod::CutAndPaste => "cut and paste (half the safety)",
            BufferMethod::RootSquareError => "root square error",
            BufferMethod::Percent => "percentage of the chain",
        }
    }
}

/// How Critical Chain mode schedules a plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CcpmSettings {
    pub method: BufferMethod,
    /// For [`BufferMethod::Percent`]: the share of the chain's focused length, in percent.
    pub percent: u16,
    /// The smallest buffer, in working minutes (a buffer for a chain with no safety is left out).
    pub min_buffer: Minutes,
    /// Buffers are rounded up to whole working days.
    pub whole_days: bool,
    /// A buffer before each milestone on the critical chain (protecting it as a commitment).
    pub milestone_buffers: bool,
    /// Resources are leveled on the focused durations before the chain is found.
    pub level: bool,
}

impl Default for CcpmSettings {
    fn default() -> Self {
        CcpmSettings {
            method: BufferMethod::CutAndPaste,
            percent: 50,
            min_buffer: 0,
            whole_days: true,
            milestone_buffers: false,
            level: true,
        }
    }
}

impl CcpmSettings {
    /// Within bounds (from a file, or an agent). Returns whether anything changed.
    pub fn sanitize(&mut self) -> bool {
        let before = self.clone();
        self.percent = self.percent.min(MAX_PERCENT);
        self.min_buffer = self.min_buffer.clamp(0, crate::limits::MAX_MINUTES);
        before != *self
    }
}

/// What kind of buffer a buffer row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BufferKind {
    /// After the critical chain, before the plan's finish.
    Project,
    /// Where a feeding chain joins the critical chain.
    Feeding,
    /// Before a milestone on the critical chain.
    Milestone,
    /// After a chain that ends before a task held by a date (a phase starting on a Start No
    /// Earlier Than or Must Start On date of its own, or its summary's Start No Earlier Than
    /// date), and linked to nothing after it.
    Phase,
}

impl BufferKind {
    pub const ALL: [BufferKind; 4] = [BufferKind::Project, BufferKind::Feeding, BufferKind::Milestone, BufferKind::Phase];

    pub fn label(self) -> &'static str {
        match self {
            BufferKind::Project => "Project buffer",
            BufferKind::Feeding => "Feeding buffer",
            BufferKind::Milestone => "Milestone buffer",
            BufferKind::Phase => "Phase buffer",
        }
    }
}

/// A buffer row: what it is, how it was sized, the chain whose safety it holds and the task it
/// protects.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Buffer {
    pub kind: BufferKind,
    pub method: BufferMethod,
    /// The chain's tasks, first to last.
    #[serde(default)]
    pub chain: Vec<TaskId>,
    /// The task it comes before (none for a project buffer at the end of the plan); for a phase
    /// buffer, the task held by a date that starts after its chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protects: Option<TaskId>,
    /// How much shorter it is than its chain calls for, in working minutes: a feeding buffer
    /// gets only the room there is in front of the critical chain.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub shortened_by: Minutes,
    /// Where it was planned to start (where its chain was planned to end) and its size then:
    /// what its chain has used of it is measured from these ([`buffer_status`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_start: Option<DateTime>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub planned_size: Minutes,
}

fn is_zero(m: &Minutes) -> bool {
    *m == 0
}

/// How a buffer stands, by how much of its chain is done and how much of it the chain has used:
/// the zones of a fever chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Zone {
    /// On track.
    Green,
    /// Watch it: plan what to do if it gets worse.
    Yellow,
    /// Act now.
    Red,
}

impl Zone {
    /// The zone a buffer is in with `complete` percent of its chain done and `consumed` percent
    /// of it used. Using buffer early is worse than using it late: yellow starts at 15% used
    /// with nothing done and rises to 75% at the end; red starts at 30% and rises to 100%.
    pub fn of(complete: f64, consumed: f64) -> Zone {
        let done = if complete.is_finite() { complete.clamp(0.0, 100.0) } else { 0.0 };
        let used = if consumed.is_finite() { consumed } else { f64::MAX };
        if used >= 30.0 + 0.7 * done {
            Zone::Red
        } else if used >= 15.0 + 0.6 * done {
            Zone::Yellow
        } else {
            Zone::Green
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Zone::Green => "On track",
            Zone::Yellow => "Watch",
            Zone::Red => "Act",
        }
    }
}

/// The largest number of points [`Ccpm::history`] keeps (the oldest go first).
pub const MAX_HISTORY: usize = 10_000;

/// One buffer's status on one day, for the fever chart's trail.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BufferPoint {
    pub buffer: TaskId,
    pub date: Date,
    /// Percent of its chain done.
    pub complete: f64,
    /// Percent of the buffer used (over 100 when the chain has run past it).
    pub consumed: f64,
}

/// How one buffer stands now.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BufferStatus {
    pub id: TaskId,
    pub kind: BufferKind,
    pub protects: Option<TaskId>,
    /// Its size when it was planned, in working minutes.
    pub planned_size: Minutes,
    /// How far its chain's end has moved past where the buffer was planned to start.
    pub consumed: Minutes,
    /// `consumed` as a percentage of `planned_size`.
    pub consumed_pct: f64,
    /// How much of its chain is done, in percent (by duration).
    pub complete_pct: f64,
    pub zone: Zone,
    /// Where its chain ends now.
    pub chain_end: Option<DateTime>,
}

/// What a task was before Critical Chain mode changed it, and what the mode set (a value changed
/// since is kept when the mode is turned off).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub task: TaskId,
    pub duration: Minutes,
    pub set_duration: Minutes,
    pub constraint: Constraint,
    pub set_constraint: Constraint,
    pub leveling_delay: Minutes,
    /// Its work assignments' work and units, when its duration changed (they follow it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assignments: Vec<SavedAssignment>,
}

/// An assignment's work and units before Critical Chain mode changed its task's duration.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedAssignment {
    pub id: AssignmentId,
    pub work: Minutes,
    pub units: f64,
}

/// A plan's Critical Chain mode, while it is on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ccpm {
    pub settings: CcpmSettings,
    /// What turning the mode off puts back.
    #[serde(default)]
    pub saved: Vec<Saved>,
    /// Links it added where a chain waits for a resource (predecessor, successor).
    #[serde(default)]
    pub added_links: Vec<(TaskId, TaskId)>,
    /// The critical chain when the mode was turned on, first to last.
    #[serde(default)]
    pub critical_chain: Vec<TaskId>,
    /// Tasks ending chains that lead to neither the critical chain nor a buffer.
    #[serde(default)]
    pub dangling: Vec<TaskId>,
    /// Critical chain tasks the buffers pushed later when the mode was turned on (none: a
    /// feeding buffer only gets the room there is).
    #[serde(skip)]
    pub pushed: Vec<TaskId>,
    /// Each buffer's status on the days it was updated ([`Project::track_buffers`]), oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<BufferPoint>,
}

impl Ccpm {
    /// Puts the fever chart's history in order (from a file, once its dates are in range):
    /// only points of rows that are buffers, oldest first, one per buffer per day (the last
    /// one wins), at most [`MAX_HISTORY`] (the oldest go first). Returns whether it changed.
    pub fn tidy_history(&mut self, buffers: &HashSet<TaskId>) -> bool {
        let before = self.history.clone();
        self.history.retain(|h| buffers.contains(&h.buffer));
        self.history.sort_by_key(|h| h.date);
        let mut seen = HashSet::new();
        let mut kept: Vec<BufferPoint> = self.history.iter().rev().filter(|h| seen.insert((h.buffer, h.date))).copied().collect();
        kept.reverse();
        let extra = kept.len().saturating_sub(MAX_HISTORY);
        kept.drain(..extra);
        self.history = kept;
        self.history != before
    }

    /// Within bounds (from a file, or after edits): ids of tasks that no longer exist are dropped
    /// quietly (deleting a task while the mode is on is an ordinary edit). Returns whether a
    /// value was out of range.
    pub fn sanitize(&mut self, tasks: &HashSet<TaskId>) -> bool {
        let mut changed = self.settings.sanitize();
        self.saved.retain(|s| tasks.contains(&s.task));
        let before = self.saved.len();
        let mut seen = HashSet::new();
        self.saved.retain(|s| seen.insert(s.task));
        changed |= before != self.saved.len();
        self.added_links.retain(|(a, b)| tasks.contains(a) && tasks.contains(b));
        self.critical_chain.retain(|t| tasks.contains(t));
        self.dangling.retain(|t| tasks.contains(t));
        self.pushed.retain(|t| tasks.contains(t));
        self.history.retain(|h| tasks.contains(&h.buffer));
        if self.history.len() > MAX_HISTORY {
            self.history.truncate(MAX_HISTORY);
            changed = true;
        }
        for h in &mut self.history {
            let complete = if h.complete.is_finite() { h.complete.clamp(0.0, 100.0) } else { 0.0 };
            let consumed = if h.consumed.is_finite() { h.consumed.clamp(-1_000.0, 1_000.0) } else { 0.0 };
            changed |= (complete, consumed) != (h.complete, h.consumed);
            (h.complete, h.consumed) = (complete, consumed);
        }
        for s in &mut self.saved {
            let clamped = (s.duration.clamp(0, crate::limits::MAX_MINUTES), s.leveling_delay.clamp(0, crate::limits::MAX_MINUTES));
            changed |= clamped != (s.duration, s.leveling_delay);
            (s.duration, s.leveling_delay) = clamped;
            let before = s.assignments.len();
            s.assignments.truncate(crate::limits::MAX_ASSIGNMENTS);
            for a in &mut s.assignments {
                let units = if a.units.is_finite() { a.units.clamp(0.0, crate::limits::MAX_UNITS) } else { 1.0 };
                let work = a.work.clamp(0, crate::limits::MAX_MINUTES);
                changed |= (work, units) != (a.work, a.units);
                (a.work, a.units) = (work, units);
            }
            changed |= before != s.assignments.len();
        }
        changed
    }
}

/// One buffer as [`report`] gives it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BufferInfo {
    pub id: TaskId,
    pub kind: BufferKind,
    pub method: BufferMethod,
    pub size: Minutes,
    pub chain: Vec<TaskId>,
    pub protects: Option<TaskId>,
    pub shortened_by: Minutes,
}

/// Where a plan in Critical Chain mode stands.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CcpmReport {
    pub critical_chain: Vec<TaskId>,
    pub buffers: Vec<BufferInfo>,
    pub dangling: Vec<TaskId>,
    /// See [`Ccpm::pushed`].
    pub pushed: Vec<TaskId>,
    /// The end of the critical chain: the aggressive date.
    pub focused_finish: Option<DateTime>,
    /// The end of the project buffer: the date to commit to.
    pub committed_finish: Option<DateTime>,
    /// Phase buffers running past the start of the task they protect: that task is held by its
    /// date and does not move, so the phase (with its buffer) runs into it.
    pub overlaps: Vec<TaskId>,
}

/// A buffer's size, in working minutes, for a chain of tasks with these focused durations and
/// safeties (rounded and bounded as `settings` say).
pub fn buffer_size(focused: &[Minutes], safety: &[Minutes], settings: &CcpmSettings, minutes_per_day: Minutes) -> Minutes {
    let raw: f64 = match settings.method {
        BufferMethod::CutAndPaste => safety.iter().map(|s| *s as f64).sum::<f64>() / 2.0,
        BufferMethod::RootSquareError => safety.iter().map(|s| (*s as f64).powi(2)).sum::<f64>().sqrt(),
        BufferMethod::Percent => focused.iter().map(|f| *f as f64).sum::<f64>() * f64::from(settings.percent.min(MAX_PERCENT)) / 100.0,
    };
    let raw = if raw.is_finite() { raw.clamp(0.0, crate::limits::MAX_MINUTES as f64) } else { 0.0 };
    let mut size = raw.ceil() as Minutes;
    let day = minutes_per_day.max(1);
    if settings.whole_days && size % day != 0 {
        size = (size / day).saturating_add(1).saturating_mul(day);
    }
    if size > 0 {
        size = size.max(settings.min_buffer);
    }
    size.clamp(0, crate::limits::MAX_MINUTES)
}

/// The tasks a schedule's chains are made of: active leaves that are not buffers.
fn in_chains(t: &Task) -> bool {
    t.active && !t.sched.is_summary && t.buffer.is_none() && t.sched.start.is_some() && t.sched.finish.is_some()
}

/// Whether Critical Chain mode puts a task on its focused estimate: an automatically scheduled,
/// unstarted leaf with a duration of working time. Others keep their duration (and add no safety).
fn takes_focus(t: &Task) -> bool {
    !t.sched.is_summary
        && !t.is_milestone()
        && t.kind == TaskKind::Task
        && t.mode == ScheduleMode::Auto
        && !t.elapsed
        && t.actual_start.is_none()
        && t.actual_finish.is_none()
        && t.percent_complete == 0
        && t.buffer.is_none()
}

/// Whether a task can take Critical Chain estimates that the mode uses: an automatically
/// scheduled, unstarted leaf with a duration of working time (not a buffer). Others keep their
/// duration when the mode is on.
pub fn takes_estimate(t: &Task) -> bool {
    takes_focus(t) && t.duration > 0
}

/// The earliest start or latest finish among a row's leaves, with the leaf's row.
type Extreme = Option<(DateTime, usize)>;

/// The tasks held by a date, and where they are in the outline ([`Graph::held`]).
struct Held {
    /// The rows of the tasks held by a date, in outline order.
    rows: Vec<usize>,
    /// Per row: of the tasks held by a date in it (or it itself), the one starting first.
    first: Vec<Option<usize>>,
    /// Per row: the next row after it under the same summary with a task held by a date in it.
    next: Vec<Option<usize>>,
    /// Per such row: the next one after it whose first task held by a date starts later than
    /// its own (the rows in between start no later: a chain they all start before skips them).
    later: Vec<Option<usize>>,
}

/// A plan's tasks as a graph: rows, parents, the leaves summaries stand for, and who shares
/// which work resource.
struct Graph<'a> {
    p: &'a Project,
    index: HashMap<TaskId, usize>,
    parent: Vec<Option<usize>>,
    /// Per row: its leaf that starts first, and the one that finishes last.
    first_leaf: Vec<Extreme>,
    last_leaf: Vec<Extreme>,
    resources: HashMap<TaskId, Vec<ResourceId>>,
    /// Per work resource: (finish, task) of the tasks using it, in order.
    by_finish: HashMap<ResourceId, Vec<(DateTime, TaskId)>>,
    /// Per work resource: (start, row) of the tasks using it, in order.
    by_start: HashMap<ResourceId, Vec<(DateTime, usize)>>,
    /// Per row: the rows whose links or memberships name it.
    successors: Vec<Vec<usize>>,
    /// The project calendar (built once: it caches working time per month and year).
    cal: WorkCal<'a>,
}

/// The ends of the chains that may come before a task held by a date (rows `held`): those
/// linked into one, then those leading nowhere (not to `end`, the critical chain's last task).
fn phase_ends(g: &Graph, held: &[usize], end: TaskId) -> Vec<TaskId> {
    let linked = held.iter().flat_map(|si| {
        g.links_into(*si)
            .into_iter()
            .filter_map(|d| d.predecessor.local())
            .filter_map(|pid| g.leaf(pid, false))
            .filter(|e| in_chains(e))
            .map(|e| e.id)
            .collect::<Vec<_>>()
    });
    linked.chain(g.dangling(end)).collect()
}

impl<'a> Graph<'a> {
    fn new(p: &'a Project) -> Self {
        let n = p.tasks.len();
        let index: HashMap<TaskId, usize> = p.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        let mut parent = vec![None; n];
        let mut stack: Vec<usize> = Vec::new();
        for (i, t) in p.tasks.iter().enumerate() {
            while stack.last().is_some_and(|&top| p.tasks.get(top).is_some_and(|s| s.outline_level >= t.outline_level)) {
                stack.pop();
            }
            if let Some(slot) = parent.get_mut(i) {
                *slot = stack.last().copied();
            }
            stack.push(i);
        }
        // Children come after their parent: one pass from the end carries each leaf up.
        let mut first_leaf: Vec<Extreme> = vec![None; n];
        let mut last_leaf: Vec<Extreme> = vec![None; n];
        for i in (0..n).rev() {
            if let Some(t) = p.tasks.get(i).filter(|t| in_chains(t))
                && let (Some(s), Some(f)) = (t.sched.start, t.sched.finish)
            {
                if let Some(slot) = first_leaf.get_mut(i) {
                    *slot = Some((s, i));
                }
                if let Some(slot) = last_leaf.get_mut(i) {
                    *slot = Some((f, i));
                }
            }
            let Some(up) = parent.get(i).copied().flatten() else { continue };
            let (first, last) = (first_leaf.get(i).copied().flatten(), last_leaf.get(i).copied().flatten());
            if let (Some(c), Some(slot)) = (first, first_leaf.get_mut(up))
                && slot.is_none_or(|x| c < x)
            {
                *slot = Some(c);
            }
            if let (Some(c), Some(slot)) = (last, last_leaf.get_mut(up))
                && slot.is_none_or(|x| c.0 > x.0)
            {
                *slot = Some(c);
            }
        }
        let work: HashSet<ResourceId> = p.resources.iter().filter(|r| r.kind == ResourceType::Work).map(|r| r.id).collect();
        let mut resources: HashMap<TaskId, Vec<ResourceId>> = HashMap::new();
        let mut by_finish: HashMap<ResourceId, Vec<(DateTime, TaskId)>> = HashMap::new();
        let mut by_start: HashMap<ResourceId, Vec<(DateTime, usize)>> = HashMap::new();
        for a in p.assignments.iter().filter(|a| a.units > 0.0 && work.contains(&a.resource)) {
            let Some(&i) = index.get(&a.task) else { continue };
            let Some(t) = p.tasks.get(i).filter(|t| in_chains(t)) else { continue };
            let (Some(s), Some(f)) = (t.sched.start, t.sched.finish) else { continue };
            resources.entry(a.task).or_default().push(a.resource);
            by_finish.entry(a.resource).or_default().push((f, t.id));
            by_start.entry(a.resource).or_default().push((s, i));
        }
        for v in by_finish.values_mut() {
            v.sort_unstable();
            v.dedup();
        }
        for v in by_start.values_mut() {
            v.sort_unstable();
            v.dedup();
        }
        let mut successors: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (si, t) in p.tasks.iter().enumerate() {
            for pid in t.predecessors.iter().map(|d| d.predecessor).chain(t.members.iter().copied()).filter_map(|r| r.local()) {
                if let Some(list) = index.get(&pid).and_then(|pi| successors.get_mut(*pi)) {
                    list.push(si);
                }
            }
        }
        Graph { p, index, parent, first_leaf, last_leaf, resources, by_finish, by_start, successors, cal: project_calendar(p) }
    }

    fn task(&self, id: TaskId) -> Option<&'a Task> {
        self.index.get(&id).and_then(|i| self.p.tasks.get(*i))
    }

    /// The rows above row `i` in the outline, nearest first.
    fn ancestors(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.parent.get(i).copied().flatten(), |a| self.parent.get(*a).copied().flatten())
    }

    /// The leaf a link from `id` stands for: the task itself, or, for a summary, its subtask
    /// that starts first (for a link from its start) or finishes last.
    fn leaf(&self, id: TaskId, from_start: bool) -> Option<&'a Task> {
        let i = *self.index.get(&id)?;
        let t = self.p.tasks.get(i)?;
        if !t.sched.is_summary {
            return Some(t);
        }
        let pick = if from_start { self.first_leaf.get(i) } else { self.last_leaf.get(i) };
        pick.copied().flatten().and_then(|(_, row)| self.p.tasks.get(row))
    }

    /// The links into row `i`: its own, the summaries' above it, and milestone memberships.
    fn links_into(&self, i: usize) -> Vec<Dependency> {
        let Some(t) = self.p.tasks.get(i) else { return Vec::new() };
        let above = self.ancestors(i).filter_map(|a| self.p.tasks.get(a)).flat_map(|a| a.predecessors.iter().copied());
        let members = t.members.iter().map(|m| Dependency { predecessor: *m, kind: LinkType::FS, lag: Lag::None });
        t.predecessors.iter().copied().chain(above).chain(members).collect()
    }

    /// What drives `t`: of its link predecessors and the tasks sharing a work resource that
    /// finish before it starts, the one leaving the smallest gap, within a working day (leveling
    /// moves tasks by whole days). Links win ties, then the later one. The flag says it is a
    /// resource it waits for.
    fn driver(&self, t: &Task) -> Option<(TaskId, bool)> {
        let cal = project_calendar(self.p);
        let tolerance = self.p.settings.time.minutes_per_day.max(1);
        let (start, finish) = (t.sched.start?, t.sched.finish?);
        let row = *self.index.get(&t.id)?;
        // (gap, resource rather than link, earlier rather than later, id): the smallest wins.
        let mut best: Option<(Minutes, bool, std::cmp::Reverse<DateTime>, TaskId)> = None;
        let mut offer = |c: (Minutes, bool, std::cmp::Reverse<DateTime>, TaskId)| {
            if (0..=tolerance).contains(&c.0) && best.is_none_or(|b| (c.0, c.1, c.2) < (b.0, b.1, b.2)) {
                best = Some(c);
            }
        };
        for d in self.links_into(row) {
            let TaskRef::Local(pid) = d.predecessor else { continue };
            let from_start = matches!(d.kind, LinkType::SS | LinkType::SF);
            let Some(pred) = self.leaf(pid, from_start).filter(|p| in_chains(p) && p.id != t.id) else { continue };
            let (Some(ps), Some(pf)) = (pred.sched.start, pred.sched.finish) else { continue };
            let (from, to) = match d.kind {
                LinkType::FS => (pf, start),
                LinkType::SS => (ps, start),
                LinkType::FF => (pf, finish),
                LinkType::SF => (ps, finish),
            };
            let gap = match d.lag {
                Lag::None => cal.between(from, to),
                Lag::Working(m) => cal.between(from, to).saturating_sub(m),
                Lag::Percent(pc) => cal.between(from, to).saturating_sub(pred.duration.saturating_mul(i64::from(pc)) / 100),
                Lag::Elapsed(m) => cal.between(add_minutes(from, m), to),
            };
            // A negative gap is a link the task does not follow (manual, or started early).
            offer((gap, false, std::cmp::Reverse(from), pred.id));
        }
        for r in self.resources.get(&t.id).into_iter().flatten() {
            let Some(list) = self.by_finish.get(r) else { continue };
            // The latest finish at or before its start (the smallest id among equals).
            let mut j = list.partition_point(|(f, _)| *f <= start);
            let mut found: Option<(DateTime, TaskId)> = None;
            while let Some(k) = j.checked_sub(1) {
                j = k;
                let Some(&(f, id)) = list.get(k) else { break };
                if id == t.id {
                    continue;
                }
                match found {
                    Some((ff, _)) if ff != f => break,
                    _ => found = Some((f, id)),
                }
            }
            if let Some((of, id)) = found {
                offer((cal.between(of, start), true, std::cmp::Reverse(of), id));
            }
        }
        best.map(|b| (b.3, b.1))
    }

    /// The chain ending at `end`, first to last, back through what drives each task, stopping
    /// at a task nothing drives or before one `stop` says to; with the steps where a task waits
    /// for a resource (predecessor, successor).
    fn chain_to(&self, end: TaskId, stop: &dyn Fn(TaskId) -> bool) -> (Vec<TaskId>, Vec<(TaskId, TaskId)>) {
        let mut chain = vec![end];
        let mut waits = Vec::new();
        let mut seen: HashSet<TaskId> = HashSet::from([end]);
        let mut at = end;
        while let Some(t) = self.task(at) {
            let Some((d, resource)) = self.driver(t) else { break };
            if stop(d) || !seen.insert(d) {
                break;
            }
            if resource {
                waits.push((d, at));
            }
            chain.push(d);
            at = d;
        }
        chain.reverse();
        (chain, waits)
    }

    /// Rows that lead to `target` through links and milestone members (a summary's links
    /// count for each of its subtasks).
    fn leading_to(&self, target: TaskId) -> HashSet<usize> {
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack: Vec<usize> = self.index.get(&target).copied().into_iter().collect();
        while let Some(i) = stack.pop() {
            if !seen.insert(i) {
                continue;
            }
            stack.extend(self.p.descendants_range(i));
            let rows = std::iter::once(i).chain(self.ancestors(i));
            for t in rows.filter_map(|r| self.p.tasks.get(r)) {
                let preds = t.predecessors.iter().map(|d| d.predecessor).chain(t.members.iter().copied());
                stack.extend(preds.filter_map(|r| r.local()).filter_map(|id| self.index.get(&id).copied()).filter(|j| !seen.contains(j)));
            }
        }
        seen
    }

    /// Whether row `i` (or a summary above it) has a successor.
    fn has_successor(&self, i: usize) -> bool {
        std::iter::once(i).chain(self.ancestors(i)).any(|r| self.successors.get(r).is_some_and(|s| !s.is_empty()))
    }

    /// Whether row `i` (or a summary above it) has a successor other than `allowed`: a summary
    /// successor counts unless all it holds is allowed.
    fn has_successor_besides(&self, i: usize, allowed: &[TaskId]) -> bool {
        std::iter::once(i).chain(self.ancestors(i)).filter_map(|r| self.successors.get(r)).flatten().any(|s| {
            let range = self.p.descendants_range(*s);
            let rows = if range.is_empty() { *s..s.saturating_add(1) } else { range };
            rows.len() > allowed.len()
                || self.p.tasks.get(rows).unwrap_or_default().iter().any(|x| !x.sched.is_summary && !allowed.contains(&x.id))
        })
    }

    /// Tasks ending chains that never reach `target`: no successor of their own (or of a
    /// summary above them), and no way through links to it.
    fn dangling(&self, target: TaskId) -> Vec<TaskId> {
        let led = self.leading_to(target);
        self.p
            .tasks
            .iter()
            .enumerate()
            .filter(|(i, t)| in_chains(t) && !led.contains(i) && !self.has_successor(*i))
            .map(|(_, t)| t.id)
            .collect()
    }

    /// Whether `t` starts where a date holds it: a Start No Earlier Than or Must Start On date of
    /// its own, or a summary's Start No Earlier Than date above it, with no working time between
    /// the date and its start and nothing driving it closely (a link or a shared resource sets
    /// its start otherwise).
    fn held_by_date(&self, t: &Task) -> bool {
        let (Some(start), Some(&row)) = (t.sched.start, self.index.get(&t.id)) else { return false };
        if !in_chains(t) || t.mode != ScheduleMode::Auto {
            return false;
        }
        let own = Some(t.constraint).filter(|c| matches!(c.kind, ConstraintKind::Snet | ConstraintKind::Mso));
        let above =
            self.ancestors(row).filter_map(|a| self.p.tasks.get(a)).map(|a| a.constraint).filter(|c| c.kind == ConstraintKind::Snet);
        // No working time between the date and the start: the first working minute from the
        // date is the start (a bounded scan, however far back the date is).
        let held = own.into_iter().chain(above).filter_map(|c| c.date).any(|d| d <= start && self.cal.snap_forward(d) >= start);
        held && self.driver(t).is_none()
    }

    /// The tasks held by a date ([`Graph::held_by_date`]), and where they are in the outline.
    fn held(&self) -> Held {
        let n = self.p.tasks.len();
        let rows: Vec<usize> = self.p.tasks.iter().enumerate().filter(|(_, t)| self.held_by_date(t)).map(|(i, _)| i).collect();
        let mut first_held: Vec<Extreme> = vec![None; n];
        for r in &rows {
            if let (Some(slot), Some(s)) = (first_held.get_mut(*r), self.p.tasks.get(*r).and_then(|t| t.sched.start)) {
                *slot = Some((s, *r));
            }
        }
        // Per row: the row after its subtree. Children come after their parent: one pass from
        // the end carries both up.
        let mut after: Vec<usize> = (0..n).map(|i| i.saturating_add(1)).collect();
        for i in (0..n).rev() {
            let Some(up) = self.parent.get(i).copied().flatten() else { continue };
            let (mine, below) = (first_held.get(i).copied().flatten(), after.get(i).copied().unwrap_or(n));
            if let (Some(c), Some(slot)) = (mine, first_held.get_mut(up))
                && slot.is_none_or(|x| c < x)
            {
                *slot = Some(c);
            }
            if let Some(slot) = after.get_mut(up) {
                *slot = (*slot).max(below);
            }
        }
        let first: Vec<Option<usize>> = first_held.iter().map(|x| x.map(|(_, r)| r)).collect();
        let mut next: Vec<Option<usize>> = vec![None; n];
        for i in (0..n).rev() {
            let sibling = after.get(i).copied().filter(|s| self.parent.get(*s).is_some_and(|p| Some(p) == self.parent.get(i)));
            let found =
                sibling.and_then(|s| if first.get(s).copied().flatten().is_some() { Some(s) } else { next.get(s).copied().flatten() });
            if let Some(slot) = next.get_mut(i) {
                *slot = found;
            }
        }
        // Each row's `later` is found by following `later` from its next row (each followed
        // link passes rows for good, so this is linear overall).
        let start_of = |r: usize| first_held.get(r).copied().flatten().map(|(s, _)| s);
        let mut later: Vec<Option<usize>> = vec![None; n];
        for i in (0..n).rev() {
            let Some(mine) = start_of(i) else { continue };
            let mut at = next.get(i).copied().flatten();
            while let Some(c) = at {
                if start_of(c).is_some_and(|s| s > mine) {
                    break;
                }
                at = later.get(c).copied().flatten();
            }
            if let Some(slot) = later.get_mut(i) {
                *slot = at;
            }
        }
        Held { rows, first, next, later }
    }

    /// The task held by a date that the chain ending at `end`, and starting at `from`, comes
    /// before: of those it is linked to (or a summary above it is), the one starting first; else
    /// the first one in the next row after the chain's end at its level (then after its summary
    /// at the summary's level, and so on up) whose first task held by a date starts later than
    /// the chain does. A row whose first one starts with the chain runs alongside it (a stream
    /// of the same phase, or another project in the same file) and is passed over whole: what
    /// is inside it is not after the chain. Tasks in the next phase without a date (prep work
    /// started early, a manual task) don't matter. Never one of `exclude`.
    fn phase_target(&self, end: TaskId, from: Option<DateTime>, held: &Held, exclude: &HashSet<TaskId>) -> Option<TaskId> {
        let row = *self.index.get(&end)?;
        let is_held = |r: usize| held.rows.binary_search(&r).is_ok();
        let task_at = |r: usize| self.p.tasks.get(r).filter(|t| !exclude.contains(&t.id) && t.id != end);
        let linked = std::iter::once(row)
            .chain(self.ancestors(row))
            .filter_map(|r| self.successors.get(r))
            .flatten()
            .filter_map(|s| match self.p.tasks.get(*s) {
                Some(t) if t.sched.is_summary => self.first_leaf.get(*s).copied().flatten().map(|(_, leaf)| leaf),
                Some(_) => Some(*s),
                None => None,
            })
            .filter(|r| is_held(*r))
            .filter_map(task_at)
            .min_by_key(|t| (t.sched.start, t.id));
        if let Some(t) = linked {
            return Some(t.id);
        }
        let mut at = Some(row);
        while let Some(r) = at {
            let mut next = held.next.get(r).copied().flatten();
            while let Some(c) = next {
                let Some(h) = held.first.get(c).copied().flatten() else { break };
                if from.is_some_and(|f| self.p.tasks.get(h).and_then(|t| t.sched.start).is_none_or(|s| s <= f)) {
                    // It runs alongside the chain, and so do the rows up to its `later` one.
                    next = held.later.get(c).copied().flatten();
                    continue;
                }
                if let Some(t) = task_at(h) {
                    return Some(t.id);
                }
                next = held.next.get(c).copied().flatten();
            }
            at = self.parent.get(r).copied().flatten();
        }
        None
    }

    /// Whether the task in row `i` shares a work resource with another task (not in `moving`)
    /// starting from its start until `until`: moving it later would run into that task.
    fn would_meet(&self, i: usize, until: DateTime, moving: &HashSet<TaskId>) -> bool {
        let Some(t) = self.p.tasks.get(i) else { return false };
        let Some(start) = t.sched.start else { return false };
        self.resources.get(&t.id).into_iter().flatten().filter_map(|r| self.by_start.get(r)).any(|list| {
            let from = list.partition_point(|(s, _)| *s < start);
            list.get(from..)
                .unwrap_or_default()
                .iter()
                .take_while(|(s, _)| *s < until)
                .any(|(_, row)| *row != i && self.p.tasks.get(*row).is_some_and(|o| !moving.contains(&o.id)))
        })
    }

    /// One order of the plan's tasks along its links, a start and a finish position per task
    /// (a summary's links standing for its whole subtree, as `Project::reaches` sees them). A
    /// link from `a` to `b` closes no loop when `a`'s finish comes before `b`'s start.
    fn link_order(&self) -> HashMap<TaskId, (usize, usize)> {
        let n = self.p.tasks.len();
        let node = |i: usize, finish: bool| i.saturating_mul(2).saturating_add(usize::from(finish));
        let size = n.saturating_mul(2);
        let mut edges: Vec<Vec<usize>> = vec![Vec::new(); size];
        let mut incoming = vec![0usize; size];
        let mut add = |a: usize, b: usize| {
            if let (Some(e), Some(d)) = (edges.get_mut(a), incoming.get_mut(b)) {
                e.push(b);
                *d = d.saturating_add(1);
            }
        };
        for i in 0..n {
            if !self.p.has_children(i) {
                add(node(i, false), node(i, true));
            }
            if let Some(up) = self.parent.get(i).copied().flatten() {
                add(node(up, false), node(i, false));
                add(node(i, true), node(up, true));
            }
            for s in self.successors.get(i).into_iter().flatten() {
                add(node(i, true), node(*s, false));
            }
        }
        // Earliest dates first among what is ready: tasks one after another in time (on a shared
        // resource, say) come in that order.
        let time = |v: usize| {
            let t = self.p.tasks.get(v / 2)?;
            if v.is_multiple_of(2) { t.sched.start } else { t.sched.finish }
        };
        let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<(Option<DateTime>, usize)>> =
            (0..size).filter(|v| incoming.get(*v) == Some(&0)).map(|v| std::cmp::Reverse((time(v), v))).collect();
        let mut position = vec![usize::MAX; size];
        let mut next = 0usize;
        while let Some(std::cmp::Reverse((_, v))) = ready.pop() {
            if let Some(slot) = position.get_mut(v) {
                *slot = next;
            }
            next = next.saturating_add(1);
            for w in edges.get(v).into_iter().flatten() {
                if let Some(d) = incoming.get_mut(*w) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        ready.push(std::cmp::Reverse((time(*w), *w)));
                    }
                }
            }
        }
        self.p
            .tasks
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let (s, f) = (position.get(node(i, false)).copied()?, position.get(node(i, true)).copied()?);
                (s != usize::MAX && f != usize::MAX).then_some((t.id, (s, f)))
            })
            .collect()
    }
}

impl Graph<'_> {
    /// Whether row `from` leads to row `to` through links, milestone memberships and `extra`
    /// links (row to rows), a summary's links standing for its whole subtree.
    fn leads(&self, from: usize, to: usize, extra: &HashMap<usize, Vec<usize>>) -> bool {
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack = vec![from];
        while let Some(i) = stack.pop() {
            if i == to {
                return true;
            }
            if !seen.insert(i) {
                continue;
            }
            stack.extend(self.p.descendants_range(i).filter(|r| !seen.contains(r)));
            for r in std::iter::once(i).chain(self.ancestors(i)) {
                let next = self.successors.get(r).into_iter().flatten().chain(extra.get(&r).into_iter().flatten());
                stack.extend(next.filter(|r| !seen.contains(r)));
            }
        }
        false
    }
}

/// Whether a link from `a` to `b` keeps the links free of loops (by [`Graph::link_order`]).
fn in_order(order: &HashMap<TaskId, (usize, usize)>, a: TaskId, b: TaskId) -> bool {
    matches!((order.get(&a), order.get(&b)), (Some((_, af)), Some((bs, _))) if af < bs)
}

/// The critical chain of a plan as scheduled: back from the task that finishes last (a
/// milestone, on a tie).
fn find_critical_chain(g: &Graph) -> (Vec<TaskId>, Vec<(TaskId, TaskId)>) {
    let end =
        g.p.tasks
            .iter()
            .filter(|t| in_chains(t))
            .max_by(|a, b| a.sched.finish.cmp(&b.sched.finish).then(a.is_milestone().cmp(&b.is_milestone())));
    end.map_or_else(|| (Vec::new(), Vec::new()), |e| g.chain_to(e.id, &|_| false))
}

/// A task's focused duration and safety, from what Critical Chain mode saved and its estimates.
fn estimates(t: &Task, saved: &HashMap<TaskId, Saved>) -> (Minutes, Minutes) {
    if t.is_milestone() {
        return (0, 0);
    }
    if !takes_focus(t) {
        return (t.duration.max(0), 0);
    }
    let original = saved.get(&t.id).map_or(t.duration, |s| s.duration);
    let focused = t.focused_duration.unwrap_or(original).max(0);
    let safe = t.safe_duration.unwrap_or(focused).max(focused);
    (focused, safe.saturating_sub(focused))
}

/// A buffer about to be added.
struct Planned {
    kind: BufferKind,
    size: Minutes,
    chain: Vec<TaskId>,
    /// The chain's last task, linked in front of it.
    after: TaskId,
    /// The task it protects (named after it).
    protects: Option<TaskId>,
    /// The task it is linked in front of: `protects`, or the buffer protecting that.
    before: Option<TaskId>,
    shortened_by: Minutes,
    /// For a feeding buffer: when the task it joins starts (its deadline).
    due: Option<DateTime>,
}

impl Project {
    /// Sets a task's Critical Chain estimates (`None` clears one). Each must be longer than zero;
    /// buffers, summary tasks and milestones have none (clearing both is allowed anywhere).
    pub fn set_chain_estimates(&mut self, id: TaskId, focused: Option<Minutes>, safe: Option<Minutes>) -> PlanResult<()> {
        let bounded = |v: Option<Minutes>, what: &str| match v {
            Some(m) if m < 0 => Err(PlanError::Invalid(format!("the {what} estimate cannot be negative"))),
            Some(0) => Err(PlanError::Invalid(format!("the {what} estimate must be longer than zero"))),
            Some(m) if m > crate::limits::MAX_MINUTES => Err(PlanError::Invalid(format!("the {what} estimate is out of range"))),
            other => Ok(other),
        };
        let (focused, safe) = (bounded(focused, "focused")?, bounded(safe, "safe")?);
        if let (Some(f), Some(s)) = (focused, safe)
            && s < f
        {
            return Err(PlanError::Invalid("the safe estimate is shorter than the focused one".into()));
        }
        let idx = self.require_task(id)?;
        let summary = self.has_children(idx);
        let t = self.row_mut(idx)?;
        if focused.is_some() || safe.is_some() {
            if t.buffer.is_some() {
                return Err(PlanError::Invalid("a buffer has no estimates of its own".into()));
            }
            if summary || t.is_milestone() {
                return Err(PlanError::Invalid("summary tasks and milestones have no Critical Chain estimates".into()));
            }
        }
        t.focused_duration = focused;
        t.safe_duration = safe;
        Ok(())
    }

    /// Gives each task that would take a focused estimate (automatically scheduled, unstarted
    /// leaves) and has none `percent` of its duration as focused (at least a minute) and its
    /// duration as safe (unless it has a safe estimate). Returns how many it gave estimates.
    pub fn fill_chain_estimates(&mut self, percent: u8) -> usize {
        let percent = i64::from(percent.clamp(1, 100));
        // While the mode is on, a task's duration is its focused one: go by the one it had.
        let had: HashMap<TaskId, Minutes> =
            self.ccpm.as_ref().map(|c| c.saved.iter().map(|s| (s.task, s.duration)).collect()).unwrap_or_default();
        let mut n = 0usize;
        for t in self.tasks.iter_mut().filter(|t| takes_estimate(t) && t.focused_duration.is_none()) {
            let duration = had.get(&t.id).copied().unwrap_or(t.duration).max(1);
            let safe = t.safe_duration.unwrap_or(duration).max(1);
            let focused = (duration.saturating_mul(percent) / 100).clamp(1, safe);
            t.focused_duration = Some(focused);
            t.safe_duration = Some(safe);
            n = n.saturating_add(1);
        }
        n
    }

    /// Turns Critical Chain mode on (or works it out again, when it is on) with `settings`, and
    /// returns where the plan stands (see the module docs).
    pub fn enable_critical_chain(&mut self, settings: CcpmSettings) -> PlanResult<CcpmReport> {
        self.disable_critical_chain()?;
        let mut settings = settings;
        settings.sanitize();
        let mpd = self.settings.time.minutes_per_day;
        recalculate(self);

        // 1. Tasks on their focused estimates (what every task had is kept to put back:
        //    leveling clears all delays).
        let saved = self.focus();
        if settings.level {
            level_resources(self, &LevelingOptions::default());
        }
        recalculate(self);
        let by_task: HashMap<TaskId, Saved> = saved.iter().map(|s| (s.task, s.clone())).collect();

        // 2. The critical chain, the feeding chains joining it, and the steps where a task waits
        //    for a resource.
        let (chain, feeding, waits, mut refused) = {
            let g = Graph::new(self);
            let (chain, mut waits) = find_critical_chain(&g);
            let on_chain: HashSet<TaskId> = chain.iter().copied().collect();
            let mut feeding: Vec<(TaskId, Vec<TaskId>)> = Vec::new();
            for c in &chain {
                let Some(row) = g.index.get(c).copied() else { continue };
                // Chains linked into a task held by a date are phases before it: they get phase
                // buffers (step 6), not feeding ones.
                if g.task(*c).is_some_and(|t| g.held_by_date(t)) {
                    continue;
                }
                for d in g.links_into(row) {
                    let TaskRef::Local(pid) = d.predecessor else { continue };
                    let Some(feeder) = g.leaf(pid, false).filter(|f| in_chains(f) && !on_chain.contains(&f.id)) else { continue };
                    if feeding.iter().any(|(into, f)| into == c && f.last() == Some(&feeder.id)) {
                        continue;
                    }
                    let (fc, w) = g.chain_to(feeder.id, &|id| on_chain.contains(&id));
                    waits.extend(w);
                    feeding.push((*c, fc));
                }
            }
            // A link for a step closes no loop when the order of the links (by date) already has
            // them so, or when the successor leads nowhere back to the predecessor.
            let order = g.link_order();
            let mut trusted = true;
            let mut extra: HashMap<usize, Vec<usize>> = HashMap::new();
            let mut safe: Vec<(TaskId, TaskId)> = Vec::new();
            let mut refused: Vec<(TaskId, TaskId)> = Vec::new();
            for (a, b) in waits {
                let (Some(&ai), Some(&bi)) = (g.index.get(&a), g.index.get(&b)) else { continue };
                if safe.contains(&(a, b)) {
                    continue;
                }
                let fast = trusted && in_order(&order, a, b);
                if fast || !g.leads(bi, ai, &extra) {
                    trusted &= fast;
                    extra.entry(ai).or_default().push(bi);
                    safe.push((a, b));
                } else {
                    refused.push((a, b));
                }
            }
            (chain, feeding, safe, refused)
        };
        let Some(&end) = chain.last() else {
            return Err(PlanError::Invalid("the plan has no scheduled tasks to build a critical chain from".into()));
        };

        // 3. Links where a chain waits for a resource, so it holds together when feeding chains
        //    move (taken away again when the mode goes off).
        let mut added_links: Vec<(TaskId, TaskId)> = Vec::new();
        let mut index: HashMap<TaskId, usize> = self.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        for (a, b) in waits {
            let linked = index
                .get(&b)
                .and_then(|i| self.tasks.get(*i))
                .is_some_and(|t| t.predecessors.iter().any(|d| d.predecessor == TaskRef::Local(a)));
            if linked {
                continue;
            }
            if self.push_link(&index, a, b) {
                added_links.push((a, b));
            } else {
                refused.push((a, b));
            }
        }
        // The chain's first task, which nothing drives closely, stays where it starts while its
        // feeding chains move (they would position it otherwise).
        let first_start = chain.first().and_then(|id| index.get(id)).and_then(|i| self.tasks.get(*i)).and_then(|t| t.sched.start);
        // Held by links now, the critical chain needs no leveling delays (measured from each
        // task's earliest start, they would carry it later whenever a feeding chain moved).
        for id in &chain {
            if let Some(t) = index.get(id).and_then(|i| self.tasks.get_mut(*i)) {
                t.leveling_delay = 0;
            }
        }
        if let Some(t) = chain.first().and_then(|id| index.get(id)).and_then(|i| self.tasks.get_mut(*i))
            && t.constraint.kind == ConstraintKind::Asap
            && t.mode == ScheduleMode::Auto
            && t.actual_start.is_none()
            && !t.predecessors.is_empty()
            && let Some(start) = first_start
        {
            // Held where the schedule computed it: clamped into the storable range.
            t.constraint = Constraint { kind: ConstraintKind::Snet, date: Some(crate::limits::clamp_datetime(start)) };
        }
        recalculate(self);

        // The first leveling pass ran before these links and buffers existed, so tasks off the
        // chain keep delays worked out against a schedule that has since changed: some are stale
        // now (the chain's focused estimates freed the resources they were waiting for). Level
        // once more with the chain held where it is, so only a real contention off the chain
        // stays — measured against the plan as it now stands (issue #80).
        if settings.level {
            let opts = LevelingOptions { hold: chain.clone(), ..LevelingOptions::default() };
            let _ = level_resources(self, &opts);
        }

        // 4. Buffers on the critical chain: one before each milestone on it (when asked for),
        //    each holding the safety since the one before, and the project buffer.
        let sized = |p: &Project, index: &HashMap<TaskId, usize>, ids: &[TaskId]| {
            let (focused, safety): (Vec<Minutes>, Vec<Minutes>) =
                ids.iter().filter_map(|id| index.get(id).and_then(|i| p.tasks.get(*i))).map(|t| estimates(t, &by_task)).unzip();
            buffer_size(&focused, &safety, &settings, mpd)
        };
        let is_milestone = |p: &Project, index: &HashMap<TaskId, usize>, id: TaskId| {
            index.get(&id).and_then(|i| p.tasks.get(*i)).is_some_and(Task::is_milestone)
        };
        let mut planned: Vec<Planned> = Vec::new();
        let mut segment_start = 0usize;
        if settings.milestone_buffers {
            for (k, id) in chain.iter().enumerate() {
                if k == 0 || *id == end || !is_milestone(self, &index, *id) {
                    continue;
                }
                let segment: Vec<TaskId> = chain.get(segment_start..k).unwrap_or_default().to_vec();
                let size = sized(self, &index, &segment);
                if let (Some(last), true) = (segment.last().copied(), size > 0) {
                    planned.push(Planned {
                        kind: BufferKind::Milestone,
                        size,
                        chain: segment,
                        after: last,
                        protects: Some(*id),
                        before: Some(*id),
                        shortened_by: 0,
                        due: None,
                    });
                }
                segment_start = k.saturating_add(1);
            }
        }
        let rest: Vec<TaskId> = chain.get(segment_start..).unwrap_or_default().to_vec();
        let (protected, finish) = match rest.split_last() {
            Some((last, before)) if !before.is_empty() && is_milestone(self, &index, *last) => (before.to_vec(), Some(*last)),
            _ => (rest, None),
        };
        let size = sized(self, &index, &protected);
        if let (Some(last), true) = (protected.last().copied(), size > 0) {
            planned.push(Planned {
                kind: BufferKind::Project,
                size,
                chain: protected,
                after: last,
                protects: finish,
                before: finish,
                shortened_by: 0,
                due: None,
            });
        }
        // A buffer goes between two chain tasks; where the second waits for the first only for a
        // resource and no link could hold that, it would close a loop.
        planned.retain(|b| b.before.is_none_or(|x| !refused.contains(&(b.after, x))));
        let on_chain_buffers = self.add_buffers(planned, settings.method)?;
        recalculate(self);
        index = self.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        let settled: Vec<Option<DateTime>> =
            chain.iter().map(|id| index.get(id).and_then(|i| self.tasks.get(*i)).and_then(|t| t.sched.start)).collect();

        // 5. Feeding buffers, from the plan as it is now. Each only gets the room in front of
        //    the task (or the buffer before the milestone) its chain joins, and is due when that
        //    starts, so it never pushes the critical chain; a chain with no room is left alone.
        let mut planned: Vec<Planned> = Vec::new();
        let mut late: HashSet<TaskId> = HashSet::new();
        {
            let g = Graph::new(self);
            let cal = project_calendar(self);
            for (into, fc) in &feeding {
                let Some(last) = fc.last().copied() else { continue };
                let joins = on_chain_buffers.get(into).copied().unwrap_or(*into);
                let due = g.task(joins).and_then(|t| t.sched.start);
                let room = match (g.task(last).and_then(|t| t.sched.finish), due) {
                    (Some(f), Some(s)) => cal.between(f, s).max(0),
                    _ => 0,
                };
                let wanted = sized(self, &index, fc);
                let size = wanted.min(room);
                if size == 0 {
                    continue;
                }
                planned.push(Planned {
                    kind: BufferKind::Feeding,
                    size,
                    chain: fc.clone(),
                    after: last,
                    protects: Some(*into),
                    before: Some(joins),
                    shortened_by: wanted.saturating_sub(size),
                    due,
                });
                // The end of the chain moves as late as possible, back to a task with a
                // successor elsewhere (it would move too) or one that would run into another
                // task on a shared resource.
                let Some(until) = due else { continue };
                let mut tail: HashSet<TaskId> = HashSet::new();
                for (k, id) in fc.iter().enumerate().rev() {
                    let next = fc.get(k.saturating_add(1)).copied().unwrap_or(*into);
                    let Some(row) = g.index.get(id).copied() else { break };
                    if g.has_successor_besides(row, &[next, *into]) || g.would_meet(row, until, &tail) {
                        break;
                    }
                    tail.insert(*id);
                }
                late.extend(tail);
            }
        }
        self.add_buffers(planned, settings.method)?;
        for t in self.tasks.iter_mut().filter(|t| late.contains(&t.id)) {
            if t.constraint.kind == ConstraintKind::Asap && t.mode == ScheduleMode::Auto && t.actual_start.is_none() {
                // As late as possible already puts it past where leveling moved it; a delay on
                // top would push the critical chain.
                t.constraint = Constraint { kind: ConstraintKind::Alap, date: None };
                t.leveling_delay = 0;
            }
        }

        // A feeding buffer that still runs past its due date (it cannot start before the plan
        // does, say) gives up what it overruns, or goes.
        for _ in 0..3 {
            recalculate(self);
            let overruns: Vec<(usize, Minutes)> = {
                let cal = project_calendar(self);
                self.tasks
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.buffer.as_ref().is_some_and(|b| b.kind == BufferKind::Feeding))
                    .filter_map(|(i, t)| match (t.deadline, t.sched.finish) {
                        (Some(due), Some(finish)) if finish > due => Some((i, cal.between(due, finish).max(1))),
                        _ => None,
                    })
                    .collect()
            };
            let changed = !overruns.is_empty();
            let mut gone: HashSet<TaskId> = HashSet::new();
            for (i, over) in overruns {
                let Some(t) = self.tasks.get_mut(i) else { continue };
                if over >= t.duration {
                    gone.insert(t.id);
                } else {
                    t.duration = t.duration.saturating_sub(over);
                    if let Some(b) = t.buffer.as_mut() {
                        b.shortened_by = b.shortened_by.saturating_add(over);
                    }
                }
            }
            if !gone.is_empty() {
                self.tasks.retain(|t| !gone.contains(&t.id));
                for t in &mut self.tasks {
                    t.predecessors.retain(|d| d.predecessor.local().is_none_or(|id| !gone.contains(&id)));
                }
            }
            if !changed {
                break;
            }
        }

        // 6. Phase buffers: each chain ending before a task held by a date (linked to it, or
        //    leading nowhere above it in the outline) gets a buffer right after it, at its full
        //    size and due when that task starts. Nothing moves: a phase running into the next
        //    one's date is an overlap to see, not a date to push.
        index = self.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        let mut planned: Vec<Planned> = Vec::new();
        {
            let g = Graph::new(self);
            let held = g.held();
            // With nothing held by a date there is nothing to do (and no chains to walk).
            let ends: Vec<TaskId> = if held.rows.is_empty() { Vec::new() } else { phase_ends(&g, &held.rows, end) };
            let mut covered: HashSet<TaskId> = chain.iter().copied().collect();
            covered.extend(feeding.iter().flat_map(|(_, fc)| fc.iter().copied()));
            covered.extend(self.tasks.iter().filter_map(|t| t.buffer.as_ref()).flat_map(|b| b.chain.iter().copied()));
            let mut seen: HashSet<TaskId> = HashSet::new();
            // Tasks on chains already walked that got no buffer, with where their chain starts:
            // a later chain sharing them stops there instead of walking them again.
            let mut walked: HashMap<TaskId, Option<DateTime>> = HashMap::new();
            for e in ends {
                if covered.contains(&e) || !seen.insert(e) {
                    continue;
                }
                let (mut pc, _) = g.chain_to(e, &|id| covered.contains(&id) || walked.contains_key(&id));
                let head = pc.first().and_then(|id| g.task(*id));
                let joined = head.and_then(|t| g.driver(t)).and_then(|(d, _)| walked.get(&d).copied());
                let from = joined.unwrap_or_else(|| head.and_then(|t| t.sched.start));
                let mut own: HashSet<TaskId> = pc.iter().copied().collect();
                let mut target = g.phase_target(e, from, &held, &own);
                if target.is_some() && joined.is_some() {
                    // It shares tasks with a chain walked before: take the whole chain.
                    pc = g.chain_to(e, &|id| covered.contains(&id)).0;
                    own = pc.iter().copied().collect();
                    target = g.phase_target(e, from, &held, &own);
                }
                let size = match target {
                    Some(_) => sized(self, &index, &pc),
                    None => 0,
                };
                let Some(target) = target.filter(|_| size > 0) else {
                    walked.extend(pc.iter().map(|id| (*id, from)));
                    continue;
                };
                covered.extend(pc.iter().copied());
                planned.push(Planned {
                    kind: BufferKind::Phase,
                    size,
                    chain: pc,
                    after: e,
                    protects: Some(target),
                    before: None,
                    shortened_by: 0,
                    due: None,
                });
            }
        }
        self.add_buffers(planned, settings.method)?;
        recalculate(self);

        // 7. What turning it off puts back, and where the plan stands.
        let mut saved = saved;
        index = self.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        for s in &mut saved {
            if let Some(t) = index.get(&s.task).and_then(|i| self.tasks.get(*i)) {
                s.set_constraint = t.constraint;
            }
        }
        let dangling = Graph::new(self).dangling(end);
        self.ccpm =
            Some(Ccpm { settings, saved, added_links, critical_chain: chain.clone(), dangling, pushed: Vec::new(), history: Vec::new() });
        recalculate(self);
        let pushed: Vec<TaskId> = chain
            .iter()
            .zip(&settled)
            .filter(|(id, before)| {
                let now = index.get(*id).and_then(|i| self.tasks.get(*i)).and_then(|t| t.sched.start);
                matches!((now, before), (Some(now), Some(b)) if now > *b)
            })
            .map(|(id, _)| *id)
            .collect();
        if let Some(c) = self.ccpm.as_mut() {
            c.pushed = pushed;
        }
        // Where each buffer starts now is where its use is measured from. A mirror of the
        // computed schedule, clamped into the range a plan may store.
        for t in self.tasks.iter_mut() {
            let (start, size) = (t.sched.start, t.duration);
            if let Some(b) = t.buffer.as_mut() {
                b.planned_start = start.map(crate::limits::clamp_datetime);
                b.planned_size = size;
            }
        }
        report(self).ok_or_else(|| PlanError::Internal("Critical Chain mode did not turn on".into()))
    }

    /// Puts each task that takes it on its focused estimate, its work assignments following as
    /// when a duration is typed; returns what every task had.
    fn focus(&mut self) -> Vec<Saved> {
        let work: HashSet<ResourceId> = self.resources.iter().filter(|r| r.kind == ResourceType::Work).map(|r| r.id).collect();
        let mut by_task: HashMap<TaskId, Vec<usize>> = HashMap::new();
        for (k, a) in self.assignments.iter().enumerate().filter(|(_, a)| work.contains(&a.resource)) {
            by_task.entry(a.task).or_default().push(k);
        }
        let mut saved = Vec::with_capacity(self.tasks.len());
        for i in 0..self.tasks.len() {
            let Some(t) = self.tasks.get(i).filter(|t| t.buffer.is_none()) else { continue };
            let mut s = Saved {
                task: t.id,
                duration: t.duration,
                set_duration: t.duration,
                constraint: t.constraint,
                set_constraint: t.constraint,
                leveling_delay: t.leveling_delay,
                assignments: Vec::new(),
            };
            let rows = by_task.get(&t.id).map(Vec::as_slice).unwrap_or_default();
            let focused = t.focused_duration.filter(|f| takes_focus(t) && *f > 0 && *f != t.duration);
            // Fixed work spreads over the shorter time with more units, within bounds.
            let fits = |f: Minutes| {
                t.task_type != TaskType::FixedWork
                    || rows.iter().filter_map(|k| self.assignments.get(*k)).all(|a| a.work as f64 / f as f64 <= crate::limits::MAX_UNITS)
            };
            if let Some(f) = focused.filter(|f| fits(*f)) {
                let task_type = t.task_type;
                s.assignments = rows
                    .iter()
                    .filter_map(|k| self.assignments.get(*k))
                    .map(|a| SavedAssignment { id: a.id, work: a.work, units: a.units })
                    .collect();
                s.set_duration = f;
                if let Some(t) = self.tasks.get_mut(i) {
                    t.duration = f;
                }
                for k in rows {
                    if let Some(a) = self.assignments.get_mut(*k) {
                        match task_type {
                            TaskType::FixedUnits | TaskType::FixedDuration => {
                                a.work = crate::limits::clamp_minutes((f as f64 * a.units).round() as Minutes)
                            }
                            TaskType::FixedWork => a.units = a.work as f64 / f as f64,
                        }
                    }
                }
            }
            saved.push(s);
        }
        saved
    }

    /// Links `a` in front of `b`, Finish-to-Start (rows from `index`; the caller has checked it
    /// closes no loop). Returns whether a link was added (none when one exists or `b` has as many
    /// predecessors as it may).
    fn push_link(&mut self, index: &HashMap<TaskId, usize>, a: TaskId, b: TaskId) -> bool {
        let Some(t) = index.get(&b).and_then(|i| self.tasks.get_mut(*i)) else { return false };
        let from = TaskRef::Local(a);
        if a == b || t.predecessors.iter().any(|d| d.predecessor == from) || t.predecessors.len() >= crate::limits::MAX_LINKS_PER_TASK {
            return false;
        }
        t.predecessors.push(Dependency { predecessor: from, kind: LinkType::FS, lag: Lag::None });
        true
    }

    /// Adds the buffer rows and their links, and returns, per task a buffer protects, that
    /// buffer. A buffer whose links cannot be made (its successor has as many predecessors as it
    /// may) is left out.
    fn add_buffers(&mut self, planned: Vec<Planned>, method: BufferMethod) -> PlanResult<HashMap<TaskId, TaskId>> {
        let mpd = self.settings.time.minutes_per_day;
        let g = Graph::new(self);
        let linked: HashSet<usize> = (0..self.tasks.len())
            .filter(|i| {
                self.tasks.get(*i).is_some_and(|t| !t.predecessors.is_empty() || !t.members.is_empty())
                    || g.successors.get(*i).is_some_and(|s| !s.is_empty())
            })
            .collect();
        // Rows go next to their anchor when no summary above it has links (it would inherit
        // them), else after the top-level block holding it.
        let mut rows: Vec<(usize, usize, Task, Option<TaskId>)> = Vec::new();
        let mut room: HashMap<TaskId, usize> =
            self.tasks.iter().map(|t| (t.id, crate::limits::MAX_LINKS_PER_TASK.saturating_sub(t.predecessors.len()))).collect();
        for (seq, b) in planned.into_iter().enumerate() {
            if let Some(x) = b.before {
                match room.get_mut(&x) {
                    Some(r) if *r > 0 => *r = r.saturating_sub(1),
                    _ => continue,
                }
            }
            let name = match b.protects.and_then(|p| g.task(p)) {
                Some(p) if b.kind != BufferKind::Project => format!("{} ({})", b.kind.label(), p.name),
                _ => b.kind.label().to_string(),
            };
            // Project and milestone buffers go in front of what they protect; feeding and phase
            // buffers after their chain.
            let before_protected = matches!(b.kind, BufferKind::Project | BufferKind::Milestone) && b.protects.is_some();
            let anchor = if before_protected { b.protects } else { Some(b.after) };
            let (row, level) = match anchor.and_then(|a| g.index.get(&a).copied()) {
                Some(i) => {
                    let level = self.tasks.get(i).map_or(1, |t| t.outline_level);
                    match g.ancestors(i).last() {
                        Some(top) if g.ancestors(i).any(|a| linked.contains(&a)) => (self.descendants_range(top).end, 1),
                        _ if before_protected => (i, level),
                        _ => (i.saturating_add(1), level),
                    }
                }
                None => (self.tasks.len(), 1),
            };
            let mut t = Task::new(TaskId(0), name, mpd);
            t.duration = b.size;
            t.estimated = false;
            t.show_on_board = false;
            t.outline_level = level;
            t.predecessors.push(Dependency { predecessor: TaskRef::Local(b.after), kind: LinkType::FS, lag: Lag::None });
            if b.kind == BufferKind::Feeding {
                // As late as possible, but due where the task it joins starts (a deadline
                // bounds the late dates without moving anything). The due date mirrors a
                // computed schedule date, so it is clamped into the range a plan may store
                // (a schedule may compute past 2300; stored fields may not).
                t.constraint = Constraint { kind: ConstraintKind::Alap, date: None };
                t.deadline = b.due.map(crate::limits::clamp_datetime);
            }
            t.buffer = Some(Buffer {
                kind: b.kind,
                method,
                chain: b.chain,
                protects: b.protects,
                shortened_by: b.shortened_by,
                planned_start: None,
                planned_size: 0,
            });
            rows.push((row, seq, t, b.before));
        }
        drop(g);
        for (_, _, t, _) in &mut rows {
            t.id = self.ids.next_task();
        }
        // From the bottom up, so the rows still to place keep their positions. Rows going in at
        // the same place end up in reverse order: the deeper ones go in last, so they stay in
        // the block ending there instead of falling under a shallower buffer as its subtasks
        // (after a phase's last task: its own buffer, then one placed after its whole phase).
        rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.outline_level.cmp(&b.2.outline_level)).then(b.1.cmp(&a.1)));
        let mut links: Vec<(TaskId, TaskId)> = Vec::new();
        let mut protecting: HashMap<TaskId, TaskId> = HashMap::new();
        for (row, _, t, before) in rows {
            let id = t.id;
            if let Some(b) = t.buffer.as_ref().filter(|b| matches!(b.kind, BufferKind::Project | BufferKind::Milestone))
                && let Some(p) = b.protects
            {
                protecting.insert(p, id);
            }
            if let Some(x) = before {
                links.push((id, x));
            }
            self.insert_task(row, t);
        }
        let index: HashMap<TaskId, usize> = self.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        for t in self.tasks.iter_mut().filter(|t| t.buffer.is_some()) {
            t.mode = ScheduleMode::Auto;
        }
        // Each buffer in front of the task it is due before (for a feeding buffer joining a
        // buffered milestone, that milestone's buffer).
        for (id, before) in links {
            self.push_link(&index, id, before);
        }
        Ok(protecting)
    }

    /// Turns Critical Chain mode off: the buffers (rows indented under one are kept) and the
    /// links it added go, each task gets back its leveling delay, and its duration (with its
    /// work) and constraint unless they were changed since.
    pub fn disable_critical_chain(&mut self) -> PlanResult<()> {
        let Some(c) = self.ccpm.take() else { return Ok(()) };
        // Rows someone indented under a buffer move up a level first, so they stay.
        for i in (0..self.tasks.len()).rev() {
            if self.tasks.get(i).is_some_and(|t| t.buffer.is_some()) {
                for k in self.descendants_range(i) {
                    if let Some(t) = self.tasks.get_mut(k) {
                        t.outline_level = t.outline_level.saturating_sub(1).max(1);
                    }
                }
            }
        }
        let before = self.tasks.len();
        self.tasks.retain(|t| t.buffer.is_none());
        if self.tasks.len() != before {
            let left: HashSet<TaskId> = self.tasks.iter().map(|t| t.id).collect();
            for t in &mut self.tasks {
                t.predecessors.retain(|d| d.predecessor.local().is_none_or(|id| left.contains(&id)));
                t.members.retain(|m| m.local().is_none_or(|id| left.contains(&id)));
            }
            self.assignments.retain(|a| left.contains(&a.task));
            self.time_entries.retain(|e| left.contains(&e.task));
        }
        let index: HashMap<TaskId, usize> = self.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        for (a, b) in &c.added_links {
            if let Some(t) = index.get(b).and_then(|i| self.tasks.get_mut(*i)) {
                t.predecessors.retain(|d| !(d.predecessor == TaskRef::Local(*a) && d.kind == LinkType::FS && d.lag.is_zero()));
            }
        }
        let mut assignment_rows: HashMap<AssignmentId, usize> = HashMap::new();
        for (k, a) in self.assignments.iter().enumerate() {
            assignment_rows.insert(a.id, k);
        }
        for s in &c.saved {
            let Some(t) = index.get(&s.task).and_then(|i| self.tasks.get_mut(*i)) else { continue };
            if t.constraint == s.set_constraint {
                t.constraint = s.constraint;
            }
            t.leveling_delay = s.leveling_delay;
            if t.duration == s.set_duration && s.duration != s.set_duration {
                t.duration = s.duration;
                for a in &s.assignments {
                    if let Some(x) = assignment_rows.get(&a.id).and_then(|k| self.assignments.get_mut(*k)).filter(|x| x.task == s.task) {
                        (x.work, x.units) = (a.work, a.units);
                    }
                }
            }
        }
        recalculate(self);
        Ok(())
    }

    /// Turns Critical Chain mode back on for a plan read from another program's file (Project
    /// XML), where buffers are ordinary rows marked with their kind and the mode's own records
    /// are not kept. Each row in `found` that can be a buffer (a leaf of working time with no
    /// assignments; a buffer used up has no duration left) becomes one; the critical chain is
    /// `chain` (the tasks marked as on it, put in the order they run) or, when none is marked,
    /// the one the schedule shows. What each buffer protects follows its links, and the chain
    /// whose safety it holds is the stretch of critical chain in front of it (for a feeding
    /// buffer, the chain driving it, through the tasks the mode moved as late as possible).
    /// Turning the mode off later puts each task back on the duration `before` gives for it
    /// (when the file says; otherwise a task on its focused estimate goes back to its safe one),
    /// its work following, and a feeding chain's tasks as late as possible back to as soon as
    /// possible; the links and other constraints the file has stay (it does not say which the
    /// mode added). Returns how many rows became buffers.
    pub fn adopt_critical_chain(
        &mut self,
        settings: CcpmSettings,
        found: &[FoundBuffer],
        chain: &[TaskId],
        before: Option<&HashMap<TaskId, Minutes>>,
    ) -> PlanResult<usize> {
        let mut settings = settings;
        settings.sanitize();
        // Milestone buffers are made only when asked for.
        settings.milestone_buffers |= found.iter().any(|f| f.kind == BufferKind::Milestone);
        self.ccpm = None;
        for t in &mut self.tasks {
            t.buffer = None;
        }
        let assigned: HashSet<TaskId> = self.assignments.iter().map(|a| a.task).collect();
        let index: HashMap<TaskId, usize> = self.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        let mut kinds: HashMap<TaskId, &FoundBuffer> = HashMap::new();
        for f in found {
            let Some(&i) = index.get(&f.task) else { continue };
            let can_be = self
                .tasks
                .get(i)
                .is_some_and(|t| t.kind == TaskKind::Task && !t.elapsed && t.recurrence.is_none() && !assigned.contains(&t.id));
            if can_be && !self.has_children(i) {
                kinds.entry(f.task).or_insert(f);
            }
        }
        for t in &mut self.tasks {
            let Some(f) = kinds.get(&t.id) else { continue };
            let planned_start = f.planned_start.map(crate::limits::clamp_datetime);
            let planned_size = match planned_start {
                Some(_) => f.planned_size.unwrap_or(t.duration).clamp(0, crate::limits::MAX_MINUTES),
                None => 0,
            };
            t.buffer = Some(Buffer {
                kind: f.kind,
                method: settings.method,
                chain: Vec::new(),
                protects: None,
                shortened_by: 0,
                planned_start,
                planned_size,
            });
            t.focused_duration = None;
            t.safe_duration = None;
            t.mode = ScheduleMode::Auto;
            t.estimated = false;
            t.show_on_board = false;
        }
        recalculate(self);

        let (critical, dangling, mut details) = {
            let g = Graph::new(self);
            let mut marked: Vec<&Task> = Vec::new();
            let mut seen: HashSet<TaskId> = HashSet::new();
            for id in chain {
                if let Some(t) = g.task(*id).filter(|t| in_chains(t))
                    && seen.insert(t.id)
                {
                    marked.push(t);
                }
            }
            let row = |id: TaskId| g.index.get(&id).copied().unwrap_or(usize::MAX);
            marked.sort_by_key(|t| (t.sched.start, t.sched.finish, row(t.id)));
            let critical: Vec<TaskId> = if marked.is_empty() { find_critical_chain(&g).0 } else { marked.iter().map(|t| t.id).collect() };
            let position: HashMap<TaskId, usize> = critical.iter().enumerate().map(|(k, id)| (*id, k)).collect();
            let is_buffer = |id: TaskId| g.task(id).is_some_and(|t| t.buffer.is_some());
            // Per buffer: the chain task linked in front of it (the one finishing last) and the
            // row it is linked in front of (the first).
            let ends: Vec<(usize, Option<TaskId>, Option<TaskId>)> = self
                .tasks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.buffer.is_some())
                .map(|(i, t)| {
                    let after = t
                        .predecessors
                        .iter()
                        .filter_map(|d| d.predecessor.local())
                        .filter_map(|pid| g.leaf(pid, false))
                        .filter(|p| in_chains(p))
                        .max_by_key(|p| (p.sched.finish, row(p.id)))
                        .map(|p| p.id);
                    let before = g.successors.get(i).and_then(|s| s.iter().min()).and_then(|r| self.tasks.get(*r)).map(|s| s.id);
                    (i, after, before)
                })
                .collect();
            let kind_of = |i: usize| self.tasks.get(i).and_then(|t| t.buffer.as_ref()).map(|b| b.kind);
            // What the buffers on the critical chain protect, then the feeding ones (one joining
            // a buffered milestone is linked to that milestone's buffer).
            let mut protects: HashMap<TaskId, Option<TaskId>> = HashMap::new();
            for (i, _, before) in ends.iter().filter(|(i, _, _)| kind_of(*i) != Some(BufferKind::Feeding)) {
                if let Some(t) = self.tasks.get(*i) {
                    protects.insert(t.id, before.filter(|b| !is_buffer(*b)));
                }
            }
            for (i, _, before) in ends.iter().filter(|(i, _, _)| kind_of(*i) == Some(BufferKind::Feeding)) {
                let joins = match before {
                    Some(b) if is_buffer(*b) => protects.get(b).copied().flatten(),
                    other => *other,
                };
                if let Some(t) = self.tasks.get(*i) {
                    protects.insert(t.id, joins);
                }
            }
            // A stretch of critical chain starts after the milestone on it in front of it (with
            // milestone buffers, every milestone on the chain but its last task starts one, as
            // when the mode was turned on, buffered or not).
            let last = critical.len().saturating_sub(1);
            let milestones: Vec<usize> = critical
                .iter()
                .enumerate()
                .filter(|(k, id)| settings.milestone_buffers && *k > 0 && *k < last && g.task(**id).is_some_and(Task::is_milestone))
                .map(|(k, _)| k)
                .collect();
            let on_critical: HashSet<TaskId> = critical.iter().copied().collect();
            // One step back from each task (worked out once): what drives it, or, for a task the
            // mode moved as late as possible (it leaves a gap in front), the linked task in front
            // of it finishing last.
            let mut step: HashMap<TaskId, Option<TaskId>> = HashMap::new();
            let step_back = |id: TaskId, step: &mut HashMap<TaskId, Option<TaskId>>| -> Option<TaskId> {
                if let Some(s) = step.get(&id) {
                    return *s;
                }
                let found = g.task(id).and_then(|t| {
                    if t.constraint.kind == ConstraintKind::Alap {
                        let r = *g.index.get(&id)?;
                        g.links_into(r)
                            .iter()
                            .filter_map(|d| {
                                let pid = d.predecessor.local()?;
                                g.leaf(pid, matches!(d.kind, LinkType::SS | LinkType::SF)).filter(|p| in_chains(p) && p.id != id)
                            })
                            .max_by_key(|p| (p.sched.finish, row(p.id)))
                            .map(|p| p.id)
                    } else {
                        g.driver(t).map(|(d, _)| d)
                    }
                });
                step.insert(id, found);
                found
            };
            // The chains rebuilt hold at most this many tasks in all (a hostile file could have
            // thousands of buffers behind one long chain).
            let mut budget = crate::limits::MAX_TASKS.saturating_mul(4);
            let mut walk = |end: TaskId, stop: &dyn Fn(TaskId) -> bool, budget: &mut usize| -> Vec<TaskId> {
                let mut out = vec![end];
                let mut seen: HashSet<TaskId> = HashSet::from([end]);
                let mut at = end;
                while *budget > 0 {
                    let Some(d) = step_back(at, &mut step) else { break };
                    if stop(d) || !seen.insert(d) {
                        break;
                    }
                    out.push(d);
                    *budget = budget.saturating_sub(1);
                    at = d;
                }
                out.reverse();
                out
            };
            let mut details: HashMap<TaskId, (Vec<TaskId>, Option<TaskId>)> = HashMap::new();
            let mut phases: Vec<(TaskId, Option<TaskId>)> = Vec::new();
            for (i, after, _) in &ends {
                let Some(t) = self.tasks.get(*i) else { continue };
                let kind = kind_of(*i);
                if kind == Some(BufferKind::Phase) {
                    phases.push((t.id, *after));
                    continue;
                }
                let chain_ids = match (*after, kind) {
                    (None, _) => Vec::new(),
                    (Some(a), Some(BufferKind::Feeding)) if on_critical.contains(&a) => vec![a],
                    (Some(a), Some(BufferKind::Feeding)) => walk(a, &|id| on_critical.contains(&id) || is_buffer(id), &mut budget),
                    (Some(a), _) => match position.get(&a) {
                        Some(&end) => {
                            let start = milestones.iter().filter(|m| **m < end).map(|m| m.saturating_add(1)).max().unwrap_or(0);
                            let stretch = critical.get(start..=end).unwrap_or_default();
                            let take = stretch.len().min(budget);
                            budget = budget.saturating_sub(take);
                            stretch.get(stretch.len().saturating_sub(take)..).unwrap_or_default().to_vec()
                        }
                        None => walk(a, &|id| is_buffer(id), &mut budget),
                    },
                };
                details.insert(t.id, (chain_ids, protects.get(&t.id).copied().flatten()));
            }
            // Phase buffers last, as when the mode was turned on: each protects the task held by a
            // date its chain comes before, and its chain stops where another buffer's starts.
            if !phases.is_empty() {
                let held = g.held();
                let mut taken: HashSet<TaskId> = details.values().flat_map(|(c, _)| c.iter().copied()).collect();
                for (id, after) in phases {
                    let chain_ids = match after {
                        Some(a) => walk(a, &|x| on_critical.contains(&x) || is_buffer(x) || taken.contains(&x), &mut budget),
                        None => Vec::new(),
                    };
                    let from = chain_ids.first().and_then(|x| g.task(*x)).and_then(|t| t.sched.start);
                    let own: HashSet<TaskId> = chain_ids.iter().copied().collect();
                    let target = after.and_then(|a| g.phase_target(a, from, &held, &own));
                    taken.extend(chain_ids.iter().copied());
                    details.insert(id, (chain_ids, target));
                }
            }
            let dangling = critical.last().map(|end| g.dangling(*end)).unwrap_or_default();
            (critical, dangling, details)
        };

        // What turning the mode off puts back: the duration a task had (the file's, or for a
        // task on its focused estimate its safe one), its work assignments following as when a
        // duration is typed, and a feeding chain's task as late as possible goes back to as soon
        // as possible (the mode set that).
        let feeding: HashSet<TaskId> = self
            .tasks
            .iter()
            .filter(|t| t.buffer.as_ref().is_some_and(|b| b.kind == BufferKind::Feeding))
            .filter_map(|t| details.get(&t.id))
            .flat_map(|(chain_ids, _)| chain_ids.iter().copied())
            .collect();
        let work: HashSet<ResourceId> = self.resources.iter().filter(|r| r.kind == ResourceType::Work).map(|r| r.id).collect();
        let mut saved = Vec::with_capacity(self.tasks.len());
        for t in self.tasks.iter().filter(|t| t.buffer.is_none()) {
            let back = match before {
                Some(had) => had.get(&t.id).map(|m| (*m).clamp(0, crate::limits::MAX_MINUTES)).filter(|m| *m > 0 && *m != t.duration),
                None => t.focused_duration.filter(|f| takes_focus(t) && *f == t.duration).and(t.safe_duration).filter(|s| *s > t.duration),
            };
            let assignments = match back {
                Some(safe) => self
                    .assignments
                    .iter()
                    .filter(|a| a.task == t.id && work.contains(&a.resource))
                    .map(|a| match t.task_type {
                        TaskType::FixedUnits | TaskType::FixedDuration => SavedAssignment {
                            id: a.id,
                            work: crate::limits::clamp_minutes((safe as f64 * a.units).round() as Minutes),
                            units: a.units,
                        },
                        TaskType::FixedWork => {
                            let units = a.work as f64 / safe as f64;
                            SavedAssignment {
                                id: a.id,
                                work: a.work,
                                units: if units.is_finite() { units.clamp(0.0, crate::limits::MAX_UNITS) } else { a.units },
                            }
                        }
                    })
                    .collect(),
                None => Vec::new(),
            };
            let late = feeding.contains(&t.id)
                && t.constraint.kind == ConstraintKind::Alap
                && t.mode == ScheduleMode::Auto
                && t.actual_start.is_none();
            saved.push(Saved {
                task: t.id,
                duration: back.unwrap_or(t.duration),
                set_duration: t.duration,
                constraint: if late { Constraint { kind: ConstraintKind::Asap, date: None } } else { t.constraint },
                set_constraint: t.constraint,
                leveling_delay: t.leveling_delay,
                assignments,
            });
        }
        // A feeding buffer smaller than its chain calls for got only the room there was.
        let by_task: HashMap<TaskId, Saved> = saved.iter().map(|s| (s.task, s.clone())).collect();
        let mpd = self.settings.time.minutes_per_day;
        let mut shortened: HashMap<TaskId, Minutes> = HashMap::new();
        for t in &self.tasks {
            let Some(b) = t.buffer.as_ref().filter(|b| b.kind == BufferKind::Feeding) else { continue };
            let Some((chain_ids, _)) = details.get(&t.id) else { continue };
            let (focused, safety): (Vec<Minutes>, Vec<Minutes>) =
                chain_ids.iter().filter_map(|id| index.get(id).and_then(|i| self.tasks.get(*i))).map(|c| estimates(c, &by_task)).unzip();
            let size = if b.planned_start.is_some() { b.planned_size } else { t.duration };
            shortened.insert(t.id, buffer_size(&focused, &safety, &settings, mpd).saturating_sub(size).max(0));
        }
        let mut adopted = 0usize;
        for t in &mut self.tasks {
            let (Some(b), Some((chain_ids, protects))) = (t.buffer.as_mut(), details.remove(&t.id)) else { continue };
            b.chain = chain_ids;
            b.protects = protects;
            b.shortened_by = shortened.get(&t.id).copied().unwrap_or(0);
            adopted = adopted.saturating_add(1);
        }
        self.ccpm = Some(Ccpm {
            settings,
            saved,
            added_links: Vec::new(),
            critical_chain: critical,
            dangling,
            pushed: Vec::new(),
            history: Vec::new(),
        });
        recalculate(self);
        Ok(adopted)
    }
}

/// A buffer row found in another program's file (see [`Project::adopt_critical_chain`]): its
/// kind, and where its use is measured from, when the file says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FoundBuffer {
    pub task: TaskId,
    pub kind: BufferKind,
    pub planned_start: Option<DateTime>,
    pub planned_size: Option<Minutes>,
}

/// How each buffer stands now: how much of its chain is done and how much of it the chain has
/// used (in the plan's schedule, so as progress and the remaining work say). Empty when the mode
/// is off.
pub fn buffer_status(p: &Project) -> Vec<BufferStatus> {
    if p.ccpm.is_none() {
        return Vec::new();
    }
    let index: HashMap<TaskId, usize> = p.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
    let cal = project_calendar(p);
    p.tasks
        .iter()
        .filter_map(|t| {
            let b = t.buffer.as_ref()?;
            let chain: Vec<&Task> = b.chain.iter().filter_map(|id| index.get(id).and_then(|i| p.tasks.get(*i))).collect();
            let chain_end = chain.iter().filter_map(|c| c.sched.finish).max();
            let (planned_start, planned_size) = baseline(t, b);
            let consumed = match (planned_start, chain_end) {
                (Some(planned), Some(end)) => cal.between(planned, end).max(0),
                _ => 0,
            };
            let size = planned_size.max(0);
            let consumed_pct = if size > 0 {
                consumed as f64 / size as f64 * 100.0
            } else if consumed > 0 {
                100.0
            } else {
                0.0
            };
            let total: f64 = chain.iter().map(|c| c.duration.max(0) as f64).sum();
            let done: f64 = chain.iter().map(|c| c.duration.max(0) as f64 * f64::from(c.sched.percent_complete.clamp(0.0, 100.0))).sum();
            let complete_pct = if total > 0.0 {
                done / total
            } else if !chain.is_empty() && chain.iter().all(|c| c.is_complete()) {
                100.0
            } else {
                0.0
            };
            let complete_pct = if complete_pct.is_finite() { complete_pct.clamp(0.0, 100.0) } else { 0.0 };
            let consumed_pct = if consumed_pct.is_finite() { consumed_pct.clamp(0.0, 1_000.0) } else { 0.0 };
            Some(BufferStatus {
                id: t.id,
                kind: b.kind,
                protects: b.protects,
                planned_size: size,
                consumed,
                consumed_pct,
                complete_pct,
                zone: Zone::of(complete_pct, consumed_pct),
                chain_end,
            })
        })
        .collect()
}

/// Where a buffer's use is measured from: where it was planned to start and its size then, or,
/// for a buffer placed before buffers remembered these (a plan from an older PlanCraft), where it
/// starts now and its size now (tracking starts from here).
fn baseline(t: &Task, b: &Buffer) -> (Option<DateTime>, Minutes) {
    match b.planned_start {
        Some(start) => (Some(start), b.planned_size),
        None => (t.sched.start, t.duration),
    }
}

impl Project {
    /// Updates the buffers' status as of `date`: each buffer gives up what its chain has used
    /// of it (so the dates it protects hold until it runs out), and each one's status goes
    /// into the history for the fever chart (replacing one already there for that day).
    pub fn track_buffers(&mut self, date: Date) -> PlanResult<Vec<BufferStatus>> {
        if self.ccpm.is_none() {
            return Err(PlanError::Invalid("Critical Chain is off for this plan".into()));
        }
        // Measured on the schedule as the plan stands.
        recalculate(self);
        // A buffer from an older plan: what it is now becomes what its use is measured from.
        for t in self.tasks.iter_mut() {
            let (start, size) = (t.sched.start, t.duration);
            if let Some(b) = t.buffer.as_mut().filter(|b| b.planned_start.is_none()) {
                (b.planned_start, b.planned_size) = (start, size);
            }
        }
        // A slip a feeding (or milestone) buffer takes no longer reaches the buffer after it only
        // once the first one has shrunk: settle the sizes in a few rounds (buffers nest at most
        // three deep: feeding, milestone, project).
        let mut status = buffer_status(self);
        for _ in 0..8 {
            let by_id: HashMap<TaskId, Minutes> = status.iter().map(|s| (s.id, s.planned_size.saturating_sub(s.consumed).max(0))).collect();
            let mut changed = false;
            for t in self.tasks.iter_mut() {
                if let Some(size) = by_id.get(&t.id) {
                    changed |= t.duration != *size;
                    t.duration = *size;
                }
            }
            if !changed {
                break;
            }
            recalculate(self);
            status = buffer_status(self);
        }
        let by_id: HashSet<TaskId> = status.iter().map(|s| s.id).collect();
        if let Some(c) = self.ccpm.as_mut() {
            c.history.retain(|h| !(h.date == date && by_id.contains(&h.buffer)));
            c.history.extend(status.iter().map(|s| BufferPoint { buffer: s.id, date, complete: s.complete_pct, consumed: s.consumed_pct }));
            c.history.sort_by_key(|h| h.date);
            if c.history.len() > MAX_HISTORY {
                let extra = c.history.len().saturating_sub(MAX_HISTORY);
                c.history.drain(..extra);
            }
        }
        recalculate(self);
        Ok(status)
    }
}

/// Where a plan in Critical Chain mode stands (`None` when the mode is off).
pub fn report(p: &Project) -> Option<CcpmReport> {
    let c = p.ccpm.as_ref()?;
    let index: HashMap<TaskId, usize> = p.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
    let buffers: Vec<BufferInfo> = p
        .tasks
        .iter()
        .filter_map(|t| {
            let b = t.buffer.as_ref()?;
            Some(BufferInfo {
                id: t.id,
                kind: b.kind,
                method: b.method,
                size: t.duration,
                chain: b.chain.clone(),
                protects: b.protects,
                shortened_by: b.shortened_by,
            })
        })
        .collect();
    let project = p.tasks.iter().find(|t| t.buffer.as_ref().is_some_and(|b| b.kind == BufferKind::Project));
    let chain_end =
        |ids: &[TaskId]| ids.iter().filter_map(|id| index.get(id).and_then(|i| p.tasks.get(*i))).filter_map(|t| t.sched.finish).max();
    let (focused_finish, committed_finish) = match project {
        Some(b) => {
            let chain = b.buffer.as_ref().map(|x| x.chain.clone()).unwrap_or_default();
            (chain_end(&chain), b.sched.finish)
        }
        None => {
            let f = chain_end(&c.critical_chain);
            (f, f)
        }
    };
    let overlaps: Vec<TaskId> = phase_overruns(p).into_iter().map(|(b, _)| b).collect();
    Some(CcpmReport {
        critical_chain: c.critical_chain.clone(),
        buffers,
        dangling: c.dangling.clone(),
        pushed: c.pushed.clone(),
        focused_finish,
        committed_finish,
        overlaps,
    })
}

/// The warning a dangling task gets (shown with the plan's scheduling problems).
pub const DANGLING: &str = "Critical Chain: its chain joins neither the critical chain nor a buffer, so no buffer protects it. Link it to a later task (or, if it is a separate project, give it a file of its own), then work out the buffers again.";

/// The phase buffers finishing after the task held by a date they come before starts (running
/// into the next phase), with when that task starts. Worked out from the dates as they are now,
/// so moving the next phase's date or the phase shows at once. A buffer protecting something
/// other than a task of its own (a buffer or a summary, in a hand-edited file) never counts.
pub(crate) fn phase_overruns(p: &Project) -> Vec<(TaskId, DateTime)> {
    let phase = |t: &Task| t.buffer.as_ref().filter(|b| b.kind == BufferKind::Phase).and_then(|b| b.protects);
    if !p.tasks.iter().any(|t| phase(t).is_some()) {
        return Vec::new();
    }
    let starts: HashMap<TaskId, DateTime> =
        p.tasks.iter().filter(|t| t.buffer.is_none() && !t.sched.is_summary).filter_map(|t| t.sched.start.map(|s| (t.id, s))).collect();
    p.tasks
        .iter()
        .filter_map(|t| {
            let next = *starts.get(&phase(t)?)?;
            (t.sched.finish? > next).then_some((t.id, next))
        })
        .collect()
}
