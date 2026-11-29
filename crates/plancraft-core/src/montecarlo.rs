//! Monte Carlo finish dates: how likely the plan is to finish by a date, from the range each task
//! may take.
//!
//! A task's range comes from its focused and safe estimates (focused about even odds, safe about
//! nine in ten: a lognormal between them) or else from a three-point estimate (a PERT
//! distribution from optimistic to pessimistic around the most likely). Other tasks take what
//! they are planned to take. Each run draws a duration for every task with a range and works the
//! dates out again through the links, on a working-time axis built from the plan's schedule:
//!
//! - a task held later than its links say (a constraint, leveling, the status date, a feeding
//!   chain started as late as possible) still starts no earlier than planned, but a late
//!   predecessor pushes it; one its links drive starts as soon as they let it (an early finish is
//!   passed on);
//! - done tasks keep their dates, started tasks their start and the work done; only what is left
//!   varies; manually scheduled tasks keep their dates;
//! - Critical Chain buffers take no time: they are the room the runs are measured against.
//!
//! The runs are drawn from a seeded generator, so the same plan and settings give the same odds.
//! Nothing here changes the plan or goes into its file.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::calendar::shift;
use crate::prelude::*;
use crate::schedule::project_calendar;

/// Runs when none are asked for.
pub const DEFAULT_RUNS: u32 = 1_000;
/// The most runs one simulation makes.
pub const MAX_RUNS: u32 = 100_000;
/// The most task-steps (runs × (tasks + links)) one simulation takes: fewer runs for a huge plan.
const MAX_STEPS: u64 = 40_000_000;
/// The z-score of the 90th percentile of a normal distribution: safe estimates are about nine in ten.
const Z90: f64 = 1.281_551_565_545;
/// No drawn duration is more than this many times what the task is planned to take.
const MAX_FACTOR: f64 = 50.0;

/// How a simulation runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimSettings {
    /// How many runs (1 to [`MAX_RUNS`]).
    pub runs: u32,
    /// The generator's seed: the same seed gives the same runs.
    pub seed: u64,
}

impl Default for SimSettings {
    fn default() -> Self {
        SimSettings { runs: DEFAULT_RUNS, seed: 48 }
    }
}

/// Where a task's duration may land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spread {
    /// It takes what it is planned to take.
    Fixed,
    /// Lognormal: `focused` at even odds, `safe` at nine in ten (working minutes).
    Estimates { focused: f64, safe: f64 },
    /// PERT from `low` to `high` around `likely`, scaled so `expected` is what it is planned to take.
    ThreePoint { low: f64, likely: f64, high: f64, expected: f64 },
}

/// The range a task's duration may take in a simulation ([`Spread::Fixed`] for a task without
/// one, a summary, a buffer, a milestone, a manually scheduled or a finished task).
pub fn spread(t: &Task) -> Spread {
    if t.sched.is_summary || t.buffer.is_some() || t.is_milestone() || t.is_complete() || t.mode == ScheduleMode::Manual || !t.active {
        return Spread::Fixed;
    }
    if let (Some(f), Some(s)) = (t.focused_duration, t.safe_duration)
        && f > 0
        && s > f
    {
        return Spread::Estimates { focused: f as f64, safe: s as f64 };
    }
    if let Some(Estimate::ThreePoint { optimistic, most_likely, pessimistic }) = t.estimate {
        let (low, likely, high) = (optimistic.max(0) as f64, most_likely.max(0) as f64, pessimistic.max(0) as f64);
        let expected = (low + 4.0 * likely + high) / 6.0;
        if low <= likely && likely <= high && high > low && expected > 0.0 {
            return Spread::ThreePoint { low, likely, high, expected };
        }
    }
    Spread::Fixed
}

/// What a simulation found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Simulation {
    /// Runs made (fewer than asked for a very large plan).
    pub runs: u32,
    /// Tasks with a range.
    pub uncertain: usize,
    /// When the plan finishes as scheduled.
    pub planned_finish: Option<DateTime>,
    /// Each day some run finished on, with how many runs did, in order.
    pub days: Vec<(Date, u32)>,
    /// Tasks on the path that set the finish in some runs, with the share of runs (0 to 1), most
    /// often first (buffers left out).
    pub critical: Vec<(TaskId, f64)>,
}

