//! Critical Chain tools (*Project ▸ Critical Chain* in the app): focused and safe estimates,
//! turning the mode on (buffer sizing) and off, where it stands, buffer status for the fever
//! chart, and finish date odds (Monte Carlo).

use std::collections::BTreeMap;

use plancraft_core::ccpm::{self, BufferMethod, BufferStatus, CcpmSettings, MAX_PERCENT};
use plancraft_core::dates::prelude::*;
use plancraft_core::montecarlo::{self, MAX_RUNS, SimSettings};
use plancraft_core::prelude::*;
use serde_json::{Value, json};

use super::*;
use crate::args::*;
use crate::views::dur;

const METHODS: [&str; 3] = ["cut_and_paste", "root_square_error", "percent"];

pub fn tools() -> Vec<Tool> {
    vec![
        Tool::new(
            "set_chain_estimates",
            "Set Critical Chain estimates",
            "Set tasks' Critical Chain estimates: 'focused' (aggressive, about even odds; the mode schedules on it) and 'safe' (with the usual safety, about nine in ten; safe minus focused is the safety pooled into buffers). They change nothing until Critical Chain mode is turned on (enable_critical_chain); while it is on, run enable_critical_chain again to rework the buffers (that starts the buffer history afresh). Only automatically scheduled, unstarted tasks with a duration use them; summary tasks, milestones and buffers have none (a milestone loses its estimates). Finish date odds (simulate_finish) also draw durations from them.",
            schema(
                json!({
                    "estimates": {
                        "type": "array",
                        "description": "One entry per task: {\"task\": 12, \"focused\": \"3d\", \"safe\": \"5d\"}. An estimate left out stays as it is; null clears it. Each must be longer than zero, and safe must not be shorter than focused.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "task": { "type": ["integer", "string"], "description": "Task id (preferred), exact name, or \"#N\" (row N)." },
                                "focused": { "type": ["string", "number", "null"], "description": "Focused duration, e.g. \"3d\" or a number of days; null clears." },
                                "safe": { "type": ["string", "number", "null"], "description": "Safe duration, e.g. \"5d\" or a number of days; null clears." }
                            },
                            "required": ["task"]
                        }
                    },
                }),
                &["estimates"],
            ),
            set_chain_estimates,
        ),
        Tool::new(
            "fill_chain_estimates",
            "Fill in Critical Chain estimates",
            "Give every task that would use Critical Chain estimates (automatically scheduled, unstarted, with a duration) and has no focused estimate one: 'percent' of its duration as focused, and its duration as safe (unless it has a safe estimate). A quick start when tasks were planned with the usual safety. Returns how many tasks got estimates.",
            schema(json!({ "percent": integer("Focused share of the duration, 1-100 (default 50, the classic halving).") }), &[]),
            fill_chain_estimates,
        ),
        Tool::new(
            "enable_critical_chain",
            "Turn on Critical Chain",
            "Turn Critical Chain mode on, or work it out again when it is on (after estimates or the plan changed; the buffers' tracking history starts afresh): tasks go on their focused estimates, resources are leveled (unless level is false), the resource-aware critical chain is found, and each chain's safety is pooled into buffer rows: a project buffer before the finish, feeding buffers where other chains join the critical chain (each only as big as the room in front of it), phase buffers after chains that end before a task held by a date (a Start No Earlier Than or Must Start On date of its own, or its summary's Start No Earlier Than date) (a phase on a fixed date; the buffer moves nothing, and overlaps lists those running past that date), and optionally milestone buffers. Settings left out keep their current values (or the defaults: cut and paste, whole days, leveled). Undoable. Returns the critical chain, the buffers, the focused finish (aggressive date) and the committed finish (end of the project buffer, the date to promise).",
            schema(
                json!({
                    "method": string_enum("How buffers are sized: 'cut_and_paste' (half the chain's safety), 'root_square_error' (square root of the sum of squared safeties, smaller for long chains) or 'percent' (a share of the chain's focused length).", &METHODS),
                    "percent": integer("For method 'percent': the share of the chain's focused length, 0-1000 (default 50)."),
                    "min_buffer": duration("The smallest buffer (a chain with no safety gets none)."),
                    "whole_days": boolean("Round buffers up to whole working days (default true)."),
                    "milestone_buffers": boolean("Add a buffer before each milestone on the critical chain (default false)."),
                    "level": boolean("Level resources on the focused durations first (default true)."),
                }),
                &[],
            ),
            enable_critical_chain,
        ),
        Tool::new(
            "disable_critical_chain",
            "Turn off Critical Chain",
            "Turn Critical Chain mode off: the buffer rows and the links it added go, and each task gets back its duration (with its work), constraint and leveling delay unless they were changed since. Estimates stay. Undoable.",
            schema(json!({}), &[]),
            disable_critical_chain,
        )
        .destructive(),
        Tool::new(
            "get_critical_chain",
            "Get Critical Chain status",
            "Where a plan in Critical Chain mode stands: its settings, the critical chain, each buffer (kind: project, feeding, milestone or phase; size, the chain whose safety it holds, what it protects), dangling chains no buffer protects, overlaps (phase buffers running past the start of the next phase, which is held by its date), the focused and committed finish, and each buffer's status: how much of its chain is done and how much of the buffer the chain has used, in fever chart zones (green on track, yellow watch, red act). With history true, also each buffer's recorded points (the fever chart's trail). Says enabled: false when the mode is off.",
            schema(json!({ "history": boolean("Include each buffer's recorded status points (default false).") }), &[]),
            get_critical_chain,
        )
        .read_only(),
        Tool::new(
            "update_buffer_status",
            "Update buffer status",
            "Critical Chain tracking (enter progress first): each buffer gives up what its chain has used of it, so the dates it protects hold until it runs out (a chain catching up gives buffer back), and each buffer's status is recorded for 'date' in the fever chart's history (replacing a point already there for that day). Returns each buffer's status.",
            schema(json!({ "date": date("The status date (default: the plan's status date, else today).") }), &[]),
            update_buffer_status,
        ),
        Tool::new(
            "simulate_finish",
            "Simulate finish date odds",
            "Monte Carlo: runs the plan many times with each task's duration drawn from its range (focused and safe estimates: focused at even odds, safe at nine in ten; or a three-point estimate) and reports the chance of finishing by the planned, committed and focused finish (and any 'dates' given), the dates half, 8 in 10 and 9 in 10 of the runs finish by, and which tasks most often set the finish. Tasks without a range take what they are planned to take; done work stays done. Reproducible: the same seed gives the same numbers. Changes nothing.",
            schema(
                json!({
                    "runs": integer("How many runs, 1-100000 (default 1000; fewer are made for a very large plan)."),
                    "seed": integer("The random seed (default 48)."),
                    "dates": { "type": "array", "items": { "type": "string" }, "description": "Other dates to give the chance of finishing by, \"YYYY-MM-DD\"." },
                    "histogram": boolean("Include how many runs finished on each day (default false)."),
                }),
                &[],
            ),
            simulate_finish,
        )
        .read_only(),
    ]
}

