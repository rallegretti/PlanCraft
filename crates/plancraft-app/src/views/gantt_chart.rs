//! The Gantt chart canvas: timescale, bars, links, and bar dragging.

use std::collections::HashMap;

use egui::{Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use plancraft_core::dates::prelude::*;
use plancraft_core::prelude::*;
use plancraft_core::schedule::{TaskCalendars, project_calendar, task_calendar};

use crate::commands::Command;
use crate::format;
use crate::state::{BarDrag, GanttState};
use crate::theme;
use crate::widgets::grid::scrollbar;
use crate::widgets::timescale;

#[derive(Clone, Debug)]
pub enum ChartAction {
    Select {
        task: TaskId,
        shift: bool,
        ctrl: bool,
    },
    Open(TaskId),
    MoveTo {
        task: TaskId,
        start: DateTime,
    },
    SetFinish {
        task: TaskId,
        finish: DateTime,
    },
    SetProgress {
        task: TaskId,
        pct: u8,
    },
    Link {
        from: TaskId,
        to: TaskId,
    },
    /// Split Task: split the task at this moment.
    Split {
        task: TaskId,
        at: DateTime,
    },
    /// Part `k` (from 1) of a split task now starts at `start`.
    MovePart {
        task: TaskId,
        k: usize,
        start: DateTime,
    },
    /// Part `k` (from 0, not the last) of a split task now ends at `finish`.
    SetPartFinish {
        task: TaskId,
        k: usize,
        finish: DateTime,
    },
    Command(Command),
}

/// Which Gantt view the chart draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind {
    Gantt,
    /// Critical tasks in red, with the baseline under each bar.
    Tracking,
    /// Only the bars of the chosen baselines, stacked in each row ([`GanttState::multi_baselines`]).
    Baselines,
}

pub struct ChartInput<'a> {
    pub project: &'a Project,
    pub rows: &'a [super::Row],
    pub selected: &'a dyn Fn(TaskId) -> bool,
    pub kind: ChartKind,
    pub row_height: f32,
    pub header_height: f32,
    pub blank_rows: usize,
}

#[derive(Clone, Copy)]
struct BarGeom {
    y: f32,
    x0: f32,
    x1: f32,
}

const BAR_H: f32 = 10.0;

/// The baselines in a bit set (bit n = Baseline n), lowest first.
pub fn baseline_slots(mask: u16) -> impl Iterator<Item = u8> {
    (0..=plancraft_core::baseline::MAX_BASELINE).filter(move |n| mask & (1 << n) != 0)
}

/// The bars of `slots` stacked in the row centred on `y` (Multiple Baselines Gantt). Returns the
/// span drawn, for hit testing.
fn baseline_stack(bp: &Painter, g: &GanttState, chart_left: f32, t: &Task, y: f32, rh: f32, slots: &[u8]) -> Option<Rect> {
    // Fit the stack inside the row: gaps shrink first, then the bars.
    let n = slots.len().max(1) as f32;
    let band = (rh - 4.0).max(4.0);
    let gap = if n > 5.0 { 0.5 } else { 1.0 };
    let h = ((band - (n - 1.0) * gap) / n).clamp(0.8, 5.0);
    let top = y - (h * n + (n - 1.0) * gap) / 2.0;
    let mut span: Option<Rect> = None;
    for (k, &slot) in slots.iter().enumerate() {
        let Some(b) = t.baseline_in(slot) else { continue };
        let color = theme::pal().BASELINE_SERIES.get(usize::from(slot)).copied().unwrap_or(theme::pal().BAR_BASELINE);
        let y0 = top + k as f32 * (h + gap);
        let (x0, x1) = (g.x_of(chart_left, b.start), g.x_of(chart_left, b.finish));
        let r = if t.is_milestone() {
            let r = (h / 2.0 + 1.0).max(2.5);
            diamond(bp, pos2(x0, y0 + h / 2.0), r, color, Stroke::NONE);
            Rect::from_center_size(pos2(x0, y0 + h / 2.0), vec2(2.0 * r, 2.0 * r))
        } else {
            let r = Rect::from_min_max(pos2(x0, y0), pos2(x1.max(x0 + 1.0), y0 + h));
            bp.rect_filled(r, if t.sched.is_summary { 0.0 } else { 1.0 }, color);
            r
        };
        span = Some(span.map_or(r, |s| s.union(r)));
    }
    span
}

/// The colour key of the Multiple Baselines Gantt, in the chart's bottom-right corner.
fn baseline_legend(bp: &Painter, body: Rect, slots: &[u8]) {
    let font = FontId::proportional(11.0);
    let y = body.bottom() - 12.0;
    // Right to left: (swatch x, label x, label, colour).
    let mut items = Vec::new();
    let mut x = body.right() - 10.0;
    for &slot in slots.iter().rev() {
        let name = plancraft_core::baseline::PlanSlot::Baseline(slot).name();
        x -= bp.layout_no_wrap(name.clone(), font.clone(), theme::pal().TEXT).size().x;
        let label_x = x;
        x -= 14.0;
        let color = theme::pal().BASELINE_SERIES.get(usize::from(slot)).copied().unwrap_or(theme::pal().BAR_BASELINE);
        items.push((x, label_x, name, color));
        x -= 12.0;
    }
    if items.is_empty() {
        return;
    }
    let bg = Rect::from_min_max(pos2(x + 4.0, y - 9.0), pos2(body.right() - 4.0, y + 9.0));
    bp.rect_filled(bg, 3.0, theme::pal().BG);
    bp.rect_stroke(bg, 3.0, Stroke::new(1.0, theme::pal().GRID_LINE_STRONG), StrokeKind::Inside);
    for (sx, lx, name, color) in items {
        bp.rect_filled(Rect::from_min_size(pos2(sx, y - 3.0), vec2(10.0, 6.0)), 1.0, color);
        bp.text(pos2(lx, y), Align2::LEFT_CENTER, name, font.clone(), theme::pal().TEXT);
    }
}

