//! The Critical Chain report as print items: where the plan stands (the critical chain, the
//! focused and committed finish), each buffer's status, the fever chart and the finish date odds,
//! as the app's Critical Chain window shows them, in print colours. Lay it out on pages with
//! [`super::layout_canvas`].

use crate::ccpm::{self, BufferKind, BufferPoint, BufferStatus, Zone};
use crate::dates;
use crate::dates::prelude::*;
use crate::ids::TaskId;
use crate::model::Project;
use crate::montecarlo::{self, Simulation, Spread};

use super::layout::{Frame, MAX_PAGES, Palette, scale_item};
use super::network::line_text;
use super::{Document, Item, PageSetup, Pt, Rect, Rgb, Stroke, font, pt};

/// Room between the header band and the report, and between the report and the footer.
const GAP: f32 = 4.0;

/// Width of the report, in points (a portrait Letter or A4 page between its margins).
pub const WIDTH: f32 = 540.0;
const TITLE: f32 = 15.0;
const HEAD: f32 = 11.0;
const TEXT: f32 = 9.0;
const SMALL: f32 = 7.5;
const LINE: f32 = 14.0;
const LABEL_W: f32 = 120.0;
/// The odds' labels name a date too.
const ODDS_LABEL_W: f32 = 180.0;
/// Room above a section heading.
const SECTION_GAP: f32 = 14.0;
/// The plots: left margin for their axis labels, size.
const PLOT_X: f32 = 40.0;
const PLOT_W: f32 = 380.0;
const FEVER_H: f32 = 190.0;
const ODDS_H: f32 = 120.0;

/// The dates a finish date simulation gives odds for: the committed and focused finish in
/// Critical Chain mode, else the planned finish (as the plan has them now).
pub fn odds_marks(p: &Project, sim: &Simulation) -> Vec<(&'static str, Date)> {
    let mut marks = Vec::new();
    match ccpm::report(p) {
        Some(r) => {
            if let Some(c) = r.committed_finish {
                marks.push(("Committed finish", c.date()));
            }
            if let Some(f) = r.focused_finish {
                marks.push(("Focused finish", f.date()));
            }
        }
        None => {
            if let Some(f) = sim.planned_finish {
                marks.push(("Planned finish", f.date()));
            }
        }
    }
    marks
}

/// The plan's finish date simulation for the report (the same runs and seed as the app's
/// Critical Chain window), or none when no task has a range or it cannot run.
pub fn simulation(p: &Project) -> Option<Simulation> {
    if has_ranges(p) { montecarlo::simulate(p, &montecarlo::SimSettings::default()).ok() } else { None }
}

/// Whether some task has a range a finish date simulation draws from.
pub fn has_ranges(p: &Project) -> bool {
    p.tasks.iter().any(|t| montecarlo::spread(t) != Spread::Fixed)
}

fn day(d: Date) -> String {
    d.format("%a %m/%d/%y").to_string()
}

fn short(n: &str, max: usize) -> String {
    if n.chars().count() > max { format!("{}…", n.chars().take(max.saturating_sub(1)).collect::<String>()) } else { n.to_string() }
}

/// "12 tasks: Design … Launch" (names of the first and last, shortened).
fn chain_text(p: &Project, ids: &[TaskId]) -> String {
    let name = |id: Option<&TaskId>| short(&id.and_then(|id| p.task(*id)).map_or_else(|| "?".to_string(), |t| t.name.clone()), 40);
    match ids.len() {
        0 => "none".into(),
        1 => format!("1 task: {}", name(ids.first())),
        n => format!("{n} tasks: {} … {}", name(ids.first()), name(ids.last())),
    }
}

/// The phase buffers running past the start of the task held by a date after them ("2 buffers:
/// Phase buffer (Task 2.1.1) … Phase buffer (Task 2.3.1)").
pub fn overlap_text(p: &Project, ids: &[TaskId]) -> String {
    // "Phase buffer (Design review)": the kind and the task it protects, as named now.
    let name = |id: Option<&TaskId>| {
        let b = id.and_then(|id| p.task(*id)).and_then(|t| t.buffer.as_ref());
        match (b, b.and_then(|b| b.protects).and_then(|id| p.task(id))) {
            (Some(b), Some(t)) => format!("{} ({})", b.kind.label(), short(&t.name, 30)),
            (Some(b), None) => b.kind.label().to_string(),
            (None, _) => "?".to_string(),
        }
    };
    match ids.len() {
        0 => "none".into(),
        1 => format!("1 buffer: {}", name(ids.first())),
        n => format!("{n} buffers: {} … {}", name(ids.first()), name(ids.last())),
    }
}

/// A buffer's name: its kind, and what it protects.
fn buffer_name(p: &Project, s: &BufferStatus) -> String {
    match (s.kind, s.protects.and_then(|id| p.task(id))) {
        (BufferKind::Project, _) | (_, None) => s.kind.label().to_string(),
        (_, Some(t)) => format!("{} ({})", s.kind.label(), short(&t.name, 30)),
    }
}