fn brief(p: &Project, id: TaskId) -> Value {
    json!({ "id": id.0, "name": p.task(id).map(|t| t.name.clone()) })
}

fn method_str(m: BufferMethod) -> &'static str {
    match m {
        BufferMethod::CutAndPaste => "cut_and_paste",
        BufferMethod::RootSquareError => "root_square_error",
        BufferMethod::Percent => "percent",
    }
}

fn settings_json(p: &Project, s: &CcpmSettings) -> Value {
    json!({
        "method": method_str(s.method),
        "method_label": s.method.label(),
        "percent": s.percent,
        "min_buffer": dur(p, s.min_buffer),
        "whole_days": s.whole_days,
        "milestone_buffers": s.milestone_buffers,
        "level": s.level,
    })
}

/// The plan's Critical Chain as it stands (`enabled: false` when the mode is off).
fn report_json(p: &Project) -> Value {
    let (Some(r), Some(c)) = (ccpm::report(p), p.ccpm.as_ref()) else {
        return json!({ "enabled": false });
    };
    let buffers: Vec<Value> = r
        .buffers
        .iter()
        .map(|b| {
            let t = p.task(b.id);
            json!({
                "id": b.id.0,
                "name": t.map(|t| t.name.clone()),
                "kind": enum_str(&b.kind),
                "method": method_str(b.method),
                "size": dur(p, b.size),
                "size_minutes": b.size,
                "chain": b.chain.iter().map(|id| brief(p, *id)).collect::<Vec<_>>(),
                "protects": b.protects.map(|id| brief(p, id)),
                "shortened_by": dur(p, b.shortened_by),
                "start": fmt_dt(t.and_then(|t| t.sched.start)),
                "finish": fmt_dt(t.and_then(|t| t.sched.finish)),
            })
        })
        .collect();
    json!({
        "enabled": true,
        "settings": settings_json(p, &c.settings),
        "critical_chain": r.critical_chain.iter().map(|id| brief(p, *id)).collect::<Vec<_>>(),
        "buffers": buffers,
        "dangling": r.dangling.iter().map(|id| brief(p, *id)).collect::<Vec<_>>(),
        "overlaps": r.overlaps.iter().map(|id| brief(p, *id)).collect::<Vec<_>>(),
        "focused_finish": fmt_dt(r.focused_finish),
        "committed_finish": fmt_dt(r.committed_finish),
        "project_finish": fmt_dt(p.sched.finish),
    })
}