fn diamond(painter: &Painter, c: Pos2, r: f32, fill: Color32, stroke: Stroke) {
    painter.add(Shape::convex_polygon(vec![c + vec2(0.0, -r), c + vec2(r, 0.0), c + vec2(0.0, r), c + vec2(-r, 0.0)], fill, stroke));
}

fn arrow_head(painter: &Painter, tip: Pos2, dir: egui::Vec2, color: Color32) {
    let d = dir.normalized();
    let n = vec2(-d.y, d.x);
    let base = tip - d * 5.0;
    painter.add(Shape::convex_polygon(vec![tip, base + n * 3.0, base - n * 3.0], color, Stroke::NONE));
}

fn polyline(painter: &Painter, pts: &[Pos2], stroke: Stroke) {
    painter.add(Shape::line(pts.to_vec(), stroke));
}

/// Shows the chart. `scroll_y` is shared with the task table.
pub fn show(ui: &mut Ui, rect: Rect, g: &mut GanttState, scroll_y: &mut f32, input: &ChartInput) -> Vec<ChartAction> {
    let mut actions = Vec::new();
    let p = input.project;
    let rh = input.row_height;
    let tracking = input.kind == ChartKind::Tracking;
    let multi = input.kind == ChartKind::Baselines;
    let multi_slots: Vec<u8> = baseline_slots(g.multi_baselines).collect();
    let header = Rect::from_min_size(rect.min, vec2(rect.width() - 12.0, input.header_height));
    let body = Rect::from_min_max(pos2(rect.left(), header.bottom()), pos2(rect.right() - 12.0, rect.bottom() - 12.0));
    let chart_left = body.left();
    // Slack lines need each task's calendar: one per distinct calendar for this frame.
    let mut slack_cals = g.show_slack.then(|| TaskCalendars::new(p));

    // Initial positioning per project.
    if g.initialized_for != Some(p.id) {
        g.initialized_for = Some(p.id);
        g.scroll_to(p.sched.start.unwrap_or(p.start));
    }

    let resp = ui.interact(body, ui.id().with("gantt_body"), Sense::click_and_drag());

    // Wheel: vertical scroll, Ctrl = zoom, Shift = horizontal.
    if ui.rect_contains_pointer(body) {
        let (scroll, zoom_mod, shift, pointer) =
            ui.input(|i| (i.smooth_scroll_delta, i.modifiers.command, i.modifiers.shift, i.pointer.hover_pos()));
        if zoom_mod {
            let z = ui.input(|i| i.zoom_delta());
            if (z - 1.0).abs() > 1e-4 {
                g.zoom_by(z, pointer.map(|p| p.x).unwrap_or(body.center().x), chart_left);
            }
        } else if shift {
            let dx = scroll.y + scroll.x;
            g.left = plancraft_core::dates::add_minutes(g.left, -((dx / g.px_per_day * 1440.0) as i64));
        } else {
            *scroll_y -= scroll.y;
            if scroll.x.abs() > 0.0 {
                g.left = plancraft_core::dates::add_minutes(g.left, -((scroll.x / g.px_per_day * 1440.0) as i64));
            }
        }
    }
    let content_h = (input.rows.len() + input.blank_rows) as f32 * rh;
    *scroll_y = scroll_y.clamp(0.0, (content_h - body.height() + rh).max(0.0));

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::pal().BG);

    // ---- Timescale & background ----
    let ticks = timescale::paint_header(&painter.with_clip_rect(header), header, g);
    let bp = painter.with_clip_rect(body);
    let proj_cal = project_calendar(p);
    if g.px_per_day >= 4.0 {
        // Non-working day shading.
        let mut d = g.left.date();
        let end = g.time_at(chart_left, body.right()).date();
        while d <= end {
            if !proj_cal.is_working_day(d) {
                let t0 = d.and_time(Time::MIN);
                let x0 = g.x_of(chart_left, t0);
                let x1 = g.x_of(chart_left, plancraft_core::dates::add_minutes(t0, 1440));
                bp.rect_filled(Rect::from_x_y_ranges(x0..=x1, body.y_range()), 0.0, theme::pal().NONWORKING);
            }
            // Stops at the last representable day instead of overflowing.
            let Some(next) = plancraft_core::dates::next_day(d) else { break };
            d = next;
        }
    }
    let (_, bottom_unit) = timescale::tiers(g.px_per_day);
    for (x, _) in &ticks {
        if bottom_unit != timescale::Unit::Day || g.px_per_day >= 14.0 {
            bp.vline(x.round() + 0.5, body.y_range(), Stroke::new(1.0, theme::pal().CHART_GRID));
        }
    }
    // Row separators (light) for readability.
    let first = (*scroll_y / rh).floor().max(0.0) as usize;
    let last = ((*scroll_y + body.height()) / rh).ceil() as usize + 1;
    for r in first..last.min(input.rows.len()) {
        let y = body.top() + r as f32 * rh - *scroll_y;
        if super::task_at(p, input.rows, r).is_some_and(|t| (input.selected)(t.id)) {
            bp.rect_filled(Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), rh)), 0.0, theme::pal().SELECTION_TINT);
        }
    }

    // Today & status date & project start.
    let now = plancraft_core::dates::now();
    let xt = g.x_of(chart_left, now);
    if body.x_range().contains(xt) {
        dashed_vline(&bp, xt, body.top(), body.bottom(), theme::pal().TODAY);
    }
    if let Some(sd) = p.status_date {
        let xs = g.x_of(chart_left, proj_cal.day_finish(sd));
        if body.x_range().contains(xs) {
            dashed_vline(&bp, xs, body.top(), body.bottom(), theme::pal().STATUS_DATE);
        }
    }
    let xps = g.x_of(chart_left, p.start);
    if body.x_range().contains(xps) {
        bp.vline(xps, body.y_range(), Stroke::new(1.0, theme::pal().PROJECT_START));
    }

    // ---- Geometry for all rows (links need off-screen ones too) ----
    let mut geom: HashMap<TaskId, BarGeom> = HashMap::with_capacity(input.rows.len());
    for (r, idx) in input.rows.iter().enumerate().filter_map(|(r, row)| row.task().map(|i| (r, i))) {
        let Some(t) = p.tasks.get(idx) else { continue };
        let (Some(s), Some(f)) = (t.sched.start, t.sched.finish) else {
            continue;
        };
        let y = body.top() + r as f32 * rh - *scroll_y + rh / 2.0;
        geom.insert(t.id, BarGeom { y, x0: g.x_of(chart_left, s), x1: g.x_of(chart_left, f) });
    }

    // ---- Links ----
    if g.show_links && !multi {
        let link_stroke = Stroke::new(1.0, theme::pal().LINK);
        for idx in input.rows.iter().filter_map(super::Row::task) {
            let Some(t) = p.tasks.get(idx) else { continue };
            let Some(sg) = geom.get(&t.id).copied() else {
                continue;
            };
            for d in &t.predecessors {
                let Some(pid) = d.predecessor.local() else {
                    continue;
                };
                let Some(pg) = geom.get(&pid).copied() else {
                    continue;
                };
                let top_vis = body.top() - rh;
                let bot_vis = body.bottom() + rh;
                if (pg.y < top_vis && sg.y < top_vis) || (pg.y > bot_vis && sg.y > bot_vis) {
                    continue;
                }
                let critical = g.show_critical && t.sched.critical && p.task(pid).is_some_and(|pt| pt.sched.critical);
                let stroke = if critical { Stroke::new(1.2, theme::pal().BAR_CRITICAL_EDGE) } else { link_stroke };
                let color = stroke.color;
                let down = sg.y > pg.y;
                let half = BAR_H / 2.0 + 1.0;
                let succ_ms = t.is_milestone();
                match d.kind {
                    LinkType::FS => {
                        let sx = if succ_ms { sg.x0 } else { sg.x0 + 3.0 };
                        if sx >= pg.x1 + 6.0 {
                            let ty = if down { sg.y - half } else { sg.y + half };
                            polyline(&bp, &[pos2(pg.x1, pg.y), pos2(sx, pg.y), pos2(sx, ty)], stroke);
                            arrow_head(&bp, pos2(sx, ty), vec2(0.0, if down { 1.0 } else { -1.0 }), color);
                        } else {
                            let mid_y = if down { pg.y + rh / 2.0 } else { pg.y - rh / 2.0 };
                            let xa = pg.x1 + 6.0;
                            let xb = sg.x0 - 8.0;
                            polyline(
                                &bp,
                                &[
                                    pos2(pg.x1, pg.y),
                                    pos2(xa, pg.y),
                                    pos2(xa, mid_y),
                                    pos2(xb, mid_y),
                                    pos2(xb, sg.y),
                                    pos2(sg.x0 - 1.0, sg.y),
                                ],
                                stroke,
                            );
                            arrow_head(&bp, pos2(sg.x0 - 1.0, sg.y), vec2(1.0, 0.0), color);
                        }
                    }
                    LinkType::SS => {
                        let xa = pg.x0.min(sg.x0) - 8.0;
                        polyline(&bp, &[pos2(pg.x0, pg.y), pos2(xa, pg.y), pos2(xa, sg.y), pos2(sg.x0 - 1.0, sg.y)], stroke);
                        arrow_head(&bp, pos2(sg.x0 - 1.0, sg.y), vec2(1.0, 0.0), color);
                    }
                    LinkType::FF => {
                        let xa = pg.x1.max(sg.x1) + 8.0;
                        polyline(&bp, &[pos2(pg.x1, pg.y), pos2(xa, pg.y), pos2(xa, sg.y), pos2(sg.x1 + 1.0, sg.y)], stroke);
                        arrow_head(&bp, pos2(sg.x1 + 1.0, sg.y), vec2(-1.0, 0.0), color);
                    }
                    LinkType::SF => {
                        let xa = pg.x0 - 8.0;
                        let xb = sg.x1 + 8.0;
                        let mid_y = if down { pg.y + rh / 2.0 } else { pg.y - rh / 2.0 };
                        polyline(
                            &bp,
                            &[pos2(pg.x0, pg.y), pos2(xa, pg.y), pos2(xa, mid_y), pos2(xb, mid_y), pos2(xb, sg.y), pos2(sg.x1 + 1.0, sg.y)],
                            stroke,
                        );
                        arrow_head(&bp, pos2(sg.x1 + 1.0, sg.y), vec2(-1.0, 0.0), color);
                    }
                }
            }
        }
    }

    // Milestone membership: dashed connectors from member tasks to their milestone.
    if g.show_links && !multi {
        let stroke = Stroke::new(1.0, theme::pal().MEMBER_LINK);
        for idx in input.rows.iter().filter_map(super::Row::task) {
            let Some(t) = p.tasks.get(idx) else { continue };
            if !t.is_milestone() || t.members.is_empty() {
                continue;
            }
            let Some(mg) = geom.get(&t.id).copied() else { continue };
            for m in &t.members {
                let Some(gm) = m.local().and_then(|id| geom.get(&id)).copied() else { continue };
                if (gm.y < body.top() && mg.y < body.top()) || (gm.y > body.bottom() && mg.y > body.bottom()) {
                    continue;
                }
                let xm = mg.x0.max(gm.x1 + 4.0);
                let pts = [pos2(gm.x1, gm.y), pos2(xm, gm.y), pos2(xm, mg.y + if mg.y > gm.y { -7.0 } else { 7.0 })];
                bp.extend(Shape::dashed_line(&pts, stroke, 3.0, 3.0));
            }
        }
    }

    // ---- Bars ----
    let label_font = FontId::proportional(11.5);
    let mut hovered: Option<(TaskId, &'static str)> = None;
    // The part of a split task under the pointer (with the "part" and "part_end" zones).
    let mut hovered_part: Option<usize> = None;
    // Only where nothing covers the chart (a menu, a dialog): bar tooltips and cursors under one
    // would show through it. Drags follow the pointer separately.
    let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|_| ui.rect_contains_pointer(body));
    for r in first..last.min(input.rows.len()) {
        let idx = match input.rows.get(r) {
            Some(super::Row::Task(idx)) => *idx,
            Some(super::Row::Group(group)) => {
                // A group header spans its tasks, drawn like a summary bar on a tinted row.
                let y = body.top() + r as f32 * rh - *scroll_y;
                bp.rect_filled(Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), rh)), 0.0, theme::pal().HEADER_BG);
                let tasks = group.tasks.iter().filter_map(|&i| p.tasks.get(i));
                let start = tasks.clone().filter_map(|t| t.sched.start).min();
                let finish = tasks.filter_map(|t| t.sched.finish).max();
                if let (Some(s), Some(f)) = (start, finish) {
                    let (x0, x1) = (g.x_of(chart_left, s), g.x_of(chart_left, f).max(g.x_of(chart_left, s) + 1.0));
                    let yc = y + rh / 2.0;
                    bp.rect_filled(Rect::from_min_max(pos2(x0, yc - 3.0), pos2(x1, yc + 2.0)), 0.0, theme::pal().ACCENT_MID);
                }
                continue;
            }
            None => continue,
        };
        let Some(t) = p.tasks.get(idx) else { continue };
        let Some(bg) = geom.get(&t.id).copied() else {
            continue;
        };
        let y = bg.y;
        let (x0, x1) = (bg.x0, bg.x1.max(bg.x0));
        let critical = (g.show_critical || tracking) && t.sched.critical;
        let summary = t.sched.is_summary;
        let bar_rect = Rect::from_min_max(pos2(x0, y - BAR_H / 2.0), pos2(x1.max(x0 + 1.0), y + BAR_H / 2.0));

        if multi {
            // Only the baselines: no current bar to drag, but a click still selects the task.
            if let Some(span) = baseline_stack(&bp, g, chart_left, t, y, rh, &multi_slots)
                && let Some(pp) = pointer
                && body.contains(pp)
                && span.expand2(vec2(2.0, 3.0)).contains(pp)
            {
                hovered = Some((t.id, "select"));
            }
            continue;
        }

        // Baseline (below the bar).
        let baseline = t.baseline_in(g.baseline_slot).filter(|_| g.show_baseline || tracking);
        if let Some(b) = baseline {
            let bx0 = g.x_of(chart_left, b.start);
            let bx1 = g.x_of(chart_left, b.finish);
            if t.is_milestone() {
                diamond(&bp, pos2(bx0, y + 6.0), 4.0, theme::pal().BAR_BASELINE, Stroke::NONE);
            } else {
                bp.rect_filled(Rect::from_min_max(pos2(bx0, y + 3.0), pos2(bx1.max(bx0 + 1.0), y + 8.0)), 1.0, theme::pal().BAR_BASELINE);
            }
        }
        let y_shift = if baseline.is_some() { -3.0 } else { 0.0 };
        let bar_rect = bar_rect.translate(vec2(0.0, y_shift));
        let yc = y + y_shift;

        if t.is_milestone() {
            let fill = if critical {
                theme::pal().BAR_CRITICAL
            } else if t.is_complete() {
                theme::pal().ACCENT_DARK
            } else {
                theme::pal().MILESTONE
            };
            diamond(&bp, pos2(x0, yc), 6.5, fill, Stroke::new(1.0, theme::pal().BG));
            let label = t.sched.finish.map(|f| f.format("%-m/%-d").to_string()).unwrap_or_default().to_string();
            bp.text(pos2(x0 + 10.0, yc), Align2::LEFT_CENTER, label, label_font.clone(), theme::pal().TEXT);
            if t.deadline.is_some_and(|dl| t.sched.finish.is_some_and(|f| f > dl)) {
                bp.text(pos2(x0 - 10.0, yc), Align2::RIGHT_CENTER, "⚠", label_font.clone(), theme::pal().ERROR);
            }
        } else if summary {
            // A manually scheduled summary is drawn in the manual-task colour.
            let manual = t.sched.rollup_start.is_some();
            let fill = if critical {
                theme::pal().BAR_CRITICAL_EDGE
            } else if manual {
                theme::pal().BAR_MANUAL
            } else {
                theme::pal().BAR_SUMMARY
            };
            let r = Rect::from_min_max(pos2(x0, yc - 4.0), pos2(x1, yc + 1.0));
            bp.rect_filled(r, 0.0, fill);
            // Its subtasks' span as a thin bar below it, red where it lies outside the summary.
            if let (Some(rs), Some(rf)) = (t.sched.rollup_start, t.sched.rollup_finish) {
                let (rx0, rx1) = (g.x_of(chart_left, rs), g.x_of(chart_left, rf));
                let yb = y + 8.0;
                let line = |a: f32, b: f32, color: Color32| {
                    if b > a {
                        bp.rect_filled(Rect::from_min_max(pos2(a, yb), pos2(b, yb + 2.0)), 0.0, color);
                    }
                };
                line(rx0, rx1.max(rx0 + 1.0), theme::pal().BAR_SUMMARY);
                line(rx0, rx1.min(x0), theme::pal().ERROR);
                line(rx0.max(x1), rx1, theme::pal().ERROR);
            }
            for x in [x0, x1] {
                bp.add(Shape::convex_polygon(
                    vec![pos2(x - 4.0, yc + 1.0), pos2(x + 4.0, yc + 1.0), pos2(x, yc + 6.0)],
                    fill,
                    Stroke::NONE,
                ));
            }
            if g.show_progress && t.sched.percent_complete > 0.0 {
                let px = x0 + (x1 - x0) * t.sched.percent_complete / 100.0;
                bp.rect_filled(Rect::from_min_max(pos2(x0, yc - 2.5), pos2(px, yc - 0.5)), 0.0, theme::pal().GOLD);
            }
        } else {
            let manual = t.mode == ScheduleMode::Manual;
            let (fill, edge) = if !t.active {
                (theme::pal().BAR_INACTIVE, theme::pal().BAR_BASELINE)
            } else if t.buffer.is_some() {
                (theme::pal().BAR_BUFFER, theme::pal().BAR_BUFFER_EDGE)
            } else if critical {
                (theme::pal().BAR_CRITICAL, theme::pal().BAR_CRITICAL_EDGE)
            } else if manual {
                (theme::pal().BAR_MANUAL, theme::pal().BAR_TASK_EDGE)
            } else if let Some([r, gg, b]) = t.bar_color {
                (Color32::from_rgb(r, gg, b), Color32::from_rgb(r / 2, gg / 2, b / 2))
            } else {
                (theme::pal().BAR_TASK, theme::pal().BAR_TASK_EDGE)
            };
            // A split task: its working parts joined by dots across the pauses.
            let split = t.sched.parts.len() > 1;
            if split {
                let clip = bp.clip_rect();
                let mut prev: Option<f32> = None;
                for &(a, b) in &t.sched.parts {
                    let (xa, xb) = (g.x_of(chart_left, a), g.x_of(chart_left, b));
                    if let Some(px) = prev {
                        // Dots only across the visible part, so a far-off resume date stays cheap.
                        let (lo, hi) = ((px + 2.0).max(clip.left() - 5.0), (xa - 1.0).min(clip.right() + 5.0));
                        let mut x = lo;
                        while x < hi {
                            bp.hline(x..=(x + 2.0).min(hi), yc, Stroke::new(1.0, edge));
                            x += 5.0;
                        }
                    }
                    let r = Rect::from_min_max(pos2(xa, bar_rect.top()), pos2(xb.max(xa + 1.0), bar_rect.bottom()));
                    bp.rect_filled(r, 2.0, fill);
                    bp.rect_stroke(r, 2.0, Stroke::new(1.0, edge), StrokeKind::Inside);
                    prev = Some(xb);
                }
            } else {
                bp.rect_filled(bar_rect, 2.0, fill);
                if t.buffer.is_some() {
                    // A buffer: stripes across its visible part.
                    let clip = bp.clip_rect().intersect(bar_rect);
                    let striped = bp.with_clip_rect(clip);
                    let (h, mut x) = (bar_rect.height(), clip.left() - bar_rect.height() - (clip.left() - bar_rect.left()).rem_euclid(6.0));
                    while x < clip.right() {
                        striped.line_segment([pos2(x, bar_rect.bottom()), pos2(x + h, bar_rect.top())], Stroke::new(1.0, edge));
                        x += 6.0;
                    }
                }
                bp.rect_stroke(bar_rect, 2.0, Stroke::new(1.0, edge), StrokeKind::Inside);
            }
            if manual {
                // Bracket ends mark manually scheduled tasks.
                for (x, dir) in [(bar_rect.left(), 1.0), (bar_rect.right(), -1.0)] {
                    bp.line_segment([pos2(x, bar_rect.top() - 2.0), pos2(x, bar_rect.bottom() + 2.0)], Stroke::new(2.0, edge));
                    bp.line_segment([pos2(x, bar_rect.top() - 2.0), pos2(x + 3.0 * dir, bar_rect.top() - 2.0)], Stroke::new(2.0, edge));
                }
            }
            if g.show_progress && t.sched.percent_complete > 0.0 {
                match (split, t.sched.stop) {
                    // The work done fills the parts up to the stop.
                    (true, Some(stop)) => {
                        for &(a, b) in t.sched.parts.iter().filter(|(a, _)| *a < stop) {
                            let (xa, xb) = (g.x_of(chart_left, a), g.x_of(chart_left, b.min(stop)));
                            bp.rect_filled(Rect::from_min_max(pos2(xa, yc - 1.5), pos2(xb, yc + 1.5)), 0.0, theme::pal().BAR_PROGRESS);
                        }
                    }
                    _ => {
                        let px = x0 + (x1 - x0) * t.sched.percent_complete / 100.0;
                        bp.rect_filled(Rect::from_min_max(pos2(x0, yc - 1.5), pos2(px, yc + 1.5)), 0.0, theme::pal().BAR_PROGRESS);
                    }
                }
            }
            if t.sched.total_slack > 0
                && let Some(f) = t.sched.finish
                && let Some(cal) = slack_cals.as_mut().and_then(|c| c.of(idx))
            {
                let lf = cal.add(f, t.sched.total_slack);
                let sx = g.x_of(chart_left, lf);
                bp.hline(x1..=sx, yc + BAR_H / 2.0 + 2.0, Stroke::new(1.5, theme::pal().BAR_SLACK));
            }
            if t.buffer.is_none() && t.deadline.is_some_and(|dl| t.sched.finish.is_some_and(|f| f > dl)) {
                bp.text(pos2(x1 + 3.0, yc - 8.0), Align2::LEFT_CENTER, "⚠", FontId::proportional(10.0), theme::pal().ERROR);
            }
        }
        // Deadline marker (a feeding buffer's deadline is only where it joins the chain).
        if let Some(dl) = t.deadline.filter(|_| t.buffer.is_none()) {
            let xd = g.x_of(chart_left, dl);
            bp.add(Shape::convex_polygon(
                vec![pos2(xd, yc - 6.0), pos2(xd + 5.0, yc - 6.0), pos2(xd, yc - 1.0)],
                theme::pal().DEADLINE,
                Stroke::NONE,
            ));
            bp.vline(xd, (yc - 6.0)..=(yc + 6.0), Stroke::new(1.0, theme::pal().DEADLINE));
        }
        // Resource names or initials to the right (a buffer's kind and size: it has no resources).
        if g.show_resource_names && !summary && !t.is_milestone() {
            let names = match &t.buffer {
                Some(b) => format!("{} {}", b.kind.label(), p.format_duration(t.duration, false)),
                None if g.show_resource_initials => p.format_resource_initials(t.id),
                None => p.format_resource_names(t.id),
            };
            if !names.is_empty() {
                bp.text(
                    pos2(x1 + 6.0, yc),
                    Align2::LEFT_CENTER,
                    plancraft_core::bidi::display(&names),
                    label_font.clone(),
                    theme::pal().TEXT,
                );
            }
        }

        // Hit testing.
        if let Some(pp) = pointer
            && body.contains(pp)
        {
            let hit =
                if t.is_milestone() { Rect::from_center_size(pos2(x0, yc), vec2(14.0, 14.0)) } else { bar_rect.expand2(vec2(2.0, 3.0)) };
            // The parts of a task split as planned move on their own, unless work is under way
            // (work done stays where it happened) or it also has pauses in work under way.
            let planned = !summary && t.splits.is_empty() && t.actual_start.is_none() && t.sched.parts.len() > 1;
            let part_at = |x: f32| {
                // The part nearest the pointer, so tiny gaps at low zoom resolve sensibly.
                t.sched
                    .parts
                    .iter()
                    .map(|&(a, b)| (g.x_of(chart_left, a), g.x_of(chart_left, b)))
                    .enumerate()
                    .min_by(|(_, p), (_, q)| {
                        let d = |(a, b): (f32, f32)| {
                            if x < a {
                                a - x
                            } else if x > b {
                                x - b
                            } else {
                                0.0
                            }
                        };
                        d(*p).total_cmp(&d(*q))
                    })
                    .map(|(k, _)| k)
            };
            if hit.contains(pp) && g.split_mode {
                if !summary && !t.is_milestone() {
                    hovered = Some((t.id, "split"));
                }
            } else if hit.contains(pp)
                && planned
                && let Some(k) = part_at(pp.x)
            {
                let (a, b) = t.sched.parts.get(k).map_or((x0, x1), |&(a, b)| (g.x_of(chart_left, a), g.x_of(chart_left, b)));
                let last = k + 1 == t.sched.parts.len();
                // Only a part wide enough has a separate end to drag.
                let at_end = b - a > 12.0 && pp.x >= b - 5.0;
                hovered_part = Some(k);
                hovered = Some((
                    t.id,
                    match (at_end, last, k) {
                        (true, true, _) => "end",
                        (true, false, _) => "part_end",
                        (false, _, 0) => "bar",
                        (false, _, _) => "part",
                    },
                ));
            } else if hit.contains(pp) {
                let zone = if summary || t.is_milestone() {
                    "bar"
                } else if pp.x >= hit.right() - 5.0 {
                    "end"
                } else if pp.x <= hit.left() + 4.0 && x1 - x0 > 14.0 {
                    "progress"
                } else {
                    "bar"
                };
                hovered = Some((t.id, zone));
            }
        }
    }

    // Project summary bar across the top.
    if g.show_project_summary
        && let (Some(s), Some(f)) = (p.sched.start, p.sched.finish)
    {
        let x0 = g.x_of(chart_left, s);
        let x1 = g.x_of(chart_left, f);
        bp.rect_filled(Rect::from_min_max(pos2(x0, body.top() + 2.0), pos2(x1, body.top() + 5.0)), 0.0, theme::pal().ACCENT_DARK);
    }

    if multi {
        baseline_legend(&bp, body, &multi_slots);
    }

    // ---- Interaction ----
    match hovered {
        Some((_, "select")) => ui.ctx().set_cursor_icon(CursorIcon::PointingHand),
        Some((_, "split")) => ui.ctx().set_cursor_icon(CursorIcon::Crosshair),
        Some((_, "part")) => ui.ctx().set_cursor_icon(CursorIcon::Move),
        Some((_, "end" | "part_end")) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
        Some((_, "progress")) => ui.ctx().set_cursor_icon(CursorIcon::ResizeEast),
        Some(_) => ui.ctx().set_cursor_icon(CursorIcon::Grab),
        None => {}
    }
    if resp.drag_started()
        && !multi
        && !g.split_mode
        && let Some((tid, zone)) = hovered
        && let Some(t) = p.task(tid)
    {
        let grab_x = resp.interact_pointer_pos().map(|pp| pp.x).unwrap_or(0.0);
        let start = t.sched.start.unwrap_or(p.start);
        let part = hovered_part.and_then(|k| t.sched.parts.get(k).map(|&(a, _)| (k, a)));
        g.drag = Some(match (zone, part) {
            ("part", Some((k, a))) => BarDrag::Part { task: tid, k, grab_dx: grab_x - g.x_of(chart_left, a), origin: a },
            ("part_end", Some((k, _))) => BarDrag::PartEnd { task: tid, k },
            _ => match zone {
                "end" => BarDrag::Resize { task: tid },
                "progress" => BarDrag::Progress { task: tid },
                _ if t.sched.is_summary => BarDrag::Link { from: tid },
                _ => BarDrag::Move { task: tid, grab_dx: grab_x - g.x_of(chart_left, start), origin_start: start },
            },
        });
    }
    let snap = |t: DateTime| -> DateTime {
        if g.px_per_day >= 72.0 {
            let midnight = t.date().and_time(Time::MIN);
            plancraft_core::dates::add_minutes(midnight, t.signed_duration_since(midnight).num_minutes().saturating_add(30) / 60 * 60)
        } else {
            plancraft_core::dates::add_minutes(t, 12 * 60).date().and_time(Time::MIN)
        }
    };
    // A drag ends without a change when Escape is pressed, or when it can no longer end here: the
    // button was released outside the window (no drag stop arrives), or a new press arrives while
    // it lasts (the release was lost on the way, as some platforms do outside the window; the
    // click must not drop the bar where it lands). While the button is held the drag goes on,
    // also with the pointer outside the window for a moment.
    if g.drag.is_some() {
        let (esc, released, pressed) = ui.input(|i| (i.key_pressed(egui::Key::Escape), !i.pointer.any_down(), i.pointer.any_pressed()));
        if esc || pressed || (released && !resp.drag_stopped()) {
            g.drag = None;
        }
    }
    if let (Some(drag), Some(pp)) = (g.drag.clone(), ui.input(|i| i.pointer.interact_pos())) {
        let row_at = |y: f32| -> Option<usize> {
            let r = ((y - body.top() + *scroll_y) / rh).floor();
            (r >= 0.0 && (r as usize) < input.rows.len()).then_some(r as usize)
        };
        match drag {
            BarDrag::Move { task, grab_dx, origin_start } => {
                let src = geom.get(&task).copied();
                // Dragging vertically switches to linking, like Microsoft Project.
                if let Some(sg) = src
                    && (pp.y - sg.y).abs() > rh * 0.9
                {
                    g.drag = Some(BarDrag::Link { from: task });
                } else {
                    let name = p.task(task).map_or("", |t| t.name.as_str());
                    let new_start = snap(g.time_at(chart_left, pp.x - grab_dx));
                    let dur_px = geom.get(&task).map(|bgm| bgm.x1 - bgm.x0).unwrap_or(0.0);
                    let x = g.x_of(chart_left, new_start);
                    if let Some(sg) = src {
                        let ghost =
                            Rect::from_min_max(pos2(x, sg.y - BAR_H / 2.0 - 1.0), pos2(x + dur_px.max(2.0), sg.y + BAR_H / 2.0 + 1.0));
                        bp.rect_stroke(ghost, 2.0, Stroke::new(1.5, theme::pal().ACCENT), StrokeKind::Outside);
                    }
                    tooltip_at(ui, pp, &format!("{name}\nStart: {}", format::date_long(Some(new_start))));
                    if resp.drag_stopped() {
                        g.drag = None;
                        if new_start != origin_start {
                            actions.push(ChartAction::MoveTo { task, start: new_start });
                        }
                    }
                }
            }
            BarDrag::Part { task, k, grab_dx, origin } => {
                let new_start = snap(g.time_at(chart_left, pp.x - grab_dx));
                if let Some((a, b)) = p.task(task).and_then(|t| t.sched.parts.get(k).copied())
                    && let Some(sg) = geom.get(&task)
                {
                    let x = g.x_of(chart_left, new_start);
                    let w = (g.x_of(chart_left, b) - g.x_of(chart_left, a)).max(2.0);
                    let ghost = Rect::from_min_max(pos2(x, sg.y - BAR_H / 2.0 - 1.0), pos2(x + w, sg.y + BAR_H / 2.0 + 1.0));
                    bp.rect_stroke(ghost, 2.0, Stroke::new(1.5, theme::pal().ACCENT), StrokeKind::Outside);
                }
                tooltip_at(ui, pp, &format!("Part {}\nStart: {}", k + 1, format::date_long(Some(new_start))));
                if resp.drag_stopped() {
                    g.drag = None;
                    if new_start != origin {
                        actions.push(ChartAction::MovePart { task, k, start: new_start });
                    }
                }
            }
            BarDrag::PartEnd { task, k } => {
                let new_finish = snap(g.time_at(chart_left, pp.x));
                if let Some((a, _)) = p.task(task).and_then(|t| t.sched.parts.get(k).copied())
                    && let Some(sg) = geom.get(&task)
                {
                    let x0 = g.x_of(chart_left, a);
                    let x = g.x_of(chart_left, new_finish).max(x0 + 2.0);
                    let ghost = Rect::from_min_max(pos2(x0, sg.y - BAR_H / 2.0 - 1.0), pos2(x, sg.y + BAR_H / 2.0 + 1.0));
                    bp.rect_stroke(ghost, 2.0, Stroke::new(1.5, theme::pal().ACCENT), StrokeKind::Outside);
                }
                tooltip_at(ui, pp, &format!("Part {}\nFinish: {}", k + 1, format::date_long(Some(new_finish))));
                if resp.drag_stopped() {
                    g.drag = None;
                    actions.push(ChartAction::SetPartFinish { task, k, finish: new_finish });
                }
            }
            BarDrag::Resize { task } => {
                let name = p.task(task).map_or("", |t| t.name.as_str());
                let new_finish = snap(g.time_at(chart_left, pp.x));
                if let Some(sg) = geom.get(&task) {
                    let x = g.x_of(chart_left, new_finish).max(sg.x0 + 2.0);
                    bp.rect_stroke(
                        Rect::from_min_max(pos2(sg.x0, sg.y - BAR_H / 2.0 - 1.0), pos2(x, sg.y + BAR_H / 2.0 + 1.0)),
                        2.0,
                        Stroke::new(1.5, theme::pal().ACCENT),
                        StrokeKind::Outside,
                    );
                }
                tooltip_at(ui, pp, &format!("{name}\nFinish: {}", format::date_long(Some(new_finish))));
                if resp.drag_stopped() {
                    g.drag = None;
                    actions.push(ChartAction::SetFinish { task, finish: new_finish });
                }
            }
            BarDrag::Progress { task } => {
                if let Some(sg) = geom.get(&task) {
                    let linear = (((pp.x - sg.x0) / (sg.x1 - sg.x0).max(1.0)) * 100.0).clamp(0.0, 100.0).round() as u8;
                    // A split task does no work during its pauses: count only its working parts.
                    let split_pct = p.task(task).filter(|t| t.sched.parts.len() > 1 && t.duration > 0).and_then(|t| {
                        let cal = task_calendar(p, p.task_index(task)?);
                        let done = plancraft_core::schedule::work_done_by(&t.sched.parts, &cal, g.time_at(chart_left, pp.x));
                        u8::try_from((done.saturating_mul(100).saturating_add(t.duration / 2) / t.duration).clamp(0, 100)).ok()
                    });
                    let pct = split_pct.unwrap_or(linear);
                    let px = if split_pct.is_some() { pp.x.clamp(sg.x0, sg.x1) } else { sg.x0 + (sg.x1 - sg.x0) * pct as f32 / 100.0 };
                    bp.rect_filled(Rect::from_min_max(pos2(sg.x0, sg.y - 2.0), pos2(px, sg.y + 2.0)), 0.0, theme::pal().GOLD);
                    tooltip_at(ui, pp, &format!("{pct}% complete"));
                    if resp.drag_stopped() {
                        g.drag = None;
                        actions.push(ChartAction::SetProgress { task, pct });
                    }
                }
            }
            BarDrag::Link { from } => {
                if let Some(sg) = geom.get(&from) {
                    bp.line_segment([pos2(sg.x1, sg.y), pp], Stroke::new(1.5, theme::pal().ACCENT));
                    // Not over a window or notice covering the chart.
                    let target = row_at(pp.y)
                        .filter(|_| !crate::widgets::covered(ui, pp))
                        .and_then(|r| super::task_at(p, input.rows, r))
                        .map(|t| t.id)
                        .filter(|id| *id != from);
                    let msg = match target {
                        Some(to) => format!(
                            "Link: {} – {}",
                            p.task(from).map(|t| t.name.as_str()).unwrap_or(""),
                            p.task(to).map(|t| t.name.as_str()).unwrap_or("")
                        ),
                        None => "Drop on another task to link".into(),
                    };
                    tooltip_at(ui, pp, &msg);
                    if resp.drag_stopped() {
                        g.drag = None;
                        if let Some(to) = target {
                            actions.push(ChartAction::Link { from, to });
                        }
                    }
                }
            }
        }
        if resp.drag_stopped() {
            g.drag = None;
        }
    } else if let Some((tid, _)) = hovered {
        // Tooltip with task details.
        if multi
            && let Some(t) = p.task(tid)
            && let Some(pp) = pointer
        {
            // The bars here are baselines: list the ones shown, not the current schedule.
            let mut text = t.name.clone();
            for &n in &multi_slots {
                let name = plancraft_core::baseline::PlanSlot::Baseline(n).name();
                match t.baseline_in(n) {
                    Some(b) => {
                        text += &format!("\n{name}: {} – {}", format::date(Some(b.start)), format::date(Some(b.finish)));
                    }
                    None => text += &format!("\n{name}: NA"),
                }
            }
            tooltip_at(ui, pp + vec2(12.0, 12.0), &text);
        } else if let Some(t) = p.task(tid)
            && let Some(pp) = pointer
        {
            let mut text = format!(
                "{}\nStart:  {}\nFinish: {}\nDuration: {}",
                t.name,
                format::date_long(t.sched.start),
                format::date_long(t.sched.finish),
                p.format_task_duration(t)
            );
            if t.sched.percent_complete > 0.0 {
                text += &format!("\nComplete: {}", format::percent(t.sched.percent_complete));
            }
            let res = p.format_resource_names(t.id);
            if !res.is_empty() {
                text += &format!("\nResources: {res}");
            }
            if let Some(b) = &t.buffer {
                text += &format!("\n{}", crate::columns::buffer_text(p, t, b));
            } else if t.sched.critical && p.ccpm.is_some() {
                text += "\nOn the critical chain";
            } else if t.sched.critical {
                text += "\nOn the critical path";
            }
            if t.is_milestone() && !t.deliverable.is_empty() {
                text += &format!("\nDeliverable: {}", t.deliverable);
            }
            tooltip_at(ui, pp + vec2(12.0, 12.0), &text);
        }
    }

    if resp.clicked() && g.split_mode {
        // Split Task is one click: split the bar under the pointer, or do nothing elsewhere.
        g.split_mode = false;
        if let (Some((tid, "split")), Some(pp)) = (hovered, resp.interact_pointer_pos()) {
            actions.push(ChartAction::Split { task: tid, at: g.time_at(chart_left, pp.x) });
        }
    } else if resp.clicked() {
        if let Some((tid, _)) = hovered {
            let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
            actions.push(ChartAction::Select { task: tid, shift, ctrl });
        } else if let Some(pp) = resp.interact_pointer_pos() {
            let r = ((pp.y - body.top() + *scroll_y) / rh).floor();
            if r >= 0.0
                && let Some(t) = super::task_at(p, input.rows, r as usize)
            {
                actions.push(ChartAction::Select { task: t.id, shift: false, ctrl: false });
            }
        }
    }
    if resp.double_clicked()
        && let Some((tid, _)) = hovered
    {
        actions.push(ChartAction::Open(tid));
    }
    if resp.secondary_clicked()
        && let Some((tid, _)) = hovered
    {
        actions.push(ChartAction::Select { task: tid, shift: false, ctrl: false });
    }
    resp.context_menu(|ui| {
        crate::commands::task_context_menu(ui, &mut |c| actions.push(ChartAction::Command(c)));
    });

    // ---- Scrollbars ----
    let vs = Rect::from_min_max(pos2(rect.right() - 12.0, body.top()), pos2(rect.right(), body.bottom()));
    *scroll_y = scrollbar(ui, ui.id().with("gantt_vs"), vs, true, *scroll_y, content_h + rh, body.height());
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.right() - 12.0, rect.top()), pos2(rect.right(), header.bottom())),
        0.0,
        theme::pal().HEADER_BG,
    );
    let hs = Rect::from_min_max(pos2(body.left(), body.bottom()), pos2(body.right(), rect.bottom()));
    // Horizontal range: project span with margins.
    let span_start = plancraft_core::dates::add_minutes(p.sched.start.unwrap_or(p.start), -30 * 1440);
    let span_end = plancraft_core::dates::add_minutes(p.sched.finish.unwrap_or(p.start).max(now), 60 * 1440);
    let total_px = (span_end.signed_duration_since(span_start).num_minutes() as f32 / 1440.0 * g.px_per_day).max(body.width() + 1.0);
    let cur = (g.left.signed_duration_since(span_start).num_minutes() as f32 / 1440.0 * g.px_per_day).clamp(0.0, total_px - body.width());
    let new = scrollbar(ui, ui.id().with("gantt_hs"), hs, false, cur, total_px, body.width());
    if (new - cur).abs() > 0.5 {
        g.left = plancraft_core::dates::add_minutes(span_start, (new / g.px_per_day * 1440.0) as i64);
    }
    painter.rect_filled(Rect::from_min_max(pos2(rect.right() - 12.0, body.bottom()), rect.max), 0.0, theme::pal().PANEL_BG);
    painter.vline(rect.left() + 0.5, rect.y_range(), Stroke::new(1.0, theme::pal().GRID_LINE_STRONG));

    actions
}

fn dashed_vline(p: &Painter, x: f32, y0: f32, y1: f32, color: Color32) {
    let mut y = y0;
    while y < y1 {
        p.line_segment([pos2(x, y), pos2(x, (y + 5.0).min(y1))], Stroke::new(1.5, color));
        y += 9.0;
    }
}

fn tooltip_at(ui: &Ui, pos: Pos2, text: &str) {
    egui::Area::new(ui.id().with("gantt_tip")).order(egui::Order::Tooltip).fixed_pos(pos + vec2(14.0, 14.0)).interactable(false).show(
        ui.ctx(),
        |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(egui::RichText::new(text).size(12.0));
            });
        },
    );
}