fn zone_color(z: Zone, pal: &Palette) -> Rgb {
    match z {
        Zone::Green => pal.ok,
        Zone::Yellow => pal.warn,
        Zone::Red => pal.error,
    }
}

/// `c` lightened towards white, keeping `share` of it (the zones' pale bands on paper).
fn tint(c: Rgb, share: f32) -> Rgb {
    let mix = |v: u8| (255.0 - (255.0 - f32::from(v)) * share).round().clamp(0.0, 255.0) as u8;
    Rgb(mix(c.0), mix(c.1), mix(c.2))
}

fn text(out: &mut Vec<Item>, at: Pt, size: f32, color: Rgb, bold: bool, s: impl Into<String>) {
    let s = s.into();
    if !s.is_empty() {
        out.push(Item::Text { at, size, color, bold, text: s });
    }
}

/// Text ending at `x` (its baseline at `y`).
fn right_text(out: &mut Vec<Item>, x: f32, y: f32, size: f32, color: Rgb, s: &str) {
    text(out, pt(x - font::width(s, size, false), y), size, color, false, s);
}

/// Text centred on `x` (its baseline at `y`).
fn centre_text(out: &mut Vec<Item>, x: f32, y: f32, size: f32, color: Rgb, bold: bool, s: &str) {
    text(out, pt(x - font::width(s, size, bold) / 2.0, y), size, color, bold, s);
}