impl Simulation {
    /// The share of runs (0 to 1) finishing on or before `day`.
    pub fn chance_by(&self, day: Date) -> f64 {
        if self.runs == 0 {
            return 0.0;
        }
        let by: u64 = self.days.iter().filter(|(d, _)| *d <= day).map(|(_, n)| u64::from(*n)).sum();
        by as f64 / f64::from(self.runs)
    }

    /// The day by which `percent` of the runs finish (the P50, P80, … date).
    pub fn percentile(&self, percent: f64) -> Option<Date> {
        let percent = if percent.is_finite() { percent.clamp(0.0, 100.0) } else { 50.0 };
        let need = ((percent / 100.0 * f64::from(self.runs)).ceil() as u64).max(1);
        let mut seen = 0u64;
        for (d, n) in &self.days {
            seen = seen.saturating_add(u64::from(*n));
            if seen >= need {
                return Some(*d);
            }
        }
        self.days.last().map(|(d, _)| *d)
    }
}

/// What a link adds after its anchor on the predecessor.
#[derive(Clone, Copy, Debug)]
enum Gap {
    Minutes(f64),
    /// Percent of the predecessor's duration in the run.
    Percent(f64),
}

#[derive(Clone, Copy, Debug)]
struct Edge {
    pred: usize,
    kind: LinkType,
    gap: Gap,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Keeps its dates (done, manual, inactive, or not scheduled).
    Fixed,
    /// Started: its start stays, and `done` minutes of it.
    Started { done: f64 },
    /// Not started: starts when its links (and hold) let it.
    Open,
    /// A Critical Chain buffer: takes no time.
    Buffer,
}

#[derive(Clone, Debug)]
struct Node {
    id: TaskId,
    kind: Kind,
    spread: Spread,
    /// What it is planned to take, in the units of its estimates (the task's duration).
    planned: f64,
    /// Planned start and length on the axis.
    start: f64,
    length: f64,
    /// It starts no earlier than this (held), else as its links say plus `adjust`.
    floor: Option<f64>,
    /// The earliest start its constraint allows (start or finish no earlier than).
    earliest: Option<f64>,
    adjust: f64,
    edges: Vec<Edge>,
}

/// Small, fast and good enough for sampling: xoshiro256** seeded by SplitMix64.
struct Rng([u64; 4]);

impl Rng {
    fn new(seed: u64) -> Self {
        let mut x = seed;
        let mut next = || {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        Rng([next(), next(), next(), next()])
    }

    fn next_u64(&mut self) -> u64 {
        let [a, b, c, d] = &mut self.0;
        let out = b.wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = *b << 17;
        *c ^= *a;
        *d ^= *b;
        *b ^= *c;
        *a ^= *d;
        *c ^= t;
        *d = d.rotate_left(45);
        out
    }

    /// In (0, 1].
    fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 1.0) / (1u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        let (u, v) = (self.unit(), self.unit());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }

    /// Gamma with shape ≥ 1 (Marsaglia and Tsang).
    fn gamma(&mut self, shape: f64) -> f64 {
        let d = shape.max(1.0) - 1.0 / 3.0;
        let c = 1.0 / (9.0 * d).sqrt();
        for _ in 0..64 {
            let x = self.normal();
            let v = (1.0 + c * x).powi(3);
            if v <= 0.0 {
                continue;
            }
            let u = self.unit();
            if u.ln() < 0.5 * x * x + d - d * v - d * v.ln() {
                return d * v;
            }
        }
        d
    }

    /// A duration drawn from `spread`, as a multiple of what the task is planned to take.
    fn factor(&mut self, spread: Spread, planned: f64) -> f64 {
        let drawn = match spread {
            Spread::Fixed => return 1.0,
            Spread::Estimates { focused, safe } => {
                let sigma = (safe / focused).ln() / Z90;
                let x = focused * (sigma * self.normal()).exp();
                if planned > 0.0 { x / planned } else { 1.0 }
            }
            Spread::ThreePoint { low, likely, high, expected } => {
                let alpha = 1.0 + 4.0 * (likely - low) / (high - low);
                let beta = 1.0 + 4.0 * (high - likely) / (high - low);
                let (a, b) = (self.gamma(alpha), self.gamma(beta));
                let x = low + (high - low) * a / (a + b);
                x / expected
            }
        };
        if drawn.is_finite() { drawn.clamp(0.0, MAX_FACTOR) } else { 1.0 }
    }
}

