//! Critical Chain scheduling (CCPM): an optional mode, off unless a plan turns it on.
//!
//! Each task may have a *focused* estimate (aggressive, about even odds) and a *safe* one (with
//! the usual safety). Turning the mode on ([`Project::enable_critical_chain`]):
//!
//! 1. schedules every task on its focused duration (a task without one keeps its duration), and
//!    levels resources on those durations;
//! 2. finds the *critical chain*: from the task that finishes last, back through what drives
//!    each task's start, a link or a resource it waits for after leveling (so where people are
//!    shared it can differ from the critical path);
//! 3. finds the *feeding chains*, the chains of other tasks linked into a critical chain task,
//!    and the *dangling* ones, tasks that lead nowhere near the critical chain (reported, as no
//!    buffer protects them);
//! 4. pools the safety taken out of each chain's tasks into a buffer: a *project buffer* after
//!    the critical chain (before its finish milestone), a *feeding buffer* where each feeding
//!    chain joins it (that chain then runs as late as possible, just in front of its buffer),
//!    and, when asked for, a *milestone buffer* before each milestone on the critical chain;
//! 5. reports the *focused finish* (the end of the critical chain) and the *committed finish*
//!    (the end of the project buffer).
//!
//! Buffers are task rows with a duration, no work and no resources ([`crate::model::Task::buffer`]).
//! Turning the mode off ([`Project::disable_critical_chain`]) takes them out and puts back each
//! task's duration, constraint and leveling delay, unless it was changed meanwhile. Both are
//! ordinary edits: undo takes them back.
//!
//! Buffer sizes ([`BufferMethod`]): *cut and paste*, half the chain's safety (the classic
//! default); *root square error*, the square root of the sum of each task's safety squared
//! (smaller for long chains, as not every task overruns at once); or a *percentage* of the
//! chain's focused length. A task's safety is its safe estimate less its focused one.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::dates::{DateTime, add_minutes};
use crate::duration::{Lag, Minutes};
use crate::ids::{AssignmentId, ResourceId, TaskId};
use crate::leveling::{LevelingOptions, level_resources};
use crate::model::{Constraint, ConstraintKind, Dependency, LinkType, Project, ResourceType, ScheduleMode, Task, TaskKind, TaskRef};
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
}