fn status_json(p: &Project, status: &[BufferStatus]) -> Vec<Value> {
    status
        .iter()
        .map(|s| {
            json!({
                "id": s.id.0,
                "name": p.task(s.id).map(|t| t.name.clone()),
                "kind": enum_str(&s.kind),
                "protects": s.protects.map(|id| brief(p, id)),
                "planned_size": dur(p, s.planned_size),
                "consumed": dur(p, s.consumed),
                "consumed_percent": round2(s.consumed_pct),
                "chain_complete_percent": round2(s.complete_pct),
                "zone": enum_str(&s.zone),
                "zone_label": s.zone.label(),
                "chain_end": fmt_dt(s.chain_end),
            })
        })
        .collect()
}

/// A duration argument that may be null (cleared) or left out (kept).
fn estimate_arg(p: &Project, e: &Args, key: &str, now: Option<Minutes>) -> ToolResult<Option<Minutes>> {
    // The raw map: `Args::get` reads a null as left out.
    match e.map().get(key) {
        None => Ok(now),
        Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(parse_duration_value(p, v, key)?.0)),
    }
}

fn set_chain_estimates(ctx: &Ctx, a: &Args) -> ToolResult {
    ctx.edit(
        a,
        "Set Critical Chain Estimates",
        |p, _| {
            let list = a.array("estimates")?.ok_or_else(|| missing("estimates"))?;
            if list.is_empty() {
                return err("'estimates' must name at least one task");
            }
            let mut ids = Vec::with_capacity(list.len());
            for (k, v) in list.iter().enumerate() {
                let e = Args::from_value(v, &format!("estimates[{k}]"))?;
                if let Some(bad) = e.map().keys().find(|key| !matches!(key.as_str(), "task" | "focused" | "safe")) {
                    return err(format!("estimates[{k}]: unknown key '{bad}' (use task, focused and safe)"));
                }
                let id = resolve_task(p, e.get("task").ok_or_else(|| missing(&format!("estimates[{k}].task")))?)
                    .map_err(|x| ToolError(format!("estimates[{k}]: {x}")))?;
                let t = p.task(id).ok_or(PlanError::TaskNotFound(id))?;
                let (now_f, now_s) = (t.focused_duration, t.safe_duration);
                let focused = estimate_arg(p, &e, "focused", now_f)?;
                let safe = estimate_arg(p, &e, "safe", now_s)?;
                p.set_chain_estimates(id, focused, safe).map_err(|x| ToolError(format!("estimates[{k}]: {x}")))?;
                ids.push(id);
            }
            Ok(ids)
        },
        |doc, ids| {
            let p = &doc.project;
            let tasks: Vec<Value> = ids
                .iter()
                .filter_map(|id| p.task(*id))
                .map(|t| {
                    json!({
                        "id": t.id.0,
                        "name": t.name,
                        "focused": t.focused_duration.map(|m| dur(p, m)),
                        "safe": t.safe_duration.map(|m| dur(p, m)),
                        "uses_estimates": ccpm::takes_estimate(t),
                        "note": (!ccpm::takes_estimate(t)).then_some("Kept, but unused: only automatically scheduled, unstarted tasks with a duration use estimates."),
                    })
                })
                .collect();
            Ok(json!({ "tasks": tasks, "critical_chain_on": p.ccpm.is_some() }))
        },
    )
}