/// Where a link lets its successor start, given the predecessor's start and finish and the
/// successor's length.
fn driven(e: &Edge, start: f64, finish: f64, length: f64) -> f64 {
    let gap = match e.gap {
        Gap::Minutes(m) => m,
        Gap::Percent(p) => (finish - start).max(0.0) * p / 100.0,
    };
    match e.kind {
        LinkType::FS => finish + gap,
        LinkType::SS => start + gap,
        LinkType::FF => finish + gap - length,
        LinkType::SF => start + gap - length,
    }
}

/// The plan as a network of leaf tasks on a working-time axis (working minutes on the project
/// calendar from `origin`), in an order where each task comes after its predecessors.
struct Network {
    nodes: Vec<Node>,
    order: Vec<usize>,
    links: usize,
}

fn network(p: &Project, origin: DateTime) -> Network {
    let cal = project_calendar(p);
    let off = |dt: DateTime| cal.between(origin, dt) as f64;
    let index: HashMap<TaskId, usize> = p.tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
    // Each row's parent, and the leaves under each row.
    let n = p.tasks.len();
    let mut parent: Vec<Option<usize>> = vec![None; n];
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
    let leaf = |t: &Task| !t.sched.is_summary && t.sched.start.is_some() && t.sched.finish.is_some();
    let mut node_of: Vec<Option<usize>> = vec![None; n];
    let mut nodes: Vec<Node> = Vec::new();
    for (i, t) in p.tasks.iter().enumerate() {
        let (Some(s), Some(f)) = (t.sched.start, t.sched.finish) else { continue };
        if !leaf(t) {
            continue;
        }
        let (start, finish) = (off(s), off(f));
        let length = (finish - start).max(0.0);
        let must = matches!(t.constraint.kind, ConstraintKind::Mso | ConstraintKind::Mfo);
        let kind = if t.buffer.is_some() {
            Kind::Buffer
        } else if !t.active || t.is_complete() || t.mode == ScheduleMode::Manual || must {
            Kind::Fixed
        } else if t.actual_start.is_some() || t.percent_complete > 0 {
            Kind::Started { done: length * f64::from(t.percent_complete.min(100)) / 100.0 }
        } else {
            Kind::Open
        };
        if let Some(slot) = node_of.get_mut(i) {
            *slot = Some(nodes.len());
        }
        nodes.push(Node {
            id: t.id,
            kind,
            spread: spread(t),
            planned: t.duration.max(0) as f64,
            start,
            length,
            floor: None,
            earliest: match (t.constraint.kind, t.constraint.date) {
                (ConstraintKind::Snet, Some(at)) => Some(off(at)),
                (ConstraintKind::Fnet, Some(at)) => Some(off(at) - length),
                _ => None,
            },
            adjust: 0.0,
            edges: Vec::new(),
        });
    }
    // The leaves under each row (a leaf: itself).
    let mut leaves: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in (0..n).rev() {
        if let Some(Some(node)) = node_of.get(i)
            && let Some(l) = leaves.get_mut(i)
        {
            l.push(*node);
        }
        let mine = leaves.get(i).cloned().unwrap_or_default();
        if let Some(Some(up)) = parent.get(i)
            && let Some(l) = leaves.get_mut(*up)
        {
            l.extend(mine);
        }
    }
    // Links: a task's own and those of the summaries above it; a link from a summary comes from
    // every leaf under it. Milestone members count as finish-to-start links.
    let mut links = 0usize;
    for (i, t) in p.tasks.iter().enumerate() {
        let Some(Some(me)) = node_of.get(i).copied() else { continue };
        let mut deps: Vec<Dependency> = t.predecessors.clone();
        deps.extend(t.members.iter().map(|m| Dependency { predecessor: *m, kind: LinkType::FS, lag: Lag::None }));
        let mut up = parent.get(i).copied().flatten();
        while let Some(u) = up {
            if let Some(s) = p.tasks.get(u) {
                deps.extend(s.predecessors.iter().cloned());
            }
            up = parent.get(u).copied().flatten();
        }
        let mut edges = Vec::new();
        for dep in deps {
            let TaskRef::Local(pid) = dep.predecessor else { continue };
            let Some(&prow) = index.get(&pid) else { continue };
            if p.tasks.get(prow).is_some_and(|pt| !pt.active) {
                continue;
            }
            for &pred in leaves.get(prow).map(Vec::as_slice).unwrap_or_default() {
                if pred == me {
                    continue;
                }
                let gap = match dep.lag {
                    Lag::None => Gap::Minutes(0.0),
                    Lag::Working(m) => Gap::Minutes(m as f64),
                    Lag::Percent(pc) => Gap::Percent(f64::from(pc)),
                    Lag::Elapsed(m) => {
                        // As many working minutes as the elapsed lag spans in the plan.
                        let anchor = p.tasks.get(prow).and_then(|pt| match dep.kind {
                            LinkType::FS | LinkType::FF => pt.sched.finish,
                            LinkType::SS | LinkType::SF => pt.sched.start,
                        });
                        Gap::Minutes(anchor.map_or(0.0, |a| cal.between(a, shift(a, m)) as f64))
                    }
                };
                edges.push(Edge { pred, kind: dep.kind, gap });
            }
        }
        links = links.saturating_add(edges.len());
        if let Some(node) = nodes.get_mut(me) {
            node.edges = edges;
        }
    }
    // An order with predecessors first (Kahn); anything left in a loop goes last, in row order.
    let m = nodes.len();
    let mut incoming = vec![0usize; m];
    let mut successors: Vec<Vec<usize>> = vec![Vec::new(); m];
    for (i, node) in nodes.iter().enumerate() {
        for e in &node.edges {
            if let Some(c) = incoming.get_mut(i) {
                *c += 1;
            }
            if let Some(s) = successors.get_mut(e.pred) {
                s.push(i);
            }
        }
    }
    let mut order: Vec<usize> = (0..m).filter(|i| incoming.get(*i) == Some(&0)).collect();
    let mut next = 0;
    while let Some(&i) = order.get(next) {
        next += 1;
        for &s in successors.get(i).map(Vec::as_slice).unwrap_or_default() {
            if let Some(c) = incoming.get_mut(s) {
                *c = c.saturating_sub(1);
                if *c == 0 {
                    order.push(s);
                }
            }
        }
    }
    if order.len() < m {
        let placed: std::collections::HashSet<usize> = order.iter().copied().collect();
        order.extend((0..m).filter(|i| !placed.contains(i)));
    }
    // Held or driven: as scheduled, where would its links have it start?
    for &i in &order {
        let Some(node) = nodes.get(i) else { continue };
        if !matches!(node.kind, Kind::Open | Kind::Buffer) {
            continue;
        }
        let linked = node
            .edges
            .iter()
            .filter_map(|e| nodes.get(e.pred).map(|pn| driven(e, pn.start, pn.start + pn.length, node.length)))
            .fold(None, |acc: Option<f64>, v| Some(acc.map_or(v, |a| a.max(v))));
        let (floor, adjust) = match linked {
            None => (Some(node.start), 0.0),
            Some(at) if at < node.start - 0.5 => (Some(node.start), 0.0),
            // Driven by its links (where this axis puts it a little off the schedule, made good),
            // never before its constraint allows.
            Some(at) => (node.earliest.map(|e| e.min(node.start)), node.start - at),
        };
        if let Some(node) = nodes.get_mut(i) {
            (node.floor, node.adjust) = (floor, adjust);
        }
    }
    Network { nodes, order, links }
}