impl BufferKind {
    pub fn label(self) -> &'static str {
        match self {
            BufferKind::Project => "Project buffer",
            BufferKind::Feeding => "Feeding buffer",
            BufferKind::Milestone => "Milestone buffer",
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
    /// The task it comes before (none for a project buffer at the end of the plan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protects: Option<TaskId>,
    /// How much shorter it is than its chain calls for, in working minutes: a feeding buffer
    /// gets only the room there is in front of the critical chain.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub shortened_by: Minutes,
}

fn is_zero(m: &Minutes) -> bool {
    *m == 0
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
}

impl Ccpm {
    /// Within bounds (from a file): lists capped, ids that no longer exist dropped. Returns
    /// whether anything changed.
    pub fn sanitize(&mut self, tasks: &HashSet<TaskId>) -> bool {
        let mut changed = self.settings.sanitize();
        let before = (self.saved.len(), self.added_links.len(), self.critical_chain.len(), self.dangling.len());
        self.saved.retain(|s| tasks.contains(&s.task));
        let mut seen = HashSet::new();
        self.saved.retain(|s| seen.insert(s.task));
        self.added_links.retain(|(a, b)| tasks.contains(a) && tasks.contains(b));
        self.critical_chain.retain(|t| tasks.contains(t));
        self.dangling.retain(|t| tasks.contains(t));
        for s in &mut self.saved {
            let clamped = (s.duration.clamp(0, crate::limits::MAX_MINUTES), s.leveling_delay.clamp(0, crate::limits::MAX_MINUTES));
            changed |= clamped != (s.duration, s.leveling_delay);
            (s.duration, s.leveling_delay) = clamped;
            let before = s.assignments.len();
            s.assignments.truncate(crate::limits::MAX_LINKS_PER_TASK);
            for a in &mut s.assignments {
                let units = if a.units.is_finite() { a.units.clamp(0.0, crate::limits::MAX_UNITS) } else { 1.0 };
                let work = a.work.clamp(0, crate::limits::MAX_MINUTES);
                changed |= (work, units) != (a.work, a.units);
                (a.work, a.units) = (work, units);
            }
            changed |= before != s.assignments.len();
        }
        changed | (before != (self.saved.len(), self.added_links.len(), self.critical_chain.len(), self.dangling.len()))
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

/// A plan's tasks as a graph: rows, parents, and who shares which work resource.
struct Graph<'a> {
    p: &'a Project,
    index: HashMap<TaskId, usize>,
    parent: Vec<Option<usize>>,
    resources: HashMap<TaskId, Vec<ResourceId>>,
    by_resource: HashMap<ResourceId, Vec<usize>>,
}

impl<'a> Graph<'a> {
    fn new(p: &'a Project) -> Self {
        let index: HashMap<TaskId, usize> = p.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        let mut parent = vec![None; p.tasks.len()];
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
        let work: HashSet<ResourceId> = p.resources.iter().filter(|r| r.kind == ResourceType::Work).map(|r| r.id).collect();
        let mut resources: HashMap<TaskId, Vec<ResourceId>> = HashMap::new();
        let mut by_resource: HashMap<ResourceId, Vec<usize>> = HashMap::new();
        for a in p.assignments.iter().filter(|a| a.units > 0.0 && work.contains(&a.resource)) {
            if let Some(i) = index.get(&a.task) {
                resources.entry(a.task).or_default().push(a.resource);
                by_resource.entry(a.resource).or_default().push(*i);
            }
        }
        Graph { p, index, parent, resources, by_resource }
    }

    fn task(&self, id: TaskId) -> Option<&'a Task> {
        self.index.get(&id).and_then(|i| self.p.tasks.get(*i))
    }

    /// The rows above row `i` in the outline, nearest first.
    fn ancestors(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.parent.get(i).copied().flatten(), |a| self.parent.get(*a).copied().flatten())
    }