/// A filled dot (a polygon close enough to a circle on paper), outlined.
fn dot(out: &mut Vec<Item>, c: Pt, r: f32, fill: Rgb, edge: Option<Rgb>) {
    let points: Vec<Pt> = (0..16)
        .map(|k| {
            let a = k as f32 * std::f32::consts::TAU / 16.0;
            pt(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect();
    if let Some(edge) = edge {
        let mut outline = points.clone();
        if let Some(&first) = outline.first() {
            outline.push(first);
        }
        out.push(Item::Polygon { points, fill });
        out.push(Item::Line { points: outline, stroke: Stroke::new(0.6, edge) });
    } else {
        out.push(Item::Polygon { points, fill });
    }
}

/// A section heading at `y` (the top of its line). Returns the y below it.
fn heading(out: &mut Vec<Item>, y: f32, s: &str, pal: &Palette) -> f32 {
    line_text(out, 0.0, y, s, HEAD, pal.accent, true, WIDTH);
    let below = y + HEAD + 5.0;
    out.push(Item::Line { points: vec![pt(0.0, below), pt(WIDTH, below)], stroke: Stroke::new(0.5, pal.grid_strong) });
    below + 6.0
}

/// A "label: value" line at `y`. Returns the y below it.
fn field(out: &mut Vec<Item>, y: f32, label: &str, value: &str, color: Rgb, pal: &Palette) -> f32 {
    field_at(out, y, LABEL_W, label, value, color, pal)
}

/// [`field`] with the value at `value_x`.
#[allow(clippy::too_many_arguments)]
fn field_at(out: &mut Vec<Item>, y: f32, value_x: f32, label: &str, value: &str, color: Rgb, pal: &Palette) -> f32 {
    line_text(out, 0.0, y, label, TEXT, pal.text_weak, false, value_x - 6.0);
    line_text(out, value_x, y, value, TEXT, color, false, WIDTH - value_x);
    y + LINE
}

/// A piece of the report that is never split across pages, with its height.
struct Block {
    items: Vec<Item>,
    h: f32,
}

/// A block drawn by `draw` from its top (y = 0); `draw` returns the y below it.
fn block(draw: impl FnOnce(&mut Vec<Item>) -> f32) -> Block {
    let mut items = Vec::new();
    let h = draw(&mut items);
    Block { items, h: if h.is_finite() { h.max(0.0) } else { 0.0 } }
}

/// Buffer table rows per block (each block repeats the table's header).
const ROWS_PER_BLOCK: usize = 20;

/// The report, top to bottom, in blocks a page break may come between.
fn blocks(p: &Project, sim: Option<&Simulation>, as_of: Date, pal: &Palette) -> Vec<Block> {
    let mut out = Vec::new();
    let status = ccpm::buffer_status(p);
    let history: &[BufferPoint] = p.ccpm.as_ref().map_or(&[], |c| c.history.as_slice());
    let report = ccpm::report(p);
    out.push(block(|o| {
        line_text(o, 0.0, 0.0, &format!("Critical Chain: {}", p.name), TITLE, pal.text, true, WIDTH);
        let mut y = TITLE + 10.0;
        let Some(r) = &report else {
            line_text(o, 0.0, y, "Critical Chain is off for this plan.", TEXT, pal.text_weak, false, WIDTH);
            return y + LINE;
        };
        y = field(o, y, "Critical chain:", &chain_text(p, &r.critical_chain), pal.text, pal);
        let date = |d: Option<DateTime>| d.map_or_else(|| "NA".to_string(), |d| day(d.date()));
        y = field(o, y, "Focused finish:", &date(r.focused_finish), pal.text, pal);
        let project = r.buffers.iter().find(|b| b.kind == BufferKind::Project);
        let buffer = project.map(|b| format!(" (project buffer {})", p.format_duration(b.size, false))).unwrap_or_default();
        y = field(o, y, "Committed finish:", &format!("{}{buffer}", date(r.committed_finish)), pal.text, pal);
        let feeding: Vec<_> = r.buffers.iter().filter(|b| b.kind == BufferKind::Feeding).collect();
        let shortened = feeding.iter().filter(|b| b.shortened_by > 0).count();
        let mut fed = feeding.len().to_string();
        if shortened > 0 {
            fed += &format!(" ({shortened} shorter than their chains call for: no more room)");
        }
        y = field(o, y, "Feeding buffers:", &fed, pal.text, pal);
        let milestone = r.buffers.iter().filter(|b| b.kind == BufferKind::Milestone).count();
        if milestone > 0 {
            y = field(o, y, "Milestone buffers:", &milestone.to_string(), pal.text, pal);
        }
        let phase = r.buffers.iter().filter(|b| b.kind == BufferKind::Phase).count();
        if phase > 0 {
            y = field(o, y, "Phase buffers:", &phase.to_string(), pal.text, pal);
        }
        if !r.overlaps.is_empty() {
            y = field(o, y, "Into next phase:", &overlap_text(p, &r.overlaps), pal.error, pal);
        }
        if !r.dangling.is_empty() {
            let text = format!("{} (lead to neither the chain nor a buffer)", chain_text(p, &r.dangling));
            y = field(o, y, "Not protected:", &text, pal.error, pal);
        }
        // As the Critical Chain window says it: as of the status date (or today), and when the
        // buffers were last updated.
        let updated = history.iter().map(|h| h.date).filter(|d| *d <= as_of).max();
        let when =
            format!("{} ({})", day(as_of), updated.map_or_else(|| "not updated yet".to_string(), |d| format!("last updated {}", day(d))));
        field(o, y, "Buffer status as of:", &when, pal.text, pal)
    }));
    if report.is_some() && !status.is_empty() {
        for (n, rows) in status.chunks(ROWS_PER_BLOCK).enumerate() {
            let first = n.saturating_mul(ROWS_PER_BLOCK);
            out.push(block(|o| {
                let y = if n == 0 { heading(o, SECTION_GAP, "Buffers", pal) } else { 0.0 };
                buffer_table(o, y, p, rows, first, pal)
            }));
        }
        out.push(block(|o| {
            let y = heading(o, SECTION_GAP, "Fever chart", pal);
            fever_chart(o, y, &status, history, as_of, pal)
        }));
    }
    if let Some(sim) = sim.filter(|s| s.runs > 0 && !s.days.is_empty()) {
        out.push(block(|o| {
            let y = heading(o, SECTION_GAP, "Finish date odds", pal);
            odds(o, y, p, sim, pal)
        }));
    }
    out
}

/// The report's items, top to bottom, and its size in points. `sim`: a finish date simulation of
/// the plan as it is now (none leaves the odds out); `as_of`: the day buffer status stands as of
/// (the status date, or today).
pub fn items(p: &Project, sim: Option<&Simulation>, as_of: Date, pal: &Palette) -> (Vec<Item>, f32, f32) {
    let mut out = Vec::new();
    let mut y = 0.0;
    for b in blocks(p, sim, as_of, pal) {
        for mut item in b.items {
            scale_item(&mut item, 1.0, 0.0, y);
            out.push(item);
        }
        y += b.h;
    }
    (out, WIDTH, f32::max(y, 1.0))
}

/// The report laid out on pages with `setup` (its header, footer, margins and scale): as wide as
/// the page allows (never wider than [`WIDTH`] at 100%), each block whole on a page.
pub fn document(p: &Project, setup: &PageSetup, sim: Option<&Simulation>, as_of: Date, printed: DateTime) -> Document {
    let pal = Palette::default();
    let frame = Frame::new(setup);
    let top = frame.top() + if frame.has_header { GAP } else { 0.0 };
    let body_w = frame.w.max(1.0);
    let body_h = (frame.h - top - frame.bottom() - if frame.has_footer { GAP } else { 0.0 }).max(1.0);
    let blocks = blocks(p, sim, as_of, &pal);
    // As wide as the page, and small enough that every block fits on a page (a large scale on
    // short paper would otherwise cut the tallest at the page's foot).
    let tallest = blocks.iter().map(|b| b.h).fold(1.0f32, f32::max);
    let k = (body_w / WIDTH).min(1.0).min(body_h / tallest);
    let k = if k.is_finite() && k > 0.0 { k } else { 1.0 };
    let (pages, truncated) = paginate(blocks, k, top, body_h, MAX_PAGES);
    let pages = pages.into_iter().map(|items| vec![Item::Clip { rect: Rect::new(0.0, top, body_w, body_h), items }]).collect();
    let out = frame.finish(pages, setup, p, "Critical Chain", printed, &pal);
    Document { title: format!("{} – Critical Chain", p.name), pages: out, truncated }
}

/// Puts the blocks, scaled by `k`, on pages `body_h` high starting at `top`: a block that doesn't
/// fit starts a new page, up to `max_pages` (then the rest is left out, and it says so).
fn paginate(blocks: Vec<Block>, k: f32, top: f32, body_h: f32, max_pages: usize) -> (Vec<Vec<Item>>, bool) {
    let mut pages: Vec<Vec<Item>> = Vec::new();
    let mut page: Vec<Item> = Vec::new();
    let mut y = 0.0f32;
    for b in blocks {
        let h = b.h * k;
        if y > 0.0 && y + h > body_h {
            pages.push(std::mem::take(&mut page));
            y = 0.0;
            if pages.len() >= max_pages {
                return (pages, true);
            }
        }
        for mut item in b.items {
            scale_item(&mut item, k, 0.0, top + y);
            page.push(item);
        }
        y += h;
    }
    if !page.is_empty() {
        pages.push(page);
    }
    (pages, false)
}

/// Each buffer: its number (on the fever chart), name, size, how much of its chain is done and
/// of it is used, and its zone. Returns the y below it.
/// `first`: the number of the first row less one (a table continued from an earlier block).
fn buffer_table(out: &mut Vec<Item>, top: f32, p: &Project, status: &[BufferStatus], first: usize, pal: &Palette) -> f32 {
    // (title, width, right-aligned)
    let cols: [(&str, f32, bool); 6] = [
        ("#", 22.0, true),
        ("Buffer", 178.0, false),
        ("Size", 70.0, true),
        ("Chain done", 62.0, true),
        ("Buffer used", 148.0, true),
        ("Zone", 60.0, false),
    ];
    let row_h = LINE + 2.0;
    let base = |row_top: f32| row_top + (row_h + font::metrics().cap_height * TEXT) / 2.0;
    out.push(Item::Rect { rect: Rect::new(0.0, top, WIDTH, row_h), fill: Some(pal.header_bg), stroke: None });
    let mut x = 0.0;
    for (title, w, right) in cols {
        if right {
            right_text(out, x + w - 4.0, base(top), SMALL, pal.text_weak, title);
        } else {
            text(out, pt(x + 4.0, base(top)), SMALL, pal.text_weak, false, title);
        }
        x += w;
    }
    let mut y = top + row_h;
    for (k, s) in status.iter().enumerate() {
        let size = p.task(s.id).map_or(0, |t| t.duration.max(0));
        let used = format!(
            "{} of {} ({:.0}%)",
            p.format_duration(s.consumed, false),
            p.format_duration(s.planned_size, false),
            finite(s.consumed_pct)
        );
        let cells = [
            first.saturating_add(k).saturating_add(1).to_string(),
            buffer_name(p, s),
            p.format_duration(size, false),
            format!("{:.0}%", finite(s.complete_pct)),
            used,
        ];
        let mut x = 0.0;
        for ((_, w, right), cell) in cols.iter().zip(&cells) {
            let fitted = font::fit(cell, TEXT, false, w - 8.0);
            if *right {
                right_text(out, x + w - 4.0, base(y), TEXT, pal.text, &fitted);
            } else {
                text(out, pt(x + 4.0, base(y)), TEXT, pal.text, false, fitted);
            }
            x += w;
        }
        // The zone as a chip in its colour.
        let label = s.zone.label();
        let chip_w = font::width(label, SMALL, true) + 8.0;
        out.push(Item::Rect { rect: Rect::new(x + 4.0, y + 2.5, chip_w, row_h - 5.0), fill: Some(zone_color(s.zone, pal)), stroke: None });
        text(out, pt(x + 8.0, y + (row_h + font::metrics().cap_height * SMALL) / 2.0), SMALL, pal.white, true, label);
        y += row_h;
        out.push(Item::Line { points: vec![pt(0.0, y), pt(WIDTH, y)], stroke: Stroke::new(0.4, pal.grid) });
    }
    y
}

fn finite(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

/// Buffer used against chain done, in green, yellow and red zones, with each buffer's trail of
/// updates and where it stands now (numbered as in the table). Returns the y below it.
fn fever_chart(out: &mut Vec<Item>, top: f32, status: &[BufferStatus], history: &[BufferPoint], as_of: Date, pal: &Palette) -> f32 {
    let plot = Rect::new(PLOT_X, top + 4.0, PLOT_W, FEVER_H);
    // Up to 100% used, or as far as a buffer has gone past it (to 200%).
    let high =
        status.iter().map(|s| finite(s.consumed_pct)).chain(history.iter().map(|h| finite(h.consumed))).fold(100.0f64, f64::max).min(200.0);
    let at = |done: f64, used: f64| -> Pt {
        let x = plot.x + plot.w * (finite(done).clamp(0.0, 100.0) / 100.0) as f32;
        let y = plot.bottom() - plot.h * (finite(used).clamp(0.0, high) / high) as f32;
        pt(x, y)
    };
    // The zones (the same lines as `Zone::of`): green below the yellow line, yellow up to the red
    // line, red above it.
    let band = |out: &mut Vec<Item>, low: &dyn Fn(f64) -> f64, top_of: &dyn Fn(f64) -> f64, color: Rgb| {
        let mut points: Vec<Pt> = [0.0, 100.0].iter().map(|d| at(*d, low(*d))).collect();
        points.extend([100.0, 0.0].iter().map(|d| at(*d, top_of(*d))));
        out.push(Item::Polygon { points, fill: tint(color, 0.28) });
    };
    band(out, &|_| 0.0, &|d| 15.0 + 0.6 * d, zone_color(Zone::Green, pal));
    band(out, &|d| 15.0 + 0.6 * d, &|d| 30.0 + 0.7 * d, zone_color(Zone::Yellow, pal));
    band(out, &|d| 30.0 + 0.7 * d, &|_| high, zone_color(Zone::Red, pal));
    out.push(Item::Rect { rect: plot, fill: None, stroke: Some(Stroke::new(0.6, pal.grid_strong)) });
    let cap = font::metrics().cap_height * SMALL;
    let mut used = vec![0.0, 50.0, 100.0];
    if high > 150.0 {
        used.push(high);
    }
    for v in used {
        right_text(out, plot.x - 4.0, at(0.0, v).y + cap / 2.0, SMALL, pal.text_weak, &format!("{v:.0}%"));
    }
    for v in [0.0, 50.0, 100.0] {
        centre_text(out, at(v, 0.0).x, plot.bottom() + 4.0 + cap, SMALL, pal.text_weak, false, &format!("{v:.0}%"));
    }
    centre_text(out, plot.x + plot.w / 2.0, plot.bottom() + 8.0 + 2.0 * cap + 2.0, SMALL, pal.text_weak, false, "chain done");
    text(out, pt(plot.x + 4.0, plot.y + 4.0 + cap), SMALL, pal.text_weak, false, "buffer used");
    // Each buffer's number beside its point; buffers at the same point share one label ("1, 2").
    let mut labels: Vec<(Pt, f32, Vec<usize>)> = Vec::new();
    for (k, s) in status.iter().enumerate() {
        let points: Vec<&BufferPoint> = history.iter().filter(|h| h.buffer == s.id).collect();
        let mut trail: Vec<Pt> = points.iter().map(|h| at(h.complete, h.consumed)).collect();
        let now = at(s.complete_pct, s.consumed_pct);
        // Where it is now follows the trail unless an update was recorded for a later day.
        if points.last().is_none_or(|h| h.date <= as_of) {
            trail.push(now);
        }
        if trail.len() > 1 {
            out.push(Item::Line { points: trail.clone(), stroke: Stroke::new(0.8, pal.text_weak) });
        }
        for p in trail.iter().take(points.len()) {
            dot(out, *p, 1.5, pal.text_weak, None);
        }
        let r = if s.kind == BufferKind::Project { 4.0 } else { 3.0 };
        dot(out, now, r, zone_color(s.zone, pal), Some(pal.text));
        let n = k.saturating_add(1);
        match labels.iter_mut().find(|(at, ..)| (at.x - now.x).abs() < 5.0 && (at.y - now.y).abs() < 5.0) {
            Some((_, big, ns)) => {
                *big = big.max(r);
                ns.push(n);
            }
            None => labels.push((now, r, vec![n])),
        }
    }
    for (at, r, ns) in labels {
        let mut label = ns.iter().take(6).map(usize::to_string).collect::<Vec<_>>().join(", ");
        if ns.len() > 6 {
            label += &format!(" … ({} buffers)", ns.len());
        }
        let x = at.x + r + 2.0;
        let fitted = font::fit(&label, SMALL, true, (WIDTH - x).max(0.0));
        text(out, pt(x, at.y - r), SMALL, pal.text, true, fitted);
    }
    // What the zones mean, beside the plot.
    let kx = plot.right() + 14.0;
    let mut ky = plot.y + 6.0;
    for (z, meaning) in [(Zone::Green, "On track"), (Zone::Yellow, "Watch: plan what to do"), (Zone::Red, "Act now")] {
        out.push(Item::Rect { rect: Rect::new(kx, ky, 10.0, 8.0), fill: Some(zone_color(z, pal)), stroke: None });
        line_text(out, kx + 14.0, ky - 0.5, meaning, SMALL, pal.text, false, WIDTH - kx - 14.0);
        ky += 13.0;
    }
    plot.bottom() + 12.0 + 3.0 * cap + 4.0
}

/// The odds of finishing by the dates that matter, the P50/P80/P90 dates, and the finish days of
/// the runs with the share finished by each day. Returns the y below it.
fn odds(out: &mut Vec<Item>, top: f32, p: &Project, sim: &Simulation, pal: &Palette) -> f32 {
    let marks = odds_marks(p, sim);
    let mut y = top;
    for (label, d) in &marks {
        let chance = format!("{:.0}% likely", finite(sim.chance_by(*d)) * 100.0);
        y = field_at(out, y, ODDS_LABEL_W, &format!("{label} {}:", day(*d)), &chance, pal.text, pal);
    }
    for (label, pc) in [("Half the runs finish by:", 50.0), ("8 in 10 finish by:", 80.0), ("9 in 10 finish by:", 90.0)] {
        y = field_at(out, y, ODDS_LABEL_W, label, &sim.percentile(pc).map_or_else(|| "?".to_string(), day), pal.text, pal);
    }
    let (Some(first), Some(last)) = (sim.days.first().map(|(d, _)| *d), sim.days.last().map(|(d, _)| *d)) else { return y };
    // From the earliest finish (or date marked) to the latest, a day either side.
    let from = marks.iter().map(|(_, d)| *d).fold(first, Date::min);
    let to = marks.iter().map(|(_, d)| *d).fold(last, Date::max);
    let from = dates::prev_day(from).unwrap_or(from);
    let to = dates::next_day(to).unwrap_or(to);
    let span = dates::days_between(from, to).max(1) as f32;
    let plot = Rect::new(PLOT_X, y + 8.0, PLOT_W, ODDS_H);
    let x_of = |d: Date| plot.x + plot.w * (dates::days_between(from, d) as f32 / span);
    let most = sim.days.iter().map(|(_, n)| *n).max().unwrap_or(1).max(1) as f32;
    let bar = (plot.w / span * 0.8).clamp(0.6, 10.0);
    for (d, n) in &sim.days {
        let h = plot.h * 0.9 * (*n as f32 / most);
        out.push(Item::Rect {
            rect: Rect::new(x_of(*d) - bar / 2.0, plot.bottom() - h, bar, h),
            fill: Some(tint(pal.accent_mid, 0.6)),
            stroke: None,
        });
    }
    out.push(Item::Rect { rect: plot, fill: None, stroke: Some(Stroke::new(0.6, pal.grid_strong)) });
    // The share finished by each day, 0 to 100% up the plot.
    let mut done = 0u64;
    let mut line = vec![pt(plot.x, plot.bottom())];
    for (d, n) in &sim.days {
        done = done.saturating_add(u64::from(*n));
        line.push(pt(x_of(*d), plot.bottom() - plot.h * (done as f32 / sim.runs.max(1) as f32)));
    }
    line.push(pt(plot.right(), plot.y));
    out.push(Item::Line { points: line, stroke: Stroke::new(1.0, pal.text) });
    let cap = font::metrics().cap_height * SMALL;
    for (v, label) in [(0.0, "0%"), (0.5, "50%"), (1.0, "100%")] {
        right_text(out, plot.x - 4.0, plot.bottom() - plot.h * v + cap / 2.0, SMALL, pal.text_weak, label);
    }
    text(out, pt(plot.x + 4.0, plot.y + 4.0 + cap), SMALL, pal.text_weak, false, "share finished");
    for (i, (label, d)) in marks.iter().enumerate() {
        let x = x_of(*d);
        let color = match (marks.len(), i) {
            (1, _) => pal.accent_mid,
            (_, 0) => pal.ok,
            _ => pal.warn,
        };
        out.push(Item::Line { points: vec![pt(x, plot.y), pt(x, plot.bottom())], stroke: Stroke::new(1.0, color) });
        // Its name halfway down beside the line (to the left near the right edge).
        let name = label.split(' ').next().unwrap_or(label);
        let ty = plot.y + plot.h / 2.0 + 12.0 * i as f32;
        let w = font::width(name, SMALL, true);
        let tx = if x > plot.right() - 60.0 { x - 3.0 - w } else { x + 3.0 };
        out.push(Item::Rect { rect: Rect::new(tx - 1.0, ty - cap - 1.5, w + 2.0, cap + 3.0), fill: Some(pal.white), stroke: None });
        text(out, pt(tx, ty), SMALL, color, true, name);
    }
    text(out, pt(plot.x, plot.bottom() + 4.0 + cap), SMALL, pal.text_weak, false, day(from));
    right_text(out, plot.right(), plot.bottom() + 4.0 + cap, SMALL, pal.text_weak, &day(to));
    let mut y = plot.bottom() + 8.0 + cap + 6.0;
    // Tasks with a range on the path that sets the finish: where a shorter task helps most.
    let leading: Vec<String> = sim
        .critical
        .iter()
        .filter_map(|(id, share)| p.task(*id).filter(|t| montecarlo::spread(t) != Spread::Fixed).map(|t| (t, share)))
        .take(3)
        .map(|(t, share)| format!("{} ({:.0}%)", short(&t.name, 24), finite(*share) * 100.0))
        .collect();
    if !leading.is_empty() {
        line_text(out, 0.0, y, &format!("Most often setting the finish: {}", leading.join(", ")), SMALL, pal.text_weak, false, WIDTH);
        y += LINE - 3.0;
    }
    let tasks = if sim.uncertain == 1 { "1 task".to_string() } else { format!("{} tasks", sim.uncertain) };
    line_text(out, 0.0, y, &format!("{} runs, {tasks} with a range", sim.runs), SMALL, pal.text_weak, false, WIDTH);
    y + LINE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::montecarlo::SimSettings;

    fn texts(items: &[Item]) -> Vec<String> {
        items.iter().filter_map(|i| if let Item::Text { text, .. } = i { Some(text.clone()) } else { None }).collect()
    }

    fn chain_plan() -> Project {
        let mut p = crate::sample::demo_project(crate::dates::ymd(2026, 10, 19).unwrap_or_default());
        p.fill_chain_estimates(50);
        let _ = p.enable_critical_chain(ccpm::CcpmSettings::default());
        p
    }

    #[test]
    fn prints_the_status_every_buffer_the_fever_chart_and_the_odds() {
        let mut p = chain_plan();
        let as_of = crate::dates::ymd(2026, 11, 30).unwrap_or_default();
        assert!(p.track_buffers(as_of).is_ok());
        let sim = montecarlo::simulate(&p, &SimSettings::default()).ok();
        assert!(sim.is_some());
        let pal = Palette::default();
        let (items, w, h) = items(&p, sim.as_ref(), as_of, &pal);
        assert_eq!(w, WIDTH);
        assert!(h > FEVER_H + ODDS_H, "{h}");
        let t = texts(&items);
        for want in ["Critical chain:", "Committed finish:", "Buffers", "Fever chart", "Finish date odds", "Half the runs finish by:"] {
            assert!(t.iter().any(|s| s == want), "{want} in {t:?}");
        }
        let buffers = ccpm::buffer_status(&p);
        assert!(!buffers.is_empty());
        assert!(t.iter().any(|s| s.starts_with("Project buffer")), "{t:?}");
        // One zone chip per buffer.
        for b in &buffers {
            assert!(t.iter().any(|s| s == b.zone.label()), "{t:?}");
        }
        let chips =
            items.iter().filter(|i| matches!(i, Item::Rect { fill: Some(f), .. } if [pal.ok, pal.warn, pal.error].contains(f))).count();
        assert_eq!(chips, buffers.len() + 3, "a chip per buffer, and the key's three swatches");
        assert!(t.iter().any(|s| s.starts_with("Committed finish ") && s.ends_with(':')), "odds for the committed finish");
        // Every item lies inside the report.
        assert!(items.iter().all(|i| inside(i, w, h)));
    }

    fn inside(i: &Item, w: f32, h: f32) -> bool {
        let ok = |p: &Pt| p.x.is_finite() && p.y.is_finite() && p.x >= -1.0 && p.x <= w + 1.0 && p.y >= -1.0 && p.y <= h + 1.0;
        match i {
            Item::Rect { rect, .. } => ok(&pt(rect.x, rect.y)) && ok(&pt(rect.right(), rect.bottom())),
            Item::Line { points, .. } | Item::Polygon { points, .. } => points.iter().all(ok),
            Item::Text { at, .. } => ok(at),
            Item::Clip { items, .. } => items.iter().all(|i| inside(i, w, h)),
        }
    }

    /// The report's pages: no section is cut by a page break (every piece of text lies inside
    /// its page's body), on landscape and portrait paper, and many buffers continue over pages.
    #[test]
    fn pages_break_between_sections_never_through_one() {
        let p = chain_plan();
        let sim = simulation(&p);
        assert!(sim.is_some(), "the demo has ranges");
        let when = crate::dates::ymd(2026, 11, 20).unwrap_or_default();
        let printed = when.and_hms_opt(9, 0, 0).unwrap_or_default();
        for orientation in [super::super::Orientation::Landscape, super::super::Orientation::Portrait] {
            let setup = PageSetup { orientation, ..Default::default() };
            let doc = document(&p, &setup, sim.as_ref(), when, printed);
            assert!(!doc.truncated && !doc.pages.is_empty());
            let mut headings = Vec::new();
            for page in &doc.pages {
                for item in &page.items {
                    let Item::Clip { rect, items } = item else { continue };
                    for i in items {
                        if let Item::Text { at, size, text, .. } = i {
                            let ascent = font::metrics().ascent * size;
                            assert!(at.y - ascent >= rect.y - 0.5 && at.y <= rect.bottom() + 0.5, "{text:?} is cut by the page edge");
                            if ["Buffers", "Fever chart", "Finish date odds"].contains(&text.as_str()) {
                                headings.push(text.clone());
                            }
                        }
                    }
                }
            }
            assert_eq!(headings, ["Buffers", "Fever chart", "Finish date odds"], "{orientation:?}");
        }
    }

    #[test]
    fn many_buffers_continue_over_pages_numbered_on() {
        let p = chain_plan();
        let status = ccpm::buffer_status(&p);
        let many: Vec<BufferStatus> = status.iter().cycle().take(45).cloned().collect();
        let pal = Palette::default();
        let mut out = Vec::new();
        let h = buffer_table(&mut out, 0.0, &p, many.get(40..).unwrap_or_default(), 40, &pal);
        assert!(h > 0.0);
        let t = texts(&out);
        assert!(t.iter().any(|s| s == "41") && t.iter().any(|s| s == "45") && !t.iter().any(|s| s == "1"), "{t:?}");
    }

    /// A plan with many feeding chains: lots of buffers.
    fn many_buffers() -> Project {
        let mut p = Project::new("Many", crate::dates::ymd(2026, 10, 19).unwrap_or_default());
        let mut chain = Vec::new();
        for i in 0..40 {
            let id = p.add_task(format!("Chain {i}"), None);
            let _ = p.set_duration(id, 960, false);
            if let Some(&prev) = chain.last() {
                let _ = p.link(crate::prelude::TaskRef::Local(prev), id, crate::prelude::LinkType::FS, crate::prelude::Lag::None);
            }
            chain.push(id);
        }
        for (i, &join) in chain.iter().enumerate().skip(3) {
            let id = p.add_task(format!("Side {i}"), None);
            let _ = p.set_duration(id, 480, false);
            let _ = p.link(crate::prelude::TaskRef::Local(id), join, crate::prelude::LinkType::FS, crate::prelude::Lag::None);
        }
        p.fill_chain_estimates(50);
        let _ = p.enable_critical_chain(ccpm::CcpmSettings::default());
        p
    }

    /// Regression: on landscape paper at a large scale a 20-row buffer table was taller than the
    /// page and its last rows were cut off without a word; the report now shrinks to fit its
    /// tallest block. And the status line is as of the status date, as the window says it.
    #[test]
    fn every_buffer_row_prints_at_any_scale() {
        let p = many_buffers();
        let n = ccpm::buffer_status(&p).len();
        assert!(n > 25, "{n} buffers");
        let when = crate::dates::ymd(2026, 11, 20).unwrap_or_default();
        for scale_percent in [100, 150, 200, 400] {
            for orientation in [super::super::Orientation::Landscape, super::super::Orientation::Portrait] {
                let setup = PageSetup { orientation, scale_percent, ..Default::default() };
                let doc = document(&p, &setup, None, when, DateTime::default());
                assert!(!doc.truncated);
                let mut numbers = std::collections::HashSet::new();
                let mut status_line = None;
                for page in &doc.pages {
                    for item in &page.items {
                        let Item::Clip { rect, items } = item else { continue };
                        for i in items {
                            if let Item::Text { at, size, text, .. } = i {
                                let ascent = font::metrics().ascent * size;
                                assert!(at.y - ascent >= rect.y - 0.5 && at.y <= rect.bottom() + 0.5, "{text:?} cut at {scale_percent}%");
                                if text.parse::<usize>().is_ok() {
                                    numbers.insert(text.clone());
                                }
                                if text.starts_with(&day(when)) {
                                    status_line = Some(text.clone());
                                }
                            }
                        }
                    }
                }
                for k in 1..=n {
                    assert!(numbers.contains(&k.to_string()), "row {k} is missing at {scale_percent}% {orientation:?}");
                }
                assert_eq!(status_line.as_deref(), Some(format!("{} (not updated yet)", day(when)).as_str()));
            }
        }
    }

    /// Regression: a report needing exactly one page more than the limit dropped its last page
    /// without saying it was cut short.
    #[test]
    fn a_report_past_the_page_limit_says_so() {
        let blocks = |n: usize| {
            (0..n)
                .map(|_| {
                    block(|o| {
                        o.push(Item::Rect { rect: Rect::new(0.0, 0.0, 10.0, 10.0), fill: None, stroke: None });
                        60.0
                    })
                })
                .collect::<Vec<_>>()
        };
        // Two blocks a page: 6 blocks need 3 pages.
        assert_eq!(paginate(blocks(6), 1.0, 0.0, 130.0, 3).0.len(), 3);
        assert!(!paginate(blocks(6), 1.0, 0.0, 130.0, 3).1);
        let (pages, truncated) = paginate(blocks(7), 1.0, 0.0, 130.0, 3);
        assert!(truncated && pages.len() == 3, "7 blocks need a 4th page");
    }

    /// Regression: buffers at the same point on the fever chart (all of them, right after
    /// planning) had their numbers drawn on top of each other.
    #[test]
    fn buffers_at_one_point_share_a_label() {
        let p = chain_plan();
        let one = ccpm::buffer_status(&p).into_iter().next();
        let Some(one) = one else { return };
        let same: Vec<BufferStatus> = (0..3).map(|_| one.clone()).collect();
        let mut out = Vec::new();
        fever_chart(&mut out, 0.0, &same, &[], crate::dates::ymd(2026, 11, 20).unwrap_or_default(), &Palette::default());
        let t = texts(&out);
        assert!(t.iter().any(|s| s == "1, 2, 3"), "{t:?}");
    }

    #[test]
    fn a_plan_with_the_mode_off_and_no_ranges_prints_without_panicking() {
        let p = Project::new("Plan", crate::dates::ymd(2026, 11, 2).unwrap_or_default());
        let (items, w, h) = items(&p, None, crate::dates::ymd(2026, 11, 2).unwrap_or_default(), &Palette::default());
        assert!(w > 0.0 && h > 0.0);
        assert!(texts(&items).iter().any(|s| s.contains("off for this plan")));
        assert!(!has_ranges(&p) && simulation(&p).is_none());
        let doc = document(&p, &PageSetup::default(), None, crate::dates::ymd(2026, 11, 2).unwrap_or_default(), DateTime::default());
        assert_eq!(doc.pages.len(), 1);
    }
}