fn fill_chain_estimates(ctx: &Ctx, a: &Args) -> ToolResult {
    ctx.edit(
        a,
        "Fill In Critical Chain Estimates",
        |p, _| {
            let percent = match a.u64("percent")? {
                None => 50,
                Some(n) if (1..=100).contains(&n) => n as u8,
                Some(_) => return err("'percent' must be between 1 and 100"),
            };
            Ok(p.fill_chain_estimates(percent))
        },
        |doc, n| Ok(json!({ "filled": n, "critical_chain_on": doc.project.ccpm.is_some() })),
    )
}

fn enable_critical_chain(ctx: &Ctx, a: &Args) -> ToolResult {
    ctx.edit(
        a,
        "Critical Chain",
        |p, _| {
            let mut s = p.ccpm.as_ref().map(|c| c.settings.clone()).unwrap_or_default();
            if let Some(v) = a.get("method").filter(|v| !v.is_null()) {
                s.method = parse_enum(v, "method", &METHODS)?;
            }
            if let Some(n) = a.u64("percent")? {
                if n > u64::from(MAX_PERCENT) {
                    return err(format!("'percent' must be between 0 and {MAX_PERCENT}"));
                }
                s.percent = n as u16;
            }
            if let Some(v) = a.get("min_buffer").filter(|v| !v.is_null()) {
                s.min_buffer = parse_duration_value(p, v, "min_buffer")?.0;
            }
            if let Some(b) = a.bool("whole_days")? {
                s.whole_days = b;
            }
            if let Some(b) = a.bool("milestone_buffers")? {
                s.milestone_buffers = b;
            }
            if let Some(b) = a.bool("level")? {
                s.level = b;
            }
            Ok(p.enable_critical_chain(s)?)
        },
        |doc, r| {
            let mut v = report_json(&doc.project);
            let mut warnings: Vec<&str> = Vec::new();
            if !r.dangling.is_empty() {
                warnings.push("Some chains join neither the critical chain nor a buffer (dangling), so no buffer protects them: link them to a later task, then run enable_critical_chain again.");
            }
            if !r.overlaps.is_empty() {
                warnings.push("Some phase buffers (overlaps) run past the start of the next phase, which is held by its date and does not move: move that date, link the phases, or shorten the phase.");
            }
            if !warnings.is_empty() {
                set(&mut v, "warning", json!(warnings.join(" ")));
            }
            Ok(v)
        },
    )
}

fn disable_critical_chain(ctx: &Ctx, a: &Args) -> ToolResult {
    // Already off: nothing to undo.
    if ctx.read(a, |doc| Ok(doc.project.ccpm.is_none()))? {
        return ctx.read(a, |doc| Ok(json!({ "was_on": false, "enabled": false, "project_finish": fmt_dt(doc.project.sched.finish) })));
    }
    ctx.edit(
        a,
        "Critical Chain Off",
        |p, _| {
            let was_on = p.ccpm.is_some();
            p.disable_critical_chain()?;
            Ok(was_on)
        },
        |doc, was_on| Ok(json!({ "was_on": was_on, "enabled": false, "project_finish": fmt_dt(doc.project.sched.finish) })),
    )
}

fn get_critical_chain(ctx: &Ctx, a: &Args) -> ToolResult {
    let history = a.bool("history")?.unwrap_or(false);
    ctx.read(a, |doc| {
        let p = &doc.project;
        let mut v = report_json(p);
        if let Some(c) = p.ccpm.as_ref() {
            set(&mut v, "buffer_status", json!(status_json(p, &ccpm::buffer_status(p))));
            let mut by_buffer: BTreeMap<u32, Vec<Value>> = BTreeMap::new();
            for h in &c.history {
                by_buffer.entry(h.buffer.0).or_default().push(json!({
                    "date": h.date.to_string(),
                    "chain_complete_percent": round2(h.complete),
                    "consumed_percent": round2(h.consumed),
                }));
            }
            set(&mut v, "status_updates", json!(c.history.iter().map(|h| h.date).collect::<std::collections::BTreeSet<_>>().len()));
            if history {
                let trail: Vec<Value> =
                    by_buffer.into_iter().map(|(id, points)| json!({ "buffer": brief(p, TaskId(id)), "points": points })).collect();
                set(&mut v, "history", json!(trail));
            }
        }
        Ok(v)
    })
}