    /// The leaf a link from `id` stands for: the task itself, or, for a summary, its subtask
    /// that finishes last.
    fn leaf(&self, id: TaskId) -> Option<&'a Task> {
        let i = *self.index.get(&id)?;
        let t = self.p.tasks.get(i)?;
        if !t.sched.is_summary {
            return Some(t);
        }
        self.p.tasks.get(self.p.descendants_range(i))?.iter().filter(|c| in_chains(c)).max_by_key(|c| c.sched.finish)
    }

    /// The task that drives `t`'s start (or finish, for finish links): of its link
    /// predecessors (its own, a summary's above it, or a milestone member) and the tasks sharing
    /// a work resource that finish before it starts, the one leaving the smallest gap, within a
    /// working day (leveling moves tasks by whole days). Links win ties, then the later one.
    fn driver(&self, t: &Task) -> Option<TaskId> {
        let cal = project_calendar(self.p);
        let tolerance = self.p.settings.time.minutes_per_day.max(1);
        let (start, finish) = (t.sched.start?, t.sched.finish?);
        let row = self.index.get(&t.id).copied();
        let links = t.predecessors.iter().copied().chain(
            row.into_iter()
                .flat_map(|i| self.ancestors(i))
                .filter_map(|a| self.p.tasks.get(a))
                .flat_map(|a| a.predecessors.iter().copied()),
        );
        let members = t.members.iter().map(|m| Dependency { predecessor: *m, kind: LinkType::FS, lag: Lag::None });
        // (gap, resource rather than link, earlier rather than later, id): the smallest wins.
        let mut best: Option<(Minutes, bool, std::cmp::Reverse<DateTime>, TaskId)> = None;
        let mut offer = |c: (Minutes, bool, std::cmp::Reverse<DateTime>, TaskId)| {
            if c.0 <= tolerance && best.is_none_or(|b| (c.0, c.1, c.2) < (b.0, b.1, b.2)) {
                best = Some(c);
            }
        };
        for d in links.chain(members) {
            let TaskRef::Local(pid) = d.predecessor else { continue };
            let Some(pred) = self.leaf(pid).filter(|p| in_chains(p) && p.id != t.id) else { continue };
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
            offer((gap.max(0), false, std::cmp::Reverse(from), pred.id));
        }
        for r in self.resources.get(&t.id).into_iter().flatten() {
            for i in self.by_resource.get(r).into_iter().flatten() {
                let Some(other) = self.p.tasks.get(*i).filter(|o| o.id != t.id && in_chains(o)) else { continue };
                let Some(of) = other.sched.finish.filter(|f| *f <= start) else { continue };
                offer((cal.between(of, start).max(0), true, std::cmp::Reverse(of), other.id));
            }
        }
        best.map(|b| b.3)
    }

    /// The chain ending at `end`, first to last: back through what drives each task, stopping
    /// at a task nothing drives or before one `stop` says to.
    fn chain_to(&self, end: TaskId, stop: &dyn Fn(TaskId) -> bool) -> Vec<TaskId> {
        let mut chain = vec![end];
        let mut seen: HashSet<TaskId> = HashSet::from([end]);
        let mut at = end;
        while let Some(t) = self.task(at) {
            let Some(d) = self.driver(t) else { break };
            if stop(d) || !seen.insert(d) {
                break;
            }
            chain.push(d);
            at = d;
        }
        chain.reverse();
        chain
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

    /// Tasks ending chains that never reach `target`: no successor of their own (or of a
    /// summary above them), and no way through links to it.
    fn dangling(&self, target: TaskId) -> Vec<TaskId> {
        let led = self.leading_to(target);
        let has_successors: HashSet<TaskId> = self
            .p
            .tasks
            .iter()
            .flat_map(|t| t.predecessors.iter().map(|d| d.predecessor).chain(t.members.iter().copied()))
            .filter_map(|r| r.local())
            .collect();
        self.p
            .tasks
            .iter()
            .enumerate()
            .filter(|(i, t)| in_chains(t) && !led.contains(i))
            .filter(|(i, t)| {
                !has_successors.contains(&t.id)
                    && !self.ancestors(*i).filter_map(|a| self.p.tasks.get(a)).any(|a| has_successors.contains(&a.id))
            })
            .map(|(_, t)| t.id)
            .collect()
    }
}

/// The critical chain of a plan as scheduled: back from the task that finishes last (a
/// milestone, on a tie).
fn find_critical_chain(g: &Graph) -> Vec<TaskId> {
    let end =
        g.p.tasks
            .iter()
            .filter(|t| in_chains(t))
            .max_by(|a, b| a.sched.finish.cmp(&b.sched.finish).then(a.is_milestone().cmp(&b.is_milestone())));
    end.map_or_else(Vec::new, |e| g.chain_to(e.id, &|_| false))
}

/// Each task's successors: links and milestone memberships, its own and those of the summaries
/// above it (a link from a summary counts for its subtasks), to the leaves they stand for.
fn successor_map(p: &Project) -> HashMap<TaskId, Vec<TaskId>> {
    let g = Graph::new(p);
    let mut direct: HashMap<usize, Vec<usize>> = HashMap::new();
    for (si, t) in p.tasks.iter().enumerate() {
        for pid in t.predecessors.iter().map(|d| d.predecessor).chain(t.members.iter().copied()).filter_map(|r| r.local()) {
            if let Some(pi) = g.index.get(&pid) {
                direct.entry(*pi).or_default().push(si);
            }
        }
    }
    let mut out: HashMap<TaskId, Vec<TaskId>> = HashMap::new();
    for (i, t) in p.tasks.iter().enumerate().filter(|(_, t)| !t.sched.is_summary) {
        let rows = std::iter::once(i).chain(g.ancestors(i));
        let mut succ: Vec<TaskId> = Vec::new();
        for s in rows.filter_map(|r| direct.get(&r)).flatten() {
            let range = p.descendants_range(*s);
            if range.is_empty() {
                succ.extend(p.tasks.get(*s).map(|x| x.id));
            } else {
                succ.extend(p.tasks.get(range).unwrap_or_default().iter().filter(|x| !x.sched.is_summary).map(|x| x.id));
            }
        }
        out.insert(t.id, succ);
    }
    out
}

