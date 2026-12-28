//! A small calendar popup for a date field (issue #79).
//!
//! The text field stays: the picker is an extra button beside it, never a replacement. Picking a
//! day writes the date into the field's own text, so the field's ordinary commit path applies it
//! (ops, undo and limits are untouched). Pure egui drawing, `jiff` civil dates, `theme::pal()`
//! colours; no new dependency.

use egui::{Align, Color32, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use plancraft_core::dates::prelude::*;
use plancraft_core::dates::{add_days, add_months, today, weekday_from_index, weekday_index, weekday_short};

use crate::theme;

/// The state of one field's popup (kept with the field, or in the grid's edit state).
#[derive(Default, Clone, Debug)]
pub struct DatePicker {
    /// Whether the popup is open.
    pub open: bool,
    /// The month shown (its first day).
    month: Option<Date>,
    /// Set once the popup has been open a frame (a click that opened it must not close it).
    started: bool,
}

/// The days a month grid shows: 6 rows of 7, Monday first, with the leading and trailing days of
/// the neighbouring months. Pure, so it is tested without a UI.
pub fn month_days(month: Date) -> Vec<Date> {
    let first = month.with_day(1).unwrap_or(month);
    let lead = weekday_index(first.weekday()) as i64;
    let start = add_days(first, -lead).unwrap_or(first);
    (0..42).filter_map(|i| add_days(start, i)).collect()
}

/// The month a date belongs to (its first day).
pub fn month_of(d: Date) -> Date {
    d.with_day(1).unwrap_or(d)
}

impl DatePicker {
    /// Opens the popup on the month of `initial` (or of today when there is no date yet).
    pub fn open_on(&mut self, initial: Option<Date>) {
        self.month = Some(month_of(initial.unwrap_or_else(today)));
        self.open = true;
        self.started = false;
    }

    /// Draws the popup under `anchor` when open. Returns the day picked, if any (the caller
    /// writes it into its field and closes the popup).
    pub fn show(&mut self, ui: &mut Ui, anchor: Rect, id: egui::Id) -> Option<Date> {
        if !self.open {
            return None;
        }
        let month = self.month.unwrap_or_else(|| month_of(today()));
        let mut picked = None;
        let mut close = false;
        let area =
            egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(pos2(anchor.left(), anchor.bottom() + 2.0)).show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(224.0);
                    // Month header: previous, the month and year (a button back to this month),
                    // next. Drawn triangles, not emoji (the default fonts lack many glyphs).
                    ui.horizontal(|ui| {
                        if arrow_button(ui, false).clicked() {
                            self.month = add_months(month, -1).map(month_of).or(self.month);
                        }
                        let label = month.format("%B %Y").to_string();
                        if ui.add(egui::Button::new(RichText::new(label).strong()).frame(false)).clicked() {
                            self.month = Some(month_of(today()));
                        }
                        if arrow_button(ui, true).clicked() {
                            self.month = add_months(month, 1).map(month_of).or(self.month);
                        }
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Today").clicked() {
                                picked = Some(today());
                            }
                        });
                    });
                    ui.add_space(4.0);
                    // Weekday headings, Monday first (the app's week start).
                    let cell = vec2(30.0, 22.0);
                    egui::Grid::new(id.with("head")).num_columns(7).spacing(vec2(2.0, 2.0)).show(ui, |ui| {
                        for i in 0..7 {
                            ui.label(RichText::new(weekday_short(weekday_from_index(i))).small().color(theme::pal().TEXT_WEAK));
                        }
                        ui.end_row();
                    });
                    let days = month_days(month);
                    egui::Grid::new(id.with("days")).num_columns(7).spacing(vec2(2.0, 2.0)).show(ui, |ui| {
                        for (i, d) in days.iter().enumerate() {
                            let other = d.month() != month.month();
                            let is_today = *d == today();
                            let mut text = RichText::new(format!("{}", d.day()));
                            if other {
                                text = text.color(theme::pal().TEXT_WEAK);
                            }
                            if is_today {
                                text = text.strong().color(theme::pal().ACCENT);
                            }
                            let b = egui::Button::new(text).min_size(cell).frame(false);
                            let day_resp = ui.add(b).on_hover_text(d.format("%Y-%m-%d").to_string());
                            if day_resp.clicked() {
                                picked = Some(*d);
                            }
                            if (i + 1) % 7 == 0 {
                                ui.end_row();
                            }
                        }
                    });
                })
            });
        // Escape or a click outside closes without picking. The click that opened it (this
        // frame's first) must not close it again.
        if self.started {
            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let outside = ui.input(|i| i.pointer.any_pressed())
                && !super::pointer_on_area(ui.ctx(), &area.response)
                && !ui.rect_contains_pointer(anchor);
            // The press that picked a day: egui registers it in the Area that holds the button,
            // so `pointer_on_area` (the pointer's *current* position) already covers it. A press
            // on the day grid itself is not "outside", whichever way egui ordered the checks.
            if esc || outside {
                close = true;
            }
        }
        self.started = true;
        if picked.is_some() || close {
            self.open = false;
        }
        picked
    }
}