fn update_buffer_status(ctx: &Ctx, a: &Args) -> ToolResult {
    ctx.edit(
        a,
        "Update Buffer Status",
        |p, _| {
            let date = match a.get("date").filter(|v| !v.is_null()) {
                Some(v) => parse_date(v, "date")?,
                None => p.status_date.unwrap_or_else(plancraft_core::dates::today),
            };
            if p.ccpm.is_none() {
                return err("Critical Chain is off for this plan: turn it on first (enable_critical_chain)");
            }
            Ok((date, p.track_buffers(date)?))
        },
        |doc, (date, status)| {
            let p = &doc.project;
            let r = ccpm::report(p);
            Ok(json!({
                "date": date.to_string(),
                "buffers": status_json(p, &status),
                "committed_finish": fmt_dt(r.as_ref().and_then(|r| r.committed_finish)),
                "focused_finish": fmt_dt(r.as_ref().and_then(|r| r.focused_finish)),
            }))
        },
    )
}

fn simulate_finish(ctx: &Ctx, a: &Args) -> ToolResult {
    let runs = match a.u64("runs")? {
        None => montecarlo::DEFAULT_RUNS,
        Some(n) if (1..=u64::from(MAX_RUNS)).contains(&n) => n as u32,
        Some(_) => return err(format!("'runs' must be between 1 and {MAX_RUNS}")),
    };
    let seed = a.u64("seed")?.unwrap_or(SimSettings::default().seed);
    let histogram = a.bool("histogram")?.unwrap_or(false);
    let listed = a.list("dates");
    if listed.len() > 100 {
        return err("'dates' takes at most 100 dates");
    }
    let mut asked = Vec::with_capacity(listed.len());
    for (k, v) in listed.into_iter().enumerate() {
        asked.push(parse_date(v, &format!("dates[{k}]"))?);
    }
    // Run on a copy, so the plan (and the app showing it) is not held meanwhile.
    let plan = ctx.read(a, |doc| Ok(doc.project.clone()))?;
    {
        let p = &plan;
        let sim = montecarlo::simulate(p, &SimSettings { runs, seed })?;
        let pct = |c: f64| round2(c * 100.0);
        let mut marks: Vec<(&str, Date)> = Vec::new();
        if let Some(f) = sim.planned_finish {
            marks.push(("planned_finish", f.date()));
        }
        if let Some(r) = ccpm::report(p) {
            if let Some(c) = r.committed_finish {
                marks.push(("committed_finish", c.date()));
            }
            if let Some(f) = r.focused_finish {
                marks.push(("focused_finish", f.date()));
            }
        }
        let chances: Vec<Value> = marks
            .iter()
            .map(|(what, d)| json!({ "what": what, "date": d.to_string(), "chance_percent": pct(sim.chance_by(*d)) }))
            .collect();
        let dates: Vec<Value> = asked.iter().map(|d| json!({ "date": d.to_string(), "chance_percent": pct(sim.chance_by(*d)) })).collect();
        let drivers: Vec<Value> =
            sim.critical.iter().take(10).map(|(id, share)| json!({ "task": brief(p, *id), "share_percent": pct(*share) })).collect();
        let fmt = |d: Option<Date>| d.map(|d| d.to_string());
        let mut v = json!({
            "runs": sim.runs,
            "seed": seed,
            "tasks_with_range": sim.uncertain,
            "planned_finish": fmt_dt(sim.planned_finish),
            "p50": fmt(sim.percentile(50.0)),
            "p80": fmt(sim.percentile(80.0)),
            "p90": fmt(sim.percentile(90.0)),
            "earliest": fmt(sim.days.first().map(|(d, _)| *d)),
            "latest": fmt(sim.days.last().map(|(d, _)| *d)),
            "chances": chances,
            "most_often_setting_the_finish": drivers,
        });
        if !dates.is_empty() {
            set(&mut v, "dates", json!(dates));
        }
        if histogram {
            set(&mut v, "finish_days", json!(sim.days.iter().map(|(d, n)| json!([d.to_string(), n])).collect::<Vec<_>>()));
        }
        if sim.uncertain == 0 {
            set(
                &mut v,
                "note",
                json!("No task has a range (focused and safe estimates, or a three-point estimate), so every run finishes as scheduled."),
            );
        }
        if sim.runs < runs {
            set(&mut v, "note_runs", json!(format!("The plan is large: {} runs were made instead of {runs}.", sim.runs)));
        }
        Ok(v)
    }
}