/// A task's focused duration and safety, from what Critical Chain mode saved and its estimates.
fn estimates(t: &Task, saved: &HashMap<TaskId, Saved>) -> (Minutes, Minutes) {
    if t.is_milestone() {
        return (0, 0);
    }
    let original = saved.get(&t.id).map_or(t.duration, |s| s.duration);
    let focused = t.focused_duration.unwrap_or(original).max(0);
    let safe = t.safe_duration.unwrap_or(focused).max(focused);
    (focused, safe.saturating_sub(focused))
}

impl Project {
    /// Sets a task's Critical Chain estimates (`None` clears one).
    pub fn set_chain_estimates(&mut self, id: TaskId, focused: Option<Minutes>, safe: Option<Minutes>) -> PlanResult<()> {
        let bounded = |v: Option<Minutes>, what: &str| match v {
            Some(m) if !(0..=crate::limits::MAX_MINUTES).contains(&m) => {
                Err(PlanError::Invalid(format!("the {what} duration is out of range")))
            }
            other => Ok(other),
        };
        let (focused, safe) = (bounded(focused, "focused")?, bounded(safe, "safe")?);
        if let (Some(f), Some(s)) = (focused, safe)
            && s < f
        {
            return Err(PlanError::Invalid("the safe duration is shorter than the focused one".into()));
        }
        let t = self.task_mut(id).ok_or(PlanError::TaskNotFound(id))?;
        if t.buffer.is_some() {
            return Err(PlanError::Invalid("a buffer has no estimates of its own".into()));
        }
        t.focused_duration = focused;
        t.safe_duration = safe;
        Ok(())
    }