/// Runs the plan `settings.runs` times with durations drawn from each task's range (see the
/// module notes) and says when it finished. An error for a plan with nothing scheduled.
pub fn simulate(p: &Project, settings: &SimSettings) -> PlanResult<Simulation> {
    let origin = p.tasks.iter().filter_map(|t| t.sched.start).min().map(|s| s.min(p.start));
    let Some(origin) = origin else {
        return Err(PlanError::Invalid("the plan has no scheduled tasks to simulate".into()));
    };
    let cal = project_calendar(p);
    let origin = cal.snap_forward(origin);
    let net = network(p, origin);
    if net.nodes.is_empty() {
        return Err(PlanError::Invalid("the plan has no scheduled tasks to simulate".into()));
    }
    let size = (net.nodes.len() as u64).saturating_add(net.links as u64).max(1);
    let runs = settings.runs.clamp(1, MAX_RUNS).min(u32::try_from(MAX_STEPS / size).unwrap_or(u32::MAX).max(1));
    let planned_end = net.nodes.iter().map(|n| n.start + n.length).fold(0.0f64, f64::max);
    let mut rng = Rng::new(settings.seed);
    let m = net.nodes.len();
    let (mut start, mut finish) = (vec![0.0f64; m], vec![0.0f64; m]);
    let mut driver: Vec<Option<usize>> = vec![None; m];
    let mut on_path = vec![0u32; m];
    let mut ends: Vec<f64> = Vec::with_capacity(runs as usize);
    for _ in 0..runs {
        for &i in &net.order {
            let Some(node) = net.nodes.get(i) else { continue };
            let (s, len, from) = match node.kind {
                Kind::Fixed => (node.start, node.length, None),
                Kind::Started { done } => {
                    let left = (node.length - done).max(0.0) * rng.factor(node.spread, node.planned);
                    (node.start, done + left, None)
                }
                Kind::Open | Kind::Buffer => {
                    let len = if node.kind == Kind::Buffer { 0.0 } else { node.length * rng.factor(node.spread, node.planned) };
                    let mut best: Option<(f64, usize)> = None;
                    for e in &node.edges {
                        let (ps, pf) = (start.get(e.pred).copied().unwrap_or(0.0), finish.get(e.pred).copied().unwrap_or(0.0));
                        let at = driven(e, ps, pf, len) + node.adjust;
                        if best.is_none_or(|(b, _)| at > b) {
                            best = Some((at, e.pred));
                        }
                    }
                    match (best, node.floor) {
                        (Some((at, pred)), Some(floor)) if at > floor => (at, len, Some(pred)),
                        (_, Some(floor)) => (floor, len, None),
                        (Some((at, pred)), None) => (at, len, Some(pred)),
                        (None, None) => (node.start, len, None),
                    }
                }
            };
            if let Some(slot) = start.get_mut(i) {
                *slot = s;
            }
            if let Some(slot) = finish.get_mut(i) {
                *slot = s + len;
            }
            if let Some(slot) = driver.get_mut(i) {
                *slot = from;
            }
        }
        // The finish, and the path that set it.
        // (On a tie the lower row: the milestone after a buffer rather than the task before it.)
        let last = finish.iter().enumerate().fold(None, |acc: Option<(usize, f64)>, (i, f)| match acc {
            Some((_, b)) if b > *f => acc,
            _ => Some((i, *f)),
        });
        let Some((mut at, end)) = last else { continue };
        ends.push(if end.is_finite() { end } else { planned_end });
        for _ in 0..m {
            if let Some(c) = on_path.get_mut(at) {
                *c = c.saturating_add(1);
            }
            match driver.get(at).copied().flatten() {
                Some(prev) => at = prev,
                None => break,
            }
        }
    }
    // Finishes to days (each distinct minute once).
    ends.sort_by(f64::total_cmp);
    let mut days: Vec<(Date, u32)> = Vec::new();
    let mut last: Option<(i64, Date)> = None;
    for e in &ends {
        let minute = e.round().clamp(0.0, crate::limits::MAX_MINUTES as f64 * 4.0) as i64;
        let day = match last {
            Some((m, d)) if m == minute => d,
            _ => {
                let d = if minute > 0 { cal.add(origin, minute).date() } else { origin.date() };
                last = Some((minute, d));
                d
            }
        };
        match days.last_mut() {
            Some((d, n)) if *d == day => *n = n.saturating_add(1),
            _ => days.push((day, 1)),
        }
    }
    let planned_finish = p.tasks.iter().filter(|t| !t.sched.is_summary).filter_map(|t| t.sched.finish).max();
    let mut critical: Vec<(TaskId, f64)> = net
        .nodes
        .iter()
        .zip(&on_path)
        .filter(|(n, c)| **c > 0 && n.kind != Kind::Buffer)
        .map(|(n, c)| (n.id, f64::from(*c) / f64::from(runs)))
        .collect();
    critical.sort_by(|a, b| b.1.total_cmp(&a.1));
    Ok(Simulation {
        runs,
        uncertain: net.nodes.iter().filter(|n| n.spread != Spread::Fixed && matches!(n.kind, Kind::Open | Kind::Started { .. })).count(),
        planned_finish,
        days,
        critical,
    })
}
