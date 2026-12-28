//! A virtualized, spreadsheet-like table with in-place editing.
//!
//! Used by the task sheet next to the Gantt chart, the resource sheet and the
//! usage views.  Rows are painted on demand, so thousands of rows stay fast.
//! Vertical scrolling is exposed through [`GridState::scroll_y`] so a chart
//! next to the grid can stay in sync.

use egui::{Align, Align2, Color32, CursorIcon, EventFilter, FontId, Id, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use plancraft_core::dates::prelude::*;

use crate::theme;

#[derive(Clone, Debug, PartialEq)]
pub enum Editor {
    /// Read-only (double click raises [`GridEvent::Activate`]).
    None,
    Text,
    Choice(Vec<String>),
    /// A date: the text editor, plus a calendar button that opens a picker (issue #79).
    Date,
}

#[derive(Clone, Debug)]
pub struct ColumnDef {
    pub title: String,
    pub width: f32,
    pub align: Align,
    pub editor: Editor,
    /// The view is sorted by this column: `Some(descending)` draws an arrow in the header.
    pub sort: Option<bool>,
}

impl ColumnDef {
    pub fn new(title: impl Into<String>, width: f32) -> Self {
        Self { title: title.into(), width, align: Align::Min, editor: Editor::Text, sort: None }
    }
    pub fn sorted(mut self, descending: Option<bool>) -> Self {
        self.sort = descending;
        self
    }
    pub fn right(mut self) -> Self {
        self.align = Align::Max;
        self
    }
    pub fn center(mut self) -> Self {
        self.align = Align::Center;
        self
    }
    pub fn read_only(mut self) -> Self {
        self.editor = Editor::None;
        self
    }
    pub fn choice(mut self, options: &[&str]) -> Self {
        self.editor = Editor::Choice(options.iter().map(|s| s.to_string()).collect());
        self
    }
    /// A date column: text entry, with a calendar picker beside it.
    pub fn date(mut self) -> Self {
        self.editor = Editor::Date;
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub text: String,
    pub color: Option<Color32>,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub indent: f32,
    /// `Some(expanded)` draws an expand/collapse toggle before the text.
    pub expander: Option<bool>,
    /// Icon glyphs with color and tooltip.
    pub icons: Vec<(String, Color32, String)>,
    pub bg: Option<Color32>,
    pub tooltip: Option<String>,
    /// Value placed in the editor when editing starts (defaults to `text`).
    pub edit_text: Option<String>,
    /// No editor for this cell even in an editable column (a totals row, say): double click
    /// raises [`GridEvent::Activate`] instead.
    pub read_only: bool,
}

impl Cell {
    pub fn text(t: impl Into<String>) -> Self {
        Self { text: t.into(), ..Default::default() }
    }
    pub fn weak(t: impl Into<String>) -> Self {
        Self { text: t.into(), color: Some(theme::pal().TEXT_WEAK), ..Default::default() }
    }
}

/// Where a cell's text of `width` starts: after the padding, indent, expander and icons
/// (`text_left`) when the column is left aligned, ending at the right padding when right
/// aligned, and about the cell's center when centered. Read mode and the editors (the text
/// editor's rect and the choice editor's value) all take their x from here, so the text
/// doesn't move between them (issue 69).
fn text_x(align: Align, text_left: f32, r: Rect, width: f32) -> f32 {
    match align {
        Align::Max => r.right() - 5.0 - width,
        Align::Center => r.center().x - width / 2.0,
        Align::Min => text_left,
    }
}

#[derive(Clone, Debug, Default)]
pub struct Edit {
    pub row: usize,
    pub col: usize,
    pub text: String,
    /// The value the editor opened with. Finishing with the text unchanged commits nothing, so
    /// clicking through a cell never rewrites it (a display-rounded value or a date without its
    /// time would otherwise change the data).
    original: Option<String>,
    started: bool,
    /// The calendar popup, when this is a date cell (issue #79).
    pub picker: super::date_picker::DatePicker,
}

impl Edit {
    /// Whether finishing this edit should report a commit.
    fn changed(&self) -> bool {
        self.original.as_deref().is_none_or(|o| o.trim() != self.text.trim())
    }
}

/// What the cursor's row showed at the end of the last frame: an item (by its key), or a blank
/// row (by how far below the last item it was).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKey {
    Item(u64),
    Blank(usize),
}

#[derive(Clone, Debug, Default)]
pub struct GridState {
    pub scroll_y: f32,
    pub scroll_x: f32,
    pub cursor: Option<(usize, usize)>,
    pub editing: Option<Edit>,
    pub widths: Vec<f32>,
    /// Row that should be scrolled into view on the next frame.
    pub scroll_to: Option<usize>,
    /// The whole row is selected (its row number was clicked), not the cursor's cell.
    pub whole_row: bool,
    /// The cursor's row at the end of the last frame and what it showed. When rows move (an
    /// agent's change, a re-sort), the cursor and an open editor follow it, so typing never lands
    /// on another row's item.
    anchor: Option<(usize, RowKey)>,
    /// The row being dragged by its row number, and its item's key ([`GridConfig::row_key`]): rows
    /// that move during the drag (an agent's or someone else's change) don't change what moves.
    row_drag: Option<(usize, Option<u64>)>,
    /// A range drag on a cell: the row pressed and the row under the pointer (issue #82). The
    /// rows spanned become selected while it lasts.
    range_drag: Option<(usize, usize)>,
    /// Where the rows were drawn last frame (for tests that point at a row).
    pub body: Option<Rect>,
    /// A link clicked in a cell's tooltip (issue #84), taken by the view after the frame.
    pub tooltip_link: Option<String>,
}

impl GridState {
    /// The live range drag, for tests.
    #[cfg(test)]
    pub fn range_drag(&self) -> Option<(usize, usize)> {
        self.range_drag
    }

    pub fn begin_edit(&mut self, row: usize, col: usize, text: String) {
        self.cursor = Some((row, col));
        self.whole_row = false;
        self.anchor = None;
        self.editing = Some(Edit { row, col, original: Some(text.clone()), text, started: false, picker: Default::default() });
    }

    /// Starts editing with typed text that replaces the cell's value (always committed).
    pub fn begin_typed_edit(&mut self, row: usize, col: usize, text: String) {
        self.cursor = Some((row, col));
        self.whole_row = false;
        self.anchor = None;
        self.editing = Some(Edit { row, col, original: None, text, started: false, picker: Default::default() });
    }

    /// A blank row typed into became a new item (`key`), so the rows below it moved by one: the
    /// cursor stays on the new item when it is still on that row, and on its blank row when it
    /// moved down into the blank rows. On an existing item it follows that item as usual.
    pub fn typed_row_added(&mut self, row: usize, key: u64, row_count: usize) {
        match self.cursor {
            Some((r, _)) if r == row => self.anchor = Some((r, RowKey::Item(key))),
            // The new item is counted now: the blank rows start one lower.
            Some((r, _)) if r > row && r >= row_count => {
                self.anchor = Some((r, RowKey::Blank(r.saturating_sub(row_count.saturating_add(1)))));
            }
            _ => {}
        }
    }

    /// Closes the editor without committing and forgets what the cursor was on (another
    /// document is now shown).
    pub fn reset_editing(&mut self) {
        self.editing = None;
        self.anchor = None;
    }

    /// Moves the cursor and an open editor after their row when the rows changed since the last
    /// frame. Returns true when the editor was closed because its item is gone or hidden.
    fn follow_anchor(&mut self, cfg: &GridConfig) -> bool {
        let (Some(key_of), Some((was, key)), Some((row, col))) = (cfg.row_key, self.anchor, self.cursor) else { return false };
        if row != was {
            // Moved on purpose since the last frame.
            return false;
        }
        let total = cfg.row_count.saturating_add(cfg.blank_rows);
        let now = match key {
            RowKey::Item(k) if row < cfg.row_count && key_of(row) == Some(k) => Some(row),
            RowKey::Item(k) => (0..cfg.row_count).find(|&r| key_of(r) == Some(k)),
            RowKey::Blank(off) => Some(cfg.row_count.saturating_add(off)).filter(|r| *r < total),
        };
        match now {
            Some(now) if now == row => false,
            Some(now) => {
                self.cursor = Some((now, col));
                if let Some(e) = self.editing.as_mut().filter(|e| e.row == was) {
                    e.row = now;
                }
                self.scroll_to = Some(now);
                false
            }
            None => {
                self.anchor = None;
                self.editing.take_if(|e| e.row == was).is_some()
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GridEvent {
    /// Row (and optionally column) clicked.
    Select {
        row: usize,
        shift: bool,
        ctrl: bool,
    },
    /// Double click on a read-only cell or the row header.
    Activate {
        row: usize,
        col: Option<usize>,
    },
    Commit {
        row: usize,
        col: usize,
        text: String,
    },
    ToggleExpand(usize),
    ContextMenu {
        row: usize,
        pos: Pos2,
    },
    /// Cursor moved by keyboard to `row`.
    CursorRow {
        row: usize,
        shift: bool,
    },
    InsertKey,
    /// Click on empty space below the last row.
    ClickEmpty {
        row: usize,
    },
    /// A drag over cells: the rows from `from` to `to` (inclusive) become the selection (issue
    /// #82). Raised as the pointer's row changes while the drag lasts, and once at release.
    Range {
        from: usize,
        to: usize,
    },
    /// A range drag was cancelled (Escape): the selection returns to what it was before it
    /// started (issue #82).
    RangeCancelled,
    /// A link in a cell's text (or its tooltip) was clicked (issue #84): the app opens it.
    Link {
        url: String,
    },
    /// Click on a column header.
    HeaderClick {
        col: usize,
    },
    /// Right-click on a column header.
    HeaderMenu {
        col: usize,
        pos: Pos2,
    },
    /// The Delete key: on the cursor's cell (`col`), or on the whole row when its row number was
    /// clicked (`col: None`).
    DeleteKey {
        row: usize,
        col: Option<usize>,
    },
    /// The row being edited was deleted or hidden by someone else, so the edit was dropped.
    EditLost,
    /// Row `from` was dragged by its row number and dropped above row `to` (`to` == the row count:
    /// below the last row). Only with [`GridConfig::row_drag`].
    MoveRows {
        from: usize,
        to: usize,
    },
}

pub struct GridConfig<'a> {
    pub id: Id,
    pub columns: &'a [ColumnDef],
    pub row_count: usize,
    /// Extra empty rows painted (and editable) below the data, like a spreadsheet.
    pub blank_rows: usize,
    pub row_numbers: bool,
    /// Text of each row's number cell (default: the display row, counting from 1).
    pub row_label: Option<&'a dyn Fn(usize) -> String>,
    pub show_vscroll: bool,
    pub header_height: f32,
    pub row_height: f32,
    /// A stable key for the item on each data row (`None` for rows that are not items, like
    /// group headers). With it the cursor and an open editor follow their item when rows move.
    pub row_key: Option<&'a dyn Fn(usize) -> Option<u64>>,
    /// Rows can be dragged by their row number to move them ([`GridEvent::MoveRows`]).
    pub row_drag: bool,
}

pub struct GridOutput {
    pub events: Vec<GridEvent>,
}

pub const ROW_NUM_W: f32 = 34.0;
const HSCROLL_H: f32 = 12.0;
const VSCROLL_W: f32 = 12.0;

/// Paints a scrollbar. Returns the new offset.
pub fn scrollbar(ui: &mut Ui, id: Id, track: Rect, vertical: bool, offset: f32, content: f32, viewport: f32) -> f32 {
    let painter = ui.painter_at(track);
    painter.rect_filled(track, 0.0, theme::pal().PANEL_BG);
    if content <= viewport + 0.5 {
        return 0.0;
    }
    let len = if vertical { track.height() } else { track.width() };
    let thumb_len = (len * viewport / content).max(24.0).min(len);
    let max_off = content - viewport;
    let t = (offset / max_off).clamp(0.0, 1.0);
    let start = t * (len - thumb_len);
    let thumb = if vertical {
        Rect::from_min_size(pos2(track.left() + 2.0, track.top() + start), vec2(track.width() - 4.0, thumb_len))
    } else {
        Rect::from_min_size(pos2(track.left() + start, track.top() + 2.0), vec2(thumb_len, track.height() - 4.0))
    };
    let resp = ui.interact(track, id, Sense::click_and_drag());
    let mut new = offset;
    if resp.dragged() {
        let d = if vertical { resp.drag_delta().y } else { resp.drag_delta().x };
        new += d * max_off / (len - thumb_len).max(1.0);
    } else if resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        let pos = if vertical { p.y - track.top() } else { p.x - track.left() };
        new = ((pos - thumb_len / 2.0) / (len - thumb_len).max(1.0)) * max_off;
    }
    let color = if resp.hovered() || resp.dragged() { theme::pal().GRID_LINE_STRONG } else { theme::pal().SCROLL_THUMB };
    painter.rect_filled(thumb, 4.0, color);
    new.clamp(0.0, max_off)
}

/// Shows the grid in `rect`.
pub fn show(
    ui: &mut Ui,
    rect: Rect,
    state: &mut GridState,
    cfg: &GridConfig,
    is_selected: &dyn Fn(usize) -> bool,
    cell: &mut dyn FnMut(usize, usize) -> Cell,
) -> GridOutput {
    let mut events = Vec::new();
    let ncols = cfg.columns.len();
    if state.widths.len() != ncols {
        state.widths = cfg.columns.iter().map(|c| c.width).collect();
    }
    let rn_w = if cfg.row_numbers { ROW_NUM_W } else { 0.0 };
    let total_cols_w: f32 = state.widths.iter().sum();
    let vs_w = if cfg.show_vscroll { VSCROLL_W } else { 0.0 };
    let header = Rect::from_min_size(rect.min, vec2(rect.width() - vs_w, cfg.header_height));
    let body = Rect::from_min_max(pos2(rect.left(), header.bottom()), pos2(rect.right() - vs_w, rect.bottom() - HSCROLL_H));
    let cols_view_w = (body.width() - rn_w).max(0.0);
    state.body = Some(body);
    let total_rows = cfg.row_count + cfg.blank_rows;
    let content_h = total_rows as f32 * cfg.row_height;
    if state.follow_anchor(cfg) {
        events.push(GridEvent::EditLost);
    }

    // Scrolling.
    let body_resp = ui.interact(body, cfg.id.with("body"), Sense::click_and_drag());
    if ui.rect_contains_pointer(body) {
        let (scroll, shift) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers.shift));
        if shift {
            state.scroll_x -= scroll.y + scroll.x;
        } else {
            state.scroll_y -= scroll.y;
            state.scroll_x -= scroll.x;
        }
    }
    if let Some(r) = state.scroll_to.take() {
        let top = r as f32 * cfg.row_height;
        if top < state.scroll_y {
            state.scroll_y = top;
        } else if top + cfg.row_height > state.scroll_y + body.height() {
            state.scroll_y = top + cfg.row_height - body.height();
        }
    }
    state.scroll_y = state.scroll_y.clamp(0.0, (content_h - body.height() + cfg.row_height).max(0.0));
    state.scroll_x = state.scroll_x.clamp(0.0, (total_cols_w - cols_view_w).max(0.0));

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::pal().BG);

    // Column x positions: (left, right) per column.
    let mut spans: Vec<(f32, f32)> = Vec::with_capacity(ncols);
    let mut x = body.left() + rn_w - state.scroll_x;
    for w in &state.widths {
        spans.push((x, x + *w));
        x += *w;
    }

    // ---- Header ----
    painter.rect_filled(header, 0.0, theme::pal().HEADER_BG);
    let hdr_painter = painter.with_clip_rect(Rect::from_min_max(pos2(header.left() + rn_w, header.top()), header.max));
    let font = FontId::proportional(12.5);
    for (c, (def, &(x0, x1))) in cfg.columns.iter().zip(&spans).enumerate() {
        let r = Rect::from_x_y_ranges(x0..=x1, header.y_range());
        hdr_painter.vline(r.right() - 0.5, header.y_range(), Stroke::new(1.0, theme::pal().GRID_LINE));
        let text_pos = match def.align {
            Align::Max => pos2(r.right() - 6.0, r.center().y),
            Align::Center => r.center(),
            Align::Min => pos2(r.left() + 6.0, r.center().y),
        };
        let anchor = match def.align {
            Align::Max => Align2::RIGHT_CENTER,
            Align::Center => Align2::CENTER_CENTER,
            Align::Min => Align2::LEFT_CENTER,
        };
        let hp = hdr_painter.with_clip_rect(r.shrink2(vec2(2.0, 0.0)).intersect(header));
        let text_pos = if def.sort.is_some() && def.align == Align::Max { text_pos - vec2(12.0, 0.0) } else { text_pos };
        hp.text(text_pos, anchor, &def.title, font.clone(), theme::pal().TEXT);
        if let Some(desc) = def.sort {
            // A small triangle (drawn, not a glyph): up for ascending, down for descending.
            let c = pos2(r.right() - 9.0, r.center().y);
            let pts = if desc {
                vec![c + vec2(-4.0, -2.5), c + vec2(4.0, -2.5), c + vec2(0.0, 3.0)]
            } else {
                vec![c + vec2(-4.0, 2.5), c + vec2(4.0, 2.5), c + vec2(0.0, -3.0)]
            };
            hp.add(egui::Shape::convex_polygon(pts, theme::pal().ACCENT_MID, Stroke::NONE));
        }
        // Click to sort, right-click for the column menu (the resize handle below wins at the edge).
        let visible = r.intersect(Rect::from_min_max(pos2(header.left() + rn_w, header.top()), header.max));
        if visible.width() > 4.0 {
            let hr = ui.interact(visible, cfg.id.with(("header", c)), Sense::click());
            if hr.clicked() {
                events.push(GridEvent::HeaderClick { col: c });
            }
            if hr.secondary_clicked() {
                events.push(GridEvent::HeaderMenu { col: c, pos: hr.interact_pointer_pos().unwrap_or(r.left_bottom()) });
            }
        }
        // Resize handle.
        let handle = Rect::from_center_size(pos2(r.right(), header.center().y), vec2(6.0, header.height()));
        if handle.left() > header.left() + rn_w && handle.right() < header.right() + 3.0 {
            let hr = ui.interact(handle, cfg.id.with(("resize", c)), Sense::drag());
            if hr.hovered() || hr.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            if hr.dragged()
                && let Some(w) = state.widths.get_mut(c)
            {
                *w = (*w + hr.drag_delta().x).max(24.0);
            }
        }
    }
    if cfg.row_numbers {
        let r = Rect::from_min_size(header.min, vec2(rn_w, header.height()));
        painter.rect_filled(r, 0.0, theme::pal().HEADER_BG);
        painter.vline(r.right() - 0.5, header.y_range(), Stroke::new(1.0, theme::pal().GRID_LINE_STRONG));
    }
    painter.hline(header.x_range(), header.bottom() - 0.5, Stroke::new(1.0, theme::pal().GRID_LINE_STRONG));

    // ---- Body ----
    let body_painter = painter.with_clip_rect(body);
    let first = (state.scroll_y / cfg.row_height).floor().max(0.0) as usize;
    let visible = (body.height() / cfg.row_height).ceil() as usize + 1;
    let last = (first + visible).min(total_rows);
    // Only where nothing covers the table (a menu, a dialog): tooltips and cursors under one
    // would show through it.
    let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|_| ui.rect_contains_pointer(body));
    let cell_font = FontId::proportional(13.0);
    let mut edit_rect: Option<(Rect, usize, usize, f32)> = None;

    for row in first..last {
        let y = body.top() + row as f32 * cfg.row_height - state.scroll_y;
        let row_rect = Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), cfg.row_height));
        let data_row = row < cfg.row_count;
        let selected = data_row && is_selected(row);
        // The live range of a cell drag (issue #82): filled before the selection's own fill, so
        // the rows it spans look selected as it grows.
        let in_range = state.range_drag.is_some_and(|(from, to)| {
            let (lo, hi) = if from <= to { (from, to) } else { (to, from) };
            row >= lo && row <= hi
        });
        if in_range {
            body_painter.rect_filled(row_rect, 0.0, theme::pal().SELECTION_TINT);
        }
        if selected {
            body_painter.rect_filled(row_rect, 0.0, theme::pal().SELECTION);
        }
        for (c, (def, &(x0, x1))) in cfg.columns.iter().zip(&spans).enumerate() {
            let r = Rect::from_x_y_ranges(x0..=x1, row_rect.y_range());
            if r.right() < body.left() + rn_w || r.left() > body.right() {
                continue;
            }
            let clip = r.intersect(Rect::from_min_max(pos2(body.left() + rn_w, body.top()), body.max));
            let cp = body_painter.with_clip_rect(clip);
            let cursor_here = !state.whole_row && state.cursor == Some((row, c));
            let editing_here = state.editing.as_ref().is_some_and(|e| e.row == row && e.col == c);
            let content = if data_row { cell(row, c) } else { Cell::default() };
            if editing_here {
                // The editor's field: the cell's own background (the text is being replaced).
                cp.rect_filled(r, 0.0, theme::pal().BG);
            } else {
                if let Some(bg) = content.bg {
                    cp.rect_filled(r, 0.0, bg);
                }
                if cursor_here {
                    cp.rect_filled(r, 0.0, theme::pal().SELECTION_CELL);
                }
            }
            cp.vline(r.right() - 0.5, r.y_range(), Stroke::new(1.0, theme::pal().GRID_LINE));
            let mut tx = r.left() + 5.0 + content.indent;
            if let Some(expanded) = content.expander {
                let tri_c = pos2(tx + 5.0, r.center().y);
                let pts = if expanded {
                    vec![tri_c + vec2(-4.0, -2.0), tri_c + vec2(4.0, -2.0), tri_c + vec2(0.0, 3.0)]
                } else {
                    vec![tri_c + vec2(-2.0, -4.0), tri_c + vec2(3.0, 0.0), tri_c + vec2(-2.0, 4.0)]
                };
                cp.add(egui::Shape::convex_polygon(pts, theme::pal().TEXT_WEAK, Stroke::NONE));
                let tr = Rect::from_center_size(tri_c, vec2(14.0, 14.0));
                // The expander stays visible under the editor but takes no clicks: collapsing
                // the row would move the edit onto another row.
                if !editing_here && ui.interact(tr.intersect(clip), cfg.id.with(("exp", row)), Sense::click()).clicked() {
                    events.push(GridEvent::ToggleExpand(row));
                }
                tx += 14.0;
            }
            for (glyph, color, tip) in &content.icons {
                let ir = Rect::from_min_size(pos2(tx, r.top()), vec2(16.0, r.height()));
                cp.text(ir.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(12.0), *color);
                if !tip.is_empty() && !editing_here && pointer.is_some_and(|p| ir.intersect(clip).contains(p)) {
                    egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), cfg.id.with(("tip", row, c)), egui::PopupAnchor::Pointer)
                        .show(|ui| {
                            ui.label(tip);
                        });
                }
                tx += 16.0;
            }
            if editing_here {
                // The editor (drawn later, above) takes the place of the text; the expander and
                // icons above stay visible, and the editor's text starts where the text would
                // (issue 69).
                edit_rect = Some((r, row, c, tx));
            } else if !content.text.is_empty() {
                let color = content.color.unwrap_or(theme::pal().TEXT);
                // Right-to-left text (Hebrew, Arabic) shows in display order.
                let galley = cp.layout_no_wrap(plancraft_core::bidi::display(&content.text).into_owned(), cell_font.clone(), color);
                let gx = text_x(def.align, tx, r, galley.size().x);
                let gpos = pos2(gx, r.center().y - galley.size().y / 2.0);
                let width = galley.size().x;
                if content.bold {
                    // Faux bold: the bundled UI font has no bold face.
                    cp.galley(gpos + vec2(0.55, 0.0), galley.clone(), color);
                }
                cp.galley(gpos, galley, color);
                if content.italic || content.strike {
                    cp.hline(gx..=gx + width, r.center().y, Stroke::new(1.0, color));
                }
            }
            // A Choice cell (issue 70.5) shows a small dropdown triangle at its right edge, so a
            // double click to pick a value doesn't come as a surprise. Drawn, not a glyph, like
            // the header's sort arrows. Only on a data row, and not while the cell edits: the
            // editor draws its own.
            if matches!(def.editor, Editor::Choice(_)) && data_row && !editing_here {
                let c = pos2(r.right() - 8.0, r.center().y);
                let pts = vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)];
                let mut fill = theme::pal().TEXT_WEAK;
                if pointer.is_some_and(|p| r.contains(p)) {
                    fill = theme::pal().ACCENT_MID;
                }
                cp.add(egui::Shape::convex_polygon(pts, fill, Stroke::NONE));
            }
            // The editor draws its own accent border over the cell; no cursor stroke or tooltip
            // on top of it.
            if cursor_here && !editing_here {
                cp.rect_stroke(r.shrink(0.5), 0.0, Stroke::new(1.5, theme::pal().ACCENT_MID), StrokeKind::Inside);
            }
            if let Some(t) = &content.tooltip
                && !editing_here
                && pointer.is_some_and(|p| clip.contains(p))
                && !t.is_empty()
            {
                let tid = cfg.id.with(("ctip", row, c));
                let tclone = t.clone();
                egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), tid, egui::PopupAnchor::Pointer).show(|ui| {
                    // Links in the text are clickable here too (issue #84). The tooltip's link
                    // clicks come back through the app by way of the grid's state.
                    let mut clicks = Vec::new();
                    crate::link::painted(ui, &tclone, &mut clicks);
                    if let Some(url) = clicks.into_iter().next() {
                        state.tooltip_link = Some(url);
                    }
                });
            }
        }
        body_painter.hline(row_rect.x_range(), row_rect.bottom() - 0.5, Stroke::new(1.0, theme::pal().GRID_LINE));
        if cfg.row_numbers {
            let rr = Rect::from_min_size(row_rect.min, vec2(rn_w, cfg.row_height));
            body_painter.rect_filled(rr, 0.0, if selected { theme::pal().ACCENT_LIGHT } else { theme::pal().HEADER_BG });
            body_painter.vline(rr.right() - 0.5, rr.y_range(), Stroke::new(1.0, theme::pal().GRID_LINE_STRONG));
            body_painter.hline(rr.x_range(), rr.bottom() - 0.5, Stroke::new(1.0, theme::pal().GRID_LINE));
            if data_row {
                body_painter.text(
                    pos2(rr.right() - 6.0, rr.center().y),
                    Align2::RIGHT_CENTER,
                    cfg.row_label.map_or_else(|| (row + 1).to_string(), |f| f(row)),
                    FontId::proportional(11.5),
                    theme::pal().TEXT_WEAK,
                );
            }
        }
    }

    // ---- Mouse ----
    let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
    let hit = |p: Pos2, scroll_y: f32| -> Option<(usize, Option<usize>)> {
        if !body.contains(p) {
            return None;
        }
        let row = ((p.y - body.top() + scroll_y) / cfg.row_height).floor() as usize;
        let col = spans.iter().position(|&(x0, x1)| p.x >= x0 && p.x < x1 && p.x >= body.left() + rn_w);
        Some((row, col))
    };
    if body_resp.clicked() || body_resp.double_clicked() || body_resp.secondary_clicked() {
        body_resp.request_focus();
    }
    if let Some(p) = body_resp.interact_pointer_pos()
        && let Some((row, col)) = hit(p, state.scroll_y)
    {
        if body_resp.clicked() {
            if row >= cfg.row_count {
                state.cursor = col.map(|c| (row, c));
                state.whole_row = false;
                events.push(GridEvent::ClickEmpty { row });
            } else {
                match col {
                    Some(c) => {
                        state.cursor = Some((row, c));
                        state.whole_row = false;
                    }
                    None => {
                        // The row number: the whole row.
                        state.cursor = Some((row, state.cursor.map_or(0, |(_, c)| c)));
                        state.whole_row = true;
                    }
                }
                // Clicking another cell commits the current edit (handled below via focus loss).
                events.push(GridEvent::Select { row, shift, ctrl });
            }
        }
        if body_resp.double_clicked() {
            match col {
                Some(c) if cfg.columns.get(c).is_some_and(|d| d.editor != Editor::None) && row < total_rows => {
                    if row < cfg.row_count {
                        let ce = cell(row, c);
                        if ce.read_only {
                            events.push(GridEvent::Activate { row, col });
                        } else {
                            state.begin_edit(row, c, ce.edit_text.unwrap_or(ce.text));
                        }
                    } else {
                        state.begin_edit(row, c, String::new());
                    }
                }
                _ if row < cfg.row_count => events.push(GridEvent::Activate { row, col }),
                _ => {}
            }
        }
        if body_resp.secondary_clicked() && row < cfg.row_count {
            if !is_selected(row) {
                events.push(GridEvent::Select { row, shift: false, ctrl: false });
            }
            match col {
                Some(c) => {
                    state.cursor = Some((row, c));
                    state.whole_row = false;
                }
                None => {
                    state.cursor = Some((row, state.cursor.map_or(0, |(_, c)| c)));
                    state.whole_row = true;
                }
            }
            events.push(GridEvent::ContextMenu { row, pos: p });
        }
    }

    // ---- Dragging rows by their number ----
    let on_numbers = |p: Pos2| cfg.row_drag && cfg.row_numbers && body.contains(p) && p.x < body.left() + rn_w;
    if cfg.row_drag && pointer.is_some_and(on_numbers) && state.row_drag.is_none() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    let row_under = |p: Pos2, scroll: f32| {
        let r = ((p.y - body.top() + scroll) / cfg.row_height).floor();
        (r.is_finite() && r >= 0.0).then_some(r as usize)
    };
    if body_resp.drag_started()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        && on_numbers(origin)
        && let Some(row) = row_under(origin, state.scroll_y)
        && row < cfg.row_count
        && state.editing.is_none()
    {
        state.row_drag = Some((row, cfg.row_key.and_then(|k| k(row))));
        if !is_selected(row) {
            events.push(GridEvent::Select { row, shift: false, ctrl: false });
        }
    }
    // A row drag ends without a move when Escape is pressed, or when it can no longer end here
    // (released outside the window: no drag stop arrives; a new press while it lasts: the
    // release was lost on the way), as a Gantt bar drag does.
    if state.row_drag.is_some() {
        let (esc, released, pressed) = ui.input(|i| (i.key_pressed(egui::Key::Escape), !i.pointer.any_down(), i.pointer.any_pressed()));
        if esc || pressed || (released && !body_resp.drag_stopped()) {
            state.row_drag = None;
        }
    }
    if let Some((from, key)) = state.row_drag {
        // Not where a window or notice covers the table: a drop there isn't on it.
        let latest = ui.input(|i| i.pointer.latest_pos()).filter(|p| !super::covered(ui, *p));
        // The boundary between rows nearest the pointer: the dragged rows go above that row.
        let drop_at = |p: Pos2, scroll: f32| {
            let b = ((p.y - body.top() + scroll) / cfg.row_height).round();
            if b.is_finite() { (b.max(0.0) as usize).min(cfg.row_count) } else { from }
        };
        if body_resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if let Some(p) = latest {
                // Near the top or bottom edge, scroll to reach rows out of view.
                if p.y < body.top() + cfg.row_height {
                    state.scroll_y = (state.scroll_y - cfg.row_height / 2.0).max(0.0);
                    ui.ctx().request_repaint();
                } else if p.y > body.bottom() - cfg.row_height {
                    state.scroll_y = (state.scroll_y + cfg.row_height / 2.0).min((content_h - body.height() + cfg.row_height).max(0.0));
                    ui.ctx().request_repaint();
                }
                let y = body.top() + drop_at(p, state.scroll_y) as f32 * cfg.row_height - state.scroll_y;
                body_painter.hline(body.x_range(), y, Stroke::new(2.0, theme::pal().ACCENT_MID));
            }
        }
        if !body_resp.dragged() {
            state.row_drag = None;
            // Dropped over the rows only (not over the chart, below the table or outside it).
            if let Some(to) = latest
                .filter(|p| body.x_range().contains(p.x) && p.y >= body.top() - cfg.row_height && p.y <= body.bottom() + cfg.row_height)
                .map(|p| drop_at(p, state.scroll_y))
                // Where the dragged item is now (gone: nothing moves).
                && let Some(from) = match (key, cfg.row_key) {
                    (Some(k), Some(row_key)) => (0..cfg.row_count).find(|&r| row_key(r) == Some(k)),
                    _ => Some(from),
                }
                && to != from
                && to != from.saturating_add(1)
            {
                events.push(GridEvent::MoveRows { from, to });
            }
        }
    }

    // ---- Range drag over cells (issue #82) ----
    // A press on a cell that turns into a drag selects the rows it spans, live. The row-number
    // drag above (move rows) is checked first and exclusively: its press origin is on the row
    // numbers, never on a cell. A press that never moves is a click (egui needs movement for a
    // drag), so double-click editing and single selection are untouched.
    if state.row_drag.is_none()
        && state.editing.is_none()
        && body_resp.drag_started()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        && !on_numbers(origin)
        && let Some((row, _)) = hit(origin, state.scroll_y)
        && row < cfg.row_count
        && !state.whole_row
    {
        state.range_drag = Some((row, row));
    }
    if let Some((from, ref mut to)) = state.range_drag {
        let (mut released, esc) = ui.input(|i| (!i.pointer.any_down(), i.key_pressed(egui::Key::Escape)));
        if body_resp.drag_stopped() {
            released = true;
        }
        if esc {
            // Cancelled: the selection goes back to what it was.
            state.range_drag = None;
            events.push(GridEvent::RangeCancelled);
        } else if released {
            state.range_drag = None;
        } else if let Some(p) = pointer.or_else(|| ui.input(|i| i.pointer.latest_pos())) {
            let row = row_under(p, state.scroll_y).unwrap_or(*to);
            let row = row.min(cfg.row_count.saturating_sub(1));
            // Near the top or bottom edge, scroll to reach rows out of view.
            if p.y < body.top() + cfg.row_height {
                state.scroll_y = (state.scroll_y - cfg.row_height / 2.0).max(0.0);
                ui.ctx().request_repaint();
            } else if p.y > body.bottom() - cfg.row_height {
                state.scroll_y = (state.scroll_y + cfg.row_height / 2.0).min((content_h - body.height() + cfg.row_height).max(0.0));
                ui.ctx().request_repaint();
            }
            if row != *to {
                *to = row;
                events.push(GridEvent::Range { from, to: row });
            }
        }
    }

    // ---- Editing ----
    let mut finished: Option<(bool, Option<(isize, isize)>)> = None; // (commit, move)
    if let Some((r, _, c, tx)) = edit_rect
        && let Some(def) = cfg.columns.get(c)
        && let Some(edit) = state.editing.as_mut()
    {
        let editor = def.editor.clone();
        let clip = Rect::from_min_max(pos2(body.left() + rn_w, body.top()), body.max);
        match editor {
            Editor::Choice(options) => {
                body_painter.rect_filled(r, 0.0, theme::pal().BG);
                body_painter.rect_stroke(r.shrink(0.5), 0.0, Stroke::new(1.5, theme::pal().ACCENT), StrokeKind::Inside);
                // The chosen value sits where read mode paints the cell's text: after the
                // padding, indent, expander and icons, aligned as the column is (issue 69).
                let galley = body_painter.layout_no_wrap(
                    plancraft_core::bidi::display(&edit.text).into_owned(),
                    cell_font.clone(),
                    theme::pal().TEXT,
                );
                let gx = text_x(def.align, tx, r, galley.size().x);
                body_painter.galley(pos2(gx, r.center().y - galley.size().y / 2.0), galley, theme::pal().TEXT);
                let area = egui::Area::new(cfg.id.with("choice"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(pos2(r.left(), r.bottom()))
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_min_width(r.width().max(120.0));
                            // A long list scrolls rather than running off the window.
                            let room = (ui.ctx().content_rect().height() - 24.0).max(80.0);
                            egui::ScrollArea::vertical()
                                .max_height(room)
                                .show(ui, |ui| {
                                    let mut picked = None;
                                    for o in &options {
                                        if ui.selectable_label(*o == edit.text, o).clicked() {
                                            picked = Some(o.clone());
                                        }
                                    }
                                    picked
                                })
                                .inner
                        })
                    });
                if let Some(p) = area.inner.inner {
                    edit.text = p;
                    finished = Some((true, None));
                } else if ui.input(|i| i.key_pressed(Key::Escape))
                    || (edit.started
                        && ui.input(|i| i.pointer.any_pressed())
                        && !super::pointer_on_area(ui.ctx(), &area.response)
                        && !ui.rect_contains_pointer(r))
                {
                    finished = Some((false, None));
                }
                edit.started = true;
            }
            _ => {
                // One editor at a time: its id doesn't change when its row moves, so it keeps the focus.
                let id = cfg.id.with("edit");
                // The editor's text must start and end exactly where read mode paints it: from
                // `tx` (after the cell's padding, indent, expander and icons, which stay visible)
                // to the cell's right padding. The editor fills that rect with no margin of its
                // own, so right and center aligned columns keep their alignment too (issue 69).
                // A narrow column whose indent, expander and icons leave no room for the text:
                // the editor takes the whole cell instead (the expander and icons are covered,
                // as they were before issue 69's fix), rather than an invisible sliver.
                // A date cell keeps a little room at its right edge for the calendar button.
                let is_date = matches!(def.editor, Editor::Date);
                let button_w = if is_date { 20.0 } else { 0.0 };
                let (te_rect, clip_rect) = if tx < r.right() - 5.0 - button_w {
                    (Rect::from_min_max(pos2(tx, r.top()), pos2(r.right() - 5.0 - button_w, r.bottom())), clip)
                } else {
                    (r, clip)
                };
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(te_rect).layout(egui::Layout::left_to_right(Align::Center)));
                // No gap before the editor: the layout's item spacing would shift it right.
                child.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                child.set_clip_rect(clip_rect);
                let te = egui::TextEdit::singleline(&mut edit.text)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .font(cell_font.clone())
                    .desired_width(f32::INFINITY)
                    .horizontal_align(def.align);
                let resp = child.add(te);
                body_painter.rect_stroke(r.shrink(0.5), 0.0, Stroke::new(1.5, theme::pal().ACCENT), StrokeKind::Inside);
                // The calendar button and its popup (issue #79). Picking a day writes the field's
                // text; the ordinary commit path applies it, so undo and limits are untouched.
                let mut picked = false;
                if is_date {
                    let btn = Rect::from_min_max(pos2(r.right() - 20.0, r.top()), r.max);
                    let bresp = ui.allocate_rect(btn, Sense::click());
                    let br = bresp.rect;
                    if ui.is_rect_visible(br) {
                        super::date_picker::calendar_button(ui, br, bresp.hovered());
                    }
                    if bresp.clicked() {
                        let initial = plancraft_core::dates::parse_date(edit.text.trim(), "%Y-%m-%d");
                        edit.picker.open_on(initial);
                    }
                    if let Some(d) = edit.picker.show(ui, br, cfg.id.with("picker")) {
                        edit.text = d.format("%Y-%m-%d").to_string();
                        picked = true;
                    }
                }
                if !edit.started {
                    // A fresh editor (fresh state, so Ctrl+Z can't bring back an earlier cell's text):
                    // the text cursor goes to the end.
                    let len = edit.text.chars().count();
                    let mut st = egui::text_edit::TextEditState::default();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(len))));
                    st.store(ui.ctx(), id);
                    resp.request_focus();
                    edit.started = true;
                } else {
                    let (enter, esc, tab, up, down) = ui.input(|i| {
                        (
                            i.key_pressed(Key::Enter),
                            i.key_pressed(Key::Escape),
                            i.key_pressed(Key::Tab),
                            i.key_pressed(Key::ArrowUp),
                            i.key_pressed(Key::ArrowDown),
                        )
                    });
                    if esc && !edit.picker.open {
                        finished = Some((false, None));
                    } else if picked {
                        finished = Some((true, None));
                    } else if enter && !edit.picker.open {
                        finished = Some((true, Some((1, 0))));
                    } else if tab && !edit.picker.open {
                        finished = Some((true, Some((0, if shift { -1 } else { 1 }))));
                    } else if up && resp.has_focus() && !edit.picker.open {
                        finished = Some((true, Some((-1, 0))));
                    } else if down && resp.has_focus() && !edit.picker.open {
                        finished = Some((true, Some((1, 0))));
                    } else if resp.lost_focus() && !edit.picker.open {
                        finished = Some((true, None));
                    }
                }
            }
        }
    } else if let Some(e) = &state.editing
        && (e.row < first || e.row >= last)
    {
        // Edited row scrolled away: commit.
        finished = Some((true, None));
    }
    if let Some((commit, mv)) = finished
        && let Some(e) = state.editing.take()
    {
        if commit && e.changed() {
            events.push(GridEvent::Commit { row: e.row, col: e.col, text: e.text.trim().to_string() });
        }
        if let Some((dr, dc)) = mv {
            let nr = (e.row as isize).saturating_add(dr).clamp(0, total_rows.saturating_sub(1) as isize) as usize;
            // `saturating_sub`: a grid without columns must not make the range empty (clamp panics).
            let nc = (e.col as isize).saturating_add(dc).clamp(0, ncols.saturating_sub(1) as isize) as usize;
            state.cursor = Some((nr, nc));
            state.scroll_to = Some(nr);
            if dr != 0 && nr < cfg.row_count {
                events.push(GridEvent::CursorRow { row: nr, shift: false });
            }
        }
        body_resp.request_focus();
        // Tab and the arrows stay in the grid rather than moving the focus to another widget.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(body_resp.id, EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false })
        });
    }

    // ---- Keyboard (grid focused, not editing) ----
    // Not in the frame an edit ended: its Enter, Tab or arrow key already moved the cursor.
    if body_resp.has_focus() && state.editing.is_none() && finished.is_none() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(body_resp.id, EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false })
        });
        let (mut dr, mut dc) = (0isize, 0isize);
        let mut typed: Option<String> = None;
        let mut start_edit = false;
        let mut del = false;
        let mut ins = false;
        ui.input(|i| {
            for ev in &i.events {
                match ev {
                    egui::Event::Key { key, pressed: true, modifiers, .. } if !modifiers.alt && !modifiers.command => match key {
                        Key::ArrowUp => dr -= 1,
                        Key::ArrowDown | Key::Enter => dr += 1,
                        Key::ArrowLeft => dc -= 1,
                        Key::Tab if modifiers.shift => dc -= 1,
                        Key::ArrowRight | Key::Tab => dc += 1,
                        Key::F2 => start_edit = true,
                        Key::Delete => del = true,
                        Key::Insert => ins = true,
                        Key::PageDown => dr += (body.height() / cfg.row_height) as isize,
                        Key::PageUp => dr -= (body.height() / cfg.row_height) as isize,
                        _ => {}
                    },
                    egui::Event::Text(t) if !i.modifiers.command && !i.modifiers.alt => typed = Some(typed.take().unwrap_or_default() + t),
                    _ => {}
                }
            }
        });
        let (row, col) = state.cursor.unwrap_or((0, 0));
        if dr != 0 || dc != 0 {
            let nr = (row as isize).saturating_add(dr).clamp(0, total_rows.saturating_sub(1) as isize) as usize;
            let nc = (col as isize).saturating_add(dc).clamp(0, ncols.saturating_sub(1) as isize) as usize;
            state.cursor = Some((nr, nc));
            if dc != 0 {
                state.whole_row = false;
            }
            state.scroll_to = Some(nr);
            if nr != row && nr < cfg.row_count {
                events.push(GridEvent::CursorRow { row: nr, shift });
            }
        }
        if del && let Some((r, c)) = state.cursor.filter(|(r, _)| *r < total_rows) {
            events.push(GridEvent::DeleteKey { row: r, col: (!state.whole_row).then_some(c) });
        }
        if ins {
            events.push(GridEvent::InsertKey);
        }
        // A link clicked inside a cell's tooltip (issue #84): raised once; the view opens it.
        if let Some(url) = state.tooltip_link.take() {
            events.push(GridEvent::Link { url });
        }
        if let Some((r, c)) = state.cursor
            && r < total_rows
            && let Some(def) = cfg.columns.get(c)
            && def.editor != Editor::None
            && (r >= cfg.row_count || !cell(r, c).read_only)
        {
            if let Some(t) = typed.filter(|t| !t.trim().is_empty()) {
                if matches!(def.editor, Editor::Text) {
                    state.begin_typed_edit(r, c, t);
                }
            } else if start_edit {
                let text = if r < cfg.row_count {
                    let ce = cell(r, c);
                    ce.edit_text.unwrap_or(ce.text)
                } else {
                    String::new()
                };
                state.begin_edit(r, c, text);
            }
        }
    }

    // ---- Scrollbars ----
    let hs = Rect::from_min_max(pos2(body.left() + rn_w, body.bottom()), pos2(body.right(), rect.bottom()));
    state.scroll_x = scrollbar(ui, cfg.id.with("hscroll"), hs, false, state.scroll_x, total_cols_w, cols_view_w);
    if cfg.row_numbers {
        painter.rect_filled(
            Rect::from_min_max(pos2(body.left(), body.bottom()), pos2(body.left() + rn_w, rect.bottom())),
            0.0,
            theme::pal().PANEL_BG,
        );
    }
    if cfg.show_vscroll {
        let vs = Rect::from_min_max(pos2(rect.right() - VSCROLL_W, body.top()), pos2(rect.right(), body.bottom()));
        state.scroll_y = scrollbar(ui, cfg.id.with("vscroll"), vs, true, state.scroll_y, content_h + cfg.row_height, body.height());
        painter.rect_filled(
            Rect::from_min_max(pos2(rect.right() - VSCROLL_W, rect.top()), pos2(rect.right(), header.bottom())),
            0.0,
            theme::pal().HEADER_BG,
        );
    }

    state.anchor = match (cfg.row_key, state.cursor) {
        (Some(key_of), Some((r, _))) if r < cfg.row_count => key_of(r).map(|k| (r, RowKey::Item(k))),
        (Some(_), Some((r, _))) => Some((r, RowKey::Blank(r.saturating_sub(cfg.row_count)))),
        _ => None,
    };
    GridOutput { events }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, vec2};
    use egui_kittest::Harness;

    /// A grid of `rows` rows alone in a window; `read_only_row` has no editor in any cell.
    struct TestGrid {
        grid: GridState,
        columns: Vec<ColumnDef>,
        rows: usize,
        read_only_row: Option<usize>,
        events: Vec<GridEvent>,
    }

    fn harness(columns: Vec<ColumnDef>, rows: usize, read_only_row: Option<usize>) -> Harness<'static, TestGrid> {
        let state = TestGrid { grid: GridState::default(), columns, rows, read_only_row, events: Vec::new() };
        let mut h = Harness::builder().with_size(vec2(800.0, 400.0)).build_ui_state(
            |ui, t: &mut TestGrid| {
                let TestGrid { grid, columns, rows, read_only_row, events } = t;
                let cfg = GridConfig {
                    id: Id::new("test_grid"),
                    columns,
                    row_count: *rows,
                    blank_rows: 0,
                    row_numbers: false,
                    row_label: None,
                    show_vscroll: false,
                    header_height: 24.0,
                    row_height: 22.0,
                    row_key: None,
                    row_drag: false,
                };
                let ro = *read_only_row;
                let mut cell = |r: usize, c: usize| Cell { text: format!("{r}:{c}"), read_only: Some(r) == ro, ..Default::default() };
                let out = show(ui, ui.max_rect(), grid, &cfg, &|_| false, &mut cell);
                events.extend(out.events);
            },
            state,
        );
        h.run_steps(2);
        h
    }

    fn focus(h: &mut Harness<'static, TestGrid>, cursor: (usize, usize)) {
        h.state_mut().grid.cursor = Some(cursor);
        h.ctx.memory_mut(|m| m.request_focus(Id::new("test_grid").with("body")));
        h.run_steps(2);
    }

    fn three_columns() -> Vec<ColumnDef> {
        vec![ColumnDef::new("A", 100.0), ColumnDef::new("B", 100.0), ColumnDef::new("C", 100.0)]
    }

    /// Regression: Shift+Tab moved the cursor right, like Tab, when no cell was being edited.
    #[test]
    fn shift_tab_moves_the_cursor_left() {
        let mut h = harness(three_columns(), 3, None);
        focus(&mut h, (1, 1));
        h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
        h.run_steps(2);
        assert_eq!(h.state().grid.cursor, Some((1, 0)));
        h.key_press(Key::Tab);
        h.run_steps(2);
        assert_eq!(h.state().grid.cursor, Some((1, 1)));
    }

    /// Regression: moving the cursor in a grid without columns panicked (`clamp(0, -1)`).
    #[test]
    fn a_grid_without_columns_survives_the_keyboard() {
        let mut h = harness(Vec::new(), 3, None);
        focus(&mut h, (0, 0));
        for key in [Key::ArrowRight, Key::ArrowLeft, Key::Tab, Key::ArrowDown, Key::Enter, Key::F2] {
            h.key_press(key);
            h.run_steps(2);
        }
        h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
        h.run_steps(2);
        assert!(h.state().grid.editing.is_none());
        assert_eq!(h.state().grid.cursor.map(|(r, _)| r), Some(2));
    }

    /// Regression (Timesheet totals): a cell marked read-only in an editable column opened an
    /// editor, and the edit was accepted and then dropped.
    #[test]
    fn a_read_only_cell_opens_no_editor() {
        let mut h = harness(three_columns(), 3, Some(2));
        focus(&mut h, (2, 1));
        h.key_press(Key::F2);
        h.run_steps(2);
        assert!(h.state().grid.editing.is_none(), "F2");
        h.event(egui::Event::Text("5".into()));
        h.run_steps(2);
        assert!(h.state().grid.editing.is_none(), "typing");

        // A double click activates the cell instead.
        let at = pos2(150.0, 24.0 + 2.0 * 22.0 + 11.0);
        h.event(egui::Event::PointerMoved(at));
        // Long enough after the start that egui doesn't count a triple click.
        h.run_steps(60);
        for _ in 0..2 {
            let button =
                |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            h.input_mut().events.extend([button(true), button(false)]);
            h.run_steps(1);
        }
        h.run_steps(1);
        assert!(h.state().grid.editing.is_none(), "double click");
        assert!(h.state().events.contains(&GridEvent::Activate { row: 2, col: Some(1) }), "{:?}", h.state().events);

        // Other rows still edit.
        focus(&mut h, (1, 1));
        h.key_press(Key::F2);
        h.run_steps(2);
        assert_eq!(h.state().grid.editing.as_ref().map(|e| (e.row, e.col)), Some((1, 1)));
    }

    /// Issue 42: a list of choices opened on the bottom row doesn't fit below it, so egui moves
    /// it up; picking an option in the part above the cell chose it instead of closing the list.
    #[test]
    fn a_choice_list_moved_up_to_fit_takes_the_click() {
        let options: Vec<String> = (0..10).map(|k| format!("Option {k}")).collect();
        let refs: Vec<&str> = options.iter().map(String::as_str).collect();
        let columns = vec![ColumnDef::new("A", 100.0), ColumnDef::new("Pick", 140.0).choice(&refs)];
        // 17 rows of 22 under a 24-pixel header fill the 400-pixel window.
        let mut h = harness(columns, 17, None);
        focus(&mut h, (16, 1));
        h.key_press(Key::F2);
        h.run_steps(3);
        assert_eq!(h.state().grid.editing.as_ref().map(|e| (e.row, e.col)), Some((16, 1)));
        use egui_kittest::kittest::Queryable;
        let item = h.get_by_label("Option 0").rect().center();
        assert!(item.y < 24.0 + 16.0 * 22.0, "the list was moved up, above the cell: {item:?}");
        let button =
            |pressed| egui::Event::PointerButton { pos: item, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.event(egui::Event::PointerMoved(item));
        h.run_steps(2);
        h.event(button(true));
        h.run_steps(1);
        h.event(button(false));
        h.run_steps(2);
        assert!(h.state().events.contains(&GridEvent::Commit { row: 16, col: 1, text: "Option 0".into() }), "{:?}", h.state().events);

        // A press in another cell still closes the list, choosing nothing.
        h.state_mut().events.clear();
        focus(&mut h, (16, 1));
        h.key_press(Key::F2);
        h.run_steps(3);
        assert!(h.state().grid.editing.is_some());
        let away = pos2(50.0, 24.0 + 2.0 * 22.0 + 11.0);
        let press =
            |pressed| egui::Event::PointerButton { pos: away, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.event(egui::Event::PointerMoved(away));
        h.run_steps(2);
        h.event(press(true));
        h.run_steps(1);
        h.event(press(false));
        h.run_steps(2);
        assert!(h.state().grid.editing.is_none(), "a press elsewhere closes the list");
        assert!(!h.state().events.iter().any(|e| matches!(e, GridEvent::Commit { .. })), "{:?}", h.state().events);
    }

    /// Review of issue 42's fix: a list of choices taller than the window scrolls, so its last
    /// option can still be picked.
    #[test]
    fn a_long_choice_list_scrolls_to_its_last_option() {
        use egui_kittest::kittest::Queryable;
        let options: Vec<String> = (0..40).map(|k| format!("Choice {k}")).collect();
        let refs: Vec<&str> = options.iter().map(String::as_str).collect();
        let mut h = harness(vec![ColumnDef::new("A", 100.0), ColumnDef::new("Pick", 140.0).choice(&refs)], 5, None);
        focus(&mut h, (0, 1));
        h.key_press(Key::F2);
        h.run_steps(3);
        let first = h.get_by_label("Choice 0").rect();
        h.event(egui::Event::PointerMoved(first.center()));
        h.run_steps(1);
        for _ in 0..20 {
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: vec2(0.0, -10.0),
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
            });
            h.run_steps(1);
        }
        h.run_steps(5);
        let last = h.get_by_label("Choice 39").rect().center();
        assert!(last.y > 0.0 && last.y < 400.0, "the last option scrolled into the window: {last:?}");
        let press =
            |pressed| egui::Event::PointerButton { pos: last, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.event(egui::Event::PointerMoved(last));
        h.run_steps(2);
        h.event(press(true));
        h.run_steps(1);
        h.event(press(false));
        h.run_steps(2);
        assert!(h.state().events.contains(&GridEvent::Commit { row: 0, col: 1, text: "Choice 39".into() }), "{:?}", h.state().events);
    }

    /// Regression (issue 69, found while fixing it): the choice editor's value is placed like
    /// the read-mode text, through the same `text_x`, so a centered or right-aligned choice
    /// column (Mode, Show on Board, flag fields) keeps its alignment while open. Before, the
    /// value was painted at the cell's left edge whatever the column's alignment or inset.
    #[test]
    fn text_x_follows_the_column_alignment() {
        // A cell 100..300 with an indent and an expander: the text starts at 100 + 5 + 20 + 14.
        let r = Rect::from_min_max(pos2(100.0, 10.0), pos2(300.0, 32.0));
        let text_left = 139.0;
        let width = 40.0;
        // Left aligned: at the text's start, after the padding, indent and expander.
        assert_eq!(text_x(Align::Min, text_left, r, width), 139.0);
        // Right aligned: ending at the right padding.
        assert_eq!(text_x(Align::Max, text_left, r, width), 300.0 - 5.0 - width);
        // Centered: about the cell's center.
        assert_eq!(text_x(Align::Center, text_left, r, width), 200.0 - width / 2.0);
    }

    /// Regression (issue 69): the choice editor opens and works on a centered column, where its
    /// value is now centered like the read-mode text.
    #[test]
    fn a_centered_choice_column_edits_and_picks() {
        let mut h = harness(vec![ColumnDef::new("Mode", 120.0).center().choice(&["Auto", "Manual"])], 3, None);
        focus(&mut h, (1, 0));
        h.key_press(Key::F2);
        h.run_steps(3);
        assert_eq!(h.state().grid.editing.as_ref().map(|e| (e.row, e.col)), Some((1, 0)));
        use egui_kittest::kittest::Queryable;
        let item = h.get_by_label("Manual").rect().center();
        let press =
            |pressed| egui::Event::PointerButton { pos: item, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.event(egui::Event::PointerMoved(item));
        h.run_steps(2);
        h.event(press(true));
        h.run_steps(1);
        h.event(press(false));
        h.run_steps(2);
        assert!(h.state().events.contains(&GridEvent::Commit { row: 1, col: 0, text: "Manual".into() }), "{:?}", h.state().events);
    }

    /// Regression (issue 69): the editor's text must start exactly where read mode paints the
    /// cell: the padding, plus the cell's indent, expander and icons. The editor used to ignore
    /// those, so in the Name column (expander + indent) the first character was clipped by the
    /// cell's border in edit mode. The editor's rect is read from the accessibility tree.
    #[test]
    fn edit_mode_text_lines_up_with_read_mode() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::{By, NodeT, Queryable};
        struct T {
            grid: GridState,
            columns: Vec<ColumnDef>,
            events: Vec<GridEvent>,
        }
        let state =
            T { grid: GridState::default(), columns: vec![ColumnDef::new("Name", 200.0), ColumnDef::new("B", 100.0)], events: Vec::new() };
        let mut h = Harness::builder().with_size(vec2(800.0, 400.0)).build_ui_state(
            |ui, t: &mut T| {
                let T { grid, columns, events } = t;
                let cfg = GridConfig {
                    id: Id::new("test_grid"),
                    columns,
                    row_count: 3,
                    blank_rows: 0,
                    row_numbers: false,
                    row_label: None,
                    show_vscroll: false,
                    header_height: 24.0,
                    row_height: 22.0,
                    row_key: None,
                    row_drag: false,
                };
                // A Name-column cell: an expander, an indent of 12 and one icon before the text.
                let mut cell = |r: usize, c: usize| Cell {
                    text: format!("{r}:{c}"),
                    indent: 12.0,
                    expander: Some(true),
                    icons: vec![("i".into(), theme::pal().TEXT_WEAK, String::new())],
                    ..Default::default()
                };
                let out = show(ui, ui.max_rect(), grid, &cfg, &|_| false, &mut cell);
                events.extend(out.events);
            },
            state,
        );
        h.run_steps(2);
        h.state_mut().grid.cursor = Some((1, 0));
        h.ctx.memory_mut(|m| m.request_focus(Id::new("test_grid").with("body")));
        h.run_steps(2);
        h.key_press(Key::F2);
        h.run_steps(3);
        assert!(h.state().grid.editing.is_some());

        // Read mode's text start for this cell (the cell painter): the cell's left edge plus
        // the padding, indent, expander and icon. The grid body's rect comes from the state, so
        // the window margin needn't be hard-coded.
        let cell_left = h.state().grid.body.map_or(0.0, |b| b.left());
        let body_top = h.state().grid.body.map_or(0.0, |b| b.top());
        let tx = cell_left + 5.0 + 12.0 + 14.0 + 16.0;
        // The editor (a TextInput with no margin of its own) starts where its text starts.
        let edit_left = h
            .query_all(By::new())
            .find(|n| n.accesskit_node().role() == Role::TextInput)
            .expect("editor")
            .accesskit_node()
            .bounding_box()
            .expect("editor rect")
            .x0 as f32;
        assert!((edit_left - tx).abs() < 1.0, "edit-mode text left ({edit_left:.2}) differs from read-mode ({tx:.2})");

        // The expander stays visible but takes no clicks while editing (its interact is
        // skipped): a click on it is a click outside the editor, which commits and closes the
        // edit, and the row is not toggled, so the edit never lands on a row that moved.
        let exp_center = pos2(cell_left + 5.0 + 12.0 + 5.0, body_top + 24.0 + 22.0 + 11.0);
        h.event(egui::Event::PointerMoved(exp_center));
        h.run_steps(2);
        let press = |pressed| egui::Event::PointerButton {
            pos: exp_center,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.event(press(true));
        h.run_steps(1);
        h.event(press(false));
        h.run_steps(2);
        assert!(h.state().grid.editing.is_none(), "a click outside the editor closes it");
        assert!(!h.state().events.iter().any(|e| matches!(e, GridEvent::ToggleExpand(_))), "{:?}", h.state().events);
    }

    /// Regression (issue 69 review): a column narrower than its indent, expander and icon
    /// leaves the editor no room; it must still be placed (not panic, not an inverted rect)
    /// and never run past the cell's right edge.
    #[test]
    fn edit_mode_in_a_column_narrower_than_its_inset() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::{By, NodeT, Queryable};
        struct T {
            grid: GridState,
            columns: Vec<ColumnDef>,
        }
        let state = T { grid: GridState::default(), columns: vec![ColumnDef::new("Name", 30.0), ColumnDef::new("B", 100.0)] };
        let mut h = Harness::builder().with_size(vec2(800.0, 400.0)).build_ui_state(
            |ui, t: &mut T| {
                let cfg = GridConfig {
                    id: Id::new("test_grid"),
                    columns: &t.columns,
                    row_count: 3,
                    blank_rows: 0,
                    row_numbers: false,
                    row_label: None,
                    show_vscroll: false,
                    header_height: 24.0,
                    row_height: 22.0,
                    row_key: None,
                    row_drag: false,
                };
                // 5 + 20 indent + 14 expander + 16 icon = 55 of a 30-pixel cell.
                let mut cell = |r: usize, c: usize| Cell {
                    text: format!("{r}:{c}"),
                    indent: 20.0,
                    expander: Some(true),
                    icons: vec![("i".into(), theme::pal().TEXT_WEAK, String::new())],
                    ..Default::default()
                };
                let _ = show(ui, ui.max_rect(), &mut t.grid, &cfg, &|_| false, &mut cell);
            },
            state,
        );
        h.run_steps(2);
        h.state_mut().grid.cursor = Some((1, 0));
        h.ctx.memory_mut(|m| m.request_focus(Id::new("test_grid").with("body")));
        h.run_steps(2);
        h.key_press(Key::F2);
        h.run_steps(3);
        assert!(h.state().grid.editing.is_some());

        let body = h.state().grid.body.expect("the grid was drawn");
        let cell = Rect::from_min_max(pos2(body.left(), body.top() + 24.0 + 22.0), pos2(body.left() + 30.0, body.top() + 24.0 + 44.0));
        let te = h.query_all(By::new()).find(|n| n.accesskit_node().role() == Role::TextInput).expect("editor");
        let rect = te.accesskit_node().bounding_box().expect("editor rect");
        let (x0, x1) = (rect.x0 as f32, rect.x1 as f32);
        // The TextEdit has a minimum width of its own; the editor starts at the cell's left
        // edge (the whole cell is the editor) and what is drawn stays inside the cell.
        assert!((x0 - cell.left()).abs() < 1.0, "editor left {x0:.2} != cell left {:.2}", cell.left());
        assert!(x0 <= x1, "inverted editor rect {x0:.2}..{x1:.2}");
    }

    /// Regression (issue 69, found while fixing it): the editor fills the cell up to its right
    /// padding, so right-aligned and centered columns keep their alignment while editing (the
    /// text used to jump to the left, and then, with an editor that ran to the cell's edge, to
    /// touch the border). The editor's rect is read from the accessibility tree.
    #[test]
    fn edit_mode_keeps_right_alignment() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::{By, NodeT, Queryable};
        let center = ColumnDef::new("Centered", 120.0).center();
        let mut h = harness(vec![ColumnDef::new("Duration", 120.0).right(), center], 3, None);
        for col in [0, 1] {
            focus(&mut h, (1, col));
            h.key_press(Key::F2);
            h.run_steps(3);
            assert!(h.state().grid.editing.is_some(), "column {col}");

            // The editor (a TextInput) spans from the cell's padding to its right padding.
            let body = h.state().grid.body.expect("the grid was drawn");
            let cell = Rect::from_min_max(
                pos2(body.left() + 120.0 * col as f32, body.top() + 24.0 + 22.0),
                pos2(body.left() + 120.0 * (col + 1) as f32, body.top() + 24.0 + 44.0),
            );
            let te = h.query_all(By::new()).find(|n| n.accesskit_node().role() == Role::TextInput).expect("editor");
            let rect = te.accesskit_node().bounding_box().expect("editor rect");
            let (x0, x1) = (rect.x0 as f32, rect.x1 as f32);
            assert!(
                (x0 - (cell.left() + 5.0)).abs() < 1.0,
                "column {col}: editor left {x0:.2} != cell.left + 5 ({:.2})",
                cell.left() + 5.0
            );
            assert!(
                (x1 - (cell.right() - 5.0)).abs() < 1.0,
                "column {col}: editor right {x1:.2} != cell.right - 5 ({:.2})",
                cell.right() - 5.0
            );
            h.key_press(Key::Escape);
            h.run_steps(2);
            assert!(h.state().grid.editing.is_none(), "column {col} closed");
        }
    }
}