    /// Turns Critical Chain mode on (or works it out again, when it is on) with `settings`, and
    /// returns where the plan stands (see the module docs).
    pub fn enable_critical_chain(&mut self, settings: CcpmSettings) -> PlanResult<CcpmReport> {
        self.disable_critical_chain()?;
        let mut settings = settings;
        settings.sanitize();
        let mpd = self.settings.time.minutes_per_day;
        recalculate(self);

        // 1. Every leaf on its focused duration (what every task had is kept to put back:
        //    leveling clears all delays).
        let mut saved: Vec<Saved> = Vec::new();
        let leaves: Vec<(TaskId, Option<Minutes>)> = self
            .tasks
            .iter()
            .filter(|t| t.buffer.is_none())
            .map(|t| {
                let leaf = !t.sched.is_summary && !t.is_milestone() && t.kind == TaskKind::Task;
                (t.id, t.focused_duration.filter(|f| leaf && *f > 0 && *f != t.duration))
            })
            .collect();
        for (id, focused) in leaves {
            let Some(t) = self.task(id) else { continue };
            let (duration, constraint, leveling_delay, estimated) = (t.duration, t.constraint, t.leveling_delay, t.estimated);
            let mut assignments = Vec::new();
            if let Some(f) = focused {
                assignments = self
                    .assignments
                    .iter()
                    .filter(|a| a.task == id)
                    .map(|a| SavedAssignment { id: a.id, work: a.work, units: a.units })
                    .collect();
                self.set_duration(id, f, estimated)?;
            }
            let set_duration = self.task(id).map_or(duration, |t| t.duration);
            saved.push(Saved { task: id, duration, set_duration, constraint, set_constraint: constraint, leveling_delay, assignments });
        }
        recalculate(self);
        if settings.level {
            level_resources(self, &LevelingOptions::default());
        }
        recalculate(self);
        let by_task: HashMap<TaskId, Saved> = saved.iter().map(|s| (s.task, s.clone())).collect();

        // 2. The critical chain, and the feeding chains joining it.
        let (chain, feeding) = {
            let g = Graph::new(self);
            let chain = find_critical_chain(&g);
            let on_chain: HashSet<TaskId> = chain.iter().copied().collect();
            let mut feeding: Vec<(TaskId, Vec<TaskId>)> = Vec::new();
            for c in &chain {
                let Some((ct, row)) = g.task(*c).zip(g.index.get(c).copied()) else { continue };
                let above = g.ancestors(row).filter_map(|a| g.p.tasks.get(a)).flat_map(|a| a.predecessors.iter());
                for d in ct.predecessors.iter().chain(above) {
                    let TaskRef::Local(pid) = d.predecessor else { continue };
                    let Some(feeder) = g.leaf(pid).filter(|f| in_chains(f) && !on_chain.contains(&f.id)) else { continue };
                    if feeding.iter().any(|(into, f)| into == c && f.last() == Some(&feeder.id)) {
                        continue;
                    }
                    feeding.push((*c, g.chain_to(feeder.id, &|id| on_chain.contains(&id))));
                }
            }
            (chain, feeding)
        };
        let Some(&end) = chain.last() else {
            return Err(PlanError::Invalid("the plan has no scheduled tasks to build a critical chain from".into()));
        };

        // 3. Links where a chain waits for a resource, so the chain holds together when its
        //    feeding chains move as late as possible (taken away again when the mode goes off).
        let mut added_links: Vec<(TaskId, TaskId)> = Vec::new();
        for c in std::iter::once(&chain).chain(feeding.iter().map(|(_, f)| f)) {
            for w in c.windows(2) {
                let [a, b] = w else { continue };
                if self.reaches(*a, *b) {
                    continue;
                }
                if self.link(TaskRef::Local(*a), *b, LinkType::FS, Lag::None).is_ok() {
                    added_links.push((*a, *b));
                }
            }
        }

        // Held by links now, the critical chain needs no leveling delays (measured from each
        // task's earliest start, they would carry it later whenever a feeding chain moved).
        for id in &chain {
            if let Some(t) = self.task_mut(*id) {
                t.leveling_delay = 0;
            }
        }
        recalculate(self);
        // The chain's first task, which nothing drives closely, stays where it is while its
        // feeding chains move (they position it otherwise).
        if let Some(t) = chain.first().and_then(|id| self.task_mut(*id))
            && t.constraint.kind == ConstraintKind::Asap
            && t.mode == ScheduleMode::Auto
            && t.actual_start.is_none()
            && !t.predecessors.is_empty()
            && let Some(start) = t.sched.start
        {
            t.constraint = Constraint { kind: ConstraintKind::Snet, date: Some(start) };
        }
        // 4. Buffers.
        let sized = |p: &Project, ids: &[TaskId]| {
            let (focused, safety): (Vec<Minutes>, Vec<Minutes>) =
                ids.iter().filter_map(|id| p.task(*id)).map(|t| estimates(t, &by_task)).unzip();
            buffer_size(&focused, &safety, &settings, mpd)
        };
        // Milestone buffers: before each milestone on the critical chain but its last task, each
        // sized from the chain since the milestone before.
        let mut segment_start = 0usize;
        if settings.milestone_buffers {
            for (k, id) in chain.iter().enumerate() {
                if k == 0 || *id == end || !self.task(*id).is_some_and(Task::is_milestone) {
                    continue;
                }
                let segment: Vec<TaskId> = chain.get(segment_start..k).unwrap_or_default().to_vec();
                let size = sized(self, &segment);
                if let (Some(last), true) = (segment.last().copied(), size > 0) {
                    self.insert_buffer(BufferKind::Milestone, settings.method, size, segment, last, Some(*id))?;
                }
                segment_start = k.saturating_add(1);
            }
        }
        // The project buffer: after the critical chain, before its finish milestone.
        let rest: Vec<TaskId> = chain.get(segment_start..).unwrap_or_default().to_vec();
        let (protected, finish) = match rest.split_last() {
            Some((last, before)) if !before.is_empty() && self.task(*last).is_some_and(Task::is_milestone) => {
                (before.to_vec(), Some(*last))
            }
            _ => (rest, None),
        };
        let size = sized(self, &protected);
        if let (Some(last), true) = (protected.last().copied(), size > 0) {
            self.insert_buffer(BufferKind::Project, settings.method, size, protected, last, finish)?;
        }
        // Feeding buffers, each feeding chain as late as possible just in front of its buffer
        // (from the plan as it is now, project and milestone buffers in).
        recalculate(self);
        let settled: Vec<Option<DateTime>> = chain.iter().map(|id| self.task(*id).and_then(|t| t.sched.start)).collect();
        let successors = successor_map(self);
        for (into, fc) in feeding {
            let Some(last) = fc.last().copied() else { continue };
            // A feeding buffer never pushes the critical chain: it gets the room there is between
            // the feeding chain's earliest finish and the task it joins (a chain with none is
            // left as it is).
            let wanted = sized(self, &fc);
            let joins = self.task(into).and_then(|t| t.sched.start);
            let room = match (self.task(last).and_then(|t| t.sched.finish), joins) {
                (Some(f), Some(s)) => project_calendar(self).between(f, s).max(0),
                _ => 0,
            };
            let size = wanted.min(room);
            if size == 0 {
                continue;
            }
            let b = self.insert_buffer(BufferKind::Feeding, settings.method, size, fc.clone(), last, Some(into))?;
            if let Some(t) = self.task_mut(b) {
                // As late as possible, but due where the critical chain task starts (a deadline
                // bounds the late dates without moving anything).
                t.constraint = Constraint { kind: ConstraintKind::Alap, date: None };
                t.deadline = joins;
                if let Some(x) = t.buffer.as_mut() {
                    x.shortened_by = wanted.saturating_sub(size);
                }
            }
            // Only the end of the chain after its last task with a successor elsewhere moves: that
            // successor would otherwise go later with it (and could push the critical chain).
            let mut late: Vec<TaskId> = Vec::new();
            for (k, id) in fc.iter().enumerate().rev() {
                let next = fc.get(k.saturating_add(1)).copied().unwrap_or(into);
                let elsewhere = successors.get(id).into_iter().flatten().any(|s| *s != next && *s != into);
                if elsewhere {
                    break;
                }
                late.push(*id);
            }
            for id in &late {
                if let Some(t) = self.task_mut(*id)
                    && t.constraint.kind == ConstraintKind::Asap
                    && t.mode == ScheduleMode::Auto
                    && t.actual_start.is_none()
                {
                    // As late as possible already puts it past where leveling moved it; a delay on
                    // top would push the critical chain.
                    t.constraint = Constraint { kind: ConstraintKind::Alap, date: None };
                    t.leveling_delay = 0;
                }
            }
        }
        for s in &mut saved {
            if let Some(t) = self.task(s.task) {
                s.set_constraint = t.constraint;
            }
        }
        recalculate(self);
        let dangling = Graph::new(self).dangling(end);
        let pushed: Vec<TaskId> = chain
            .iter()
            .zip(&settled)
            .filter(|(id, before)| matches!((self.task(**id).and_then(|t| t.sched.start), before), (Some(now), Some(b)) if now > *b))
            .map(|(id, _)| *id)
            .collect();
        self.ccpm = Some(Ccpm { settings, saved, added_links, critical_chain: chain, dangling, pushed });
        recalculate(self);
        report(self).ok_or_else(|| PlanError::Internal("Critical Chain mode did not turn on".into()))
    }