/// A small triangular arrow button (drawn, so it exists in every font).
fn arrow_button(ui: &mut Ui, right: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let color = if resp.hovered() { theme::pal().ACCENT } else { theme::pal().TEXT_WEAK };
        if resp.hovered() {
            ui.painter().rect_filled(rect, 3.0, theme::pal().TAB_HOVER);
        }
        let c = rect.center();
        let (a, b) = if right { (c.x - 2.0, c.x + 3.0) } else { (c.x + 2.0, c.x - 3.0) };
        ui.painter().add(egui::Shape::convex_polygon(vec![pos2(a, c.y - 4.0), pos2(b, c.y), pos2(a, c.y + 4.0)], color, Stroke::NONE));
    }
    resp
}

/// A date field with a calendar button: the text edit, then a small button that opens the
/// picker. `text` is the field's own string (edited in place). Returns whether the text changed
/// through the picker (the caller's normal commit path then applies it).
pub fn date_field(ui: &mut Ui, id: egui::Id, text: &mut String, picker: &mut DatePicker, width: f32) -> bool {
    date_field_hinted(ui, id, text, picker, width, "")
}

/// [`date_field`] with the placeholder shown when the field is empty (its old hint text: "NA",
/// "YYYY-MM-DD", …).
pub fn date_field_hinted(ui: &mut Ui, id: egui::Id, text: &mut String, picker: &mut DatePicker, width: f32, hint: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let mut te = egui::TextEdit::singleline(text).desired_width(width);
        if !hint.is_empty() {
            te = te.hint_text(hint);
        }
        ui.add(te);
        let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
        if ui.is_rect_visible(rect) {
            calendar_button(ui, rect, resp.hovered());
        }
        if resp.clicked() {
            let initial = Date::parse_from_str(text.trim(), "%Y-%m-%d").ok();
            picker.open_on(initial);
        }
        if let Some(d) = picker.show(ui, rect, id.with("picker")) {
            *text = d.format("%Y-%m-%d").to_string();
            changed = true;
        }
    });
    changed
}

/// The little calendar glyph on the button (drawn: no emoji dependency).
pub fn calendar_button(ui: &mut Ui, rect: Rect, hovered: bool) {
    let color: Color32 = if hovered { theme::pal().ACCENT } else { theme::pal().TEXT_WEAK };
    if hovered {
        ui.painter().rect_filled(rect, 3.0, theme::pal().TAB_HOVER);
    }
    let r = rect.shrink2(vec2(3.0, 3.0));
    let p = ui.painter();
    p.rect_stroke(r, 2.0, Stroke::new(1.0, color), egui::StrokeKind::Inside);
    p.line_segment([r.left_top() + vec2(0.0, 4.0), r.right_top() + vec2(0.0, 4.0)], Stroke::new(1.0, color));
    for x in [r.left() + 3.0, r.right() - 3.0] {
        p.line_segment([pos2(x, r.top() - 1.0), pos2(x, r.top() + 2.0)], Stroke::new(1.2, color));
    }
    p.circle_filled(r.center() + vec2(0.0, 2.0), 1.2, color);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Date {
        plancraft_core::dates::ymd(y, m, day).unwrap()
    }

    #[test]
    fn a_month_grid_is_six_weeks_starting_on_the_right_day() {
        // October 2026 starts on a Thursday: the grid leads with Monday 28 September.
        let days = month_days(d(2026, 10, 1));
        assert_eq!(days.len(), 42);
        assert_eq!(days[0], d(2026, 9, 28));
        assert_eq!(days[41], d(2026, 11, 8));
        assert_eq!(weekday_index(days[0].weekday()), 0, "Monday first");
        // February 2027 (28 days, starts on a Monday): no leading days.
        let feb = month_days(d(2027, 2, 1));
        assert_eq!(feb[0], d(2027, 2, 1));
        assert_eq!(feb[27], d(2027, 2, 28));
        // Leap February 2028 has a 29th.
        let leap = month_days(d(2028, 2, 1));
        assert!(leap.contains(&d(2028, 2, 29)));
        // A month that starts on a Sunday leads with six days of the previous one.
        let aug = month_days(d(2026, 11, 1));
        assert_eq!(weekday_index(aug[0].weekday()), 0);
        assert_eq!(aug[6], d(2026, 11, 1));
    }

    #[test]
    fn the_picker_opens_on_the_fields_month_or_today() {
        let mut p = DatePicker::default();
        p.open_on(Some(d(2027, 3, 15)));
        assert_eq!(p.month, Some(d(2027, 3, 1)));
        let mut q = DatePicker::default();
        q.open_on(None);
        assert_eq!(q.month, Some(month_of(today())));
    }
}