    /// Adds a buffer row of `kind` and `size` after `after` (the last task of `chain`), linked
    /// in front of `protects`. Its row is just before the milestone it protects on the critical
    /// chain, else just after `after`.
    fn insert_buffer(
        &mut self,
        kind: BufferKind,
        method: BufferMethod,
        size: Minutes,
        chain: Vec<TaskId>,
        after: TaskId,
        protects: Option<TaskId>,
    ) -> PlanResult<TaskId> {
        let mpd = self.settings.time.minutes_per_day;
        let name = match protects.and_then(|p| self.task(p)) {
            Some(p) if kind != BufferKind::Project => format!("{} ({})", kind.label(), p.name),
            _ => kind.label().to_string(),
        };
        let mut t = Task::new(self.ids.next_task(), name, mpd);
        t.duration = size;
        t.estimated = false;
        t.mode = ScheduleMode::Auto;
        t.buffer = Some(Buffer { kind, method, chain, protects, shortened_by: 0 });
        let before_protected = kind != BufferKind::Feeding && protects.is_some();
        let anchor = if before_protected { protects } else { Some(after) };
        let (row, level) = match anchor.and_then(|a| self.task_index(a)) {
            Some(i) if before_protected => (i, self.tasks.get(i).map_or(1, |x| x.outline_level)),
            Some(i) => (i.saturating_add(1), self.tasks.get(i).map_or(1, |x| x.outline_level)),
            None => (self.tasks.len(), 1),
        };
        t.outline_level = level;
        let id = self.insert_task(row, t);
        if let Some(t) = self.task_mut(id) {
            t.mode = ScheduleMode::Auto;
        }
        self.link(TaskRef::Local(after), id, LinkType::FS, Lag::None)?;
        if let Some(p) = protects {
            self.link(TaskRef::Local(id), p, LinkType::FS, Lag::None)?;
        }
        Ok(id)
    }

    /// Turns Critical Chain mode off: the buffers and the links it added go, and each task gets
    /// back the duration, constraint and leveling delay it had (a duration or constraint
    /// changed since is kept).
    pub fn disable_critical_chain(&mut self) -> PlanResult<()> {
        let Some(c) = self.ccpm.take() else { return Ok(()) };
        let buffers: Vec<TaskId> = self.tasks.iter().filter(|t| t.buffer.is_some()).map(|t| t.id).collect();
        if !buffers.is_empty() {
            self.delete_tasks(&buffers)?;
        }
        for (a, b) in &c.added_links {
            let plain = self.task(*b).is_some_and(|t| {
                t.predecessors.iter().any(|d| d.predecessor == TaskRef::Local(*a) && d.kind == LinkType::FS && d.lag.is_zero())
            });
            if plain {
                self.unlink(TaskRef::Local(*a), *b)?;
            }
        }
        for s in &c.saved {
            let Some(t) = self.task_mut(s.task) else { continue };
            if t.constraint == s.set_constraint {
                t.constraint = s.constraint;
            }
            t.leveling_delay = s.leveling_delay;
            if t.duration == s.set_duration && s.duration != s.set_duration {
                t.duration = s.duration;
                for a in &s.assignments {
                    if let Some(x) = self.assignments.iter_mut().find(|x| x.id == a.id && x.task == s.task) {
                        (x.work, x.units) = (a.work, a.units);
                    }
                }
            }
        }
        recalculate(self);
        Ok(())
    }
}

/// Where a plan in Critical Chain mode stands (`None` when the mode is off).
pub fn report(p: &Project) -> Option<CcpmReport> {
    let c = p.ccpm.as_ref()?;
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
    let chain_end = |ids: &[TaskId]| ids.iter().filter_map(|id| p.task(*id)).filter_map(|t| t.sched.finish).max();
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
    Some(CcpmReport {
        critical_chain: c.critical_chain.clone(),
        buffers,
        dangling: c.dangling.clone(),
        pushed: c.pushed.clone(),
        focused_finish,
        committed_finish,
    })
}

/// The warning a dangling task gets (shown with the plan's scheduling problems).
pub const DANGLING: &str = "Critical Chain: its chain joins neither the critical chain nor a buffer, so no buffer protects it. Link it to a later task, then work out the buffers again.";
