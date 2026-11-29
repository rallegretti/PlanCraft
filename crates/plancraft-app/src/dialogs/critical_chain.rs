//! Critical Chain: turn the mode on or off for a plan, choose how buffers are sized, and see where
//! the plan stands (Project ▸ Critical Chain). The mode is off unless a plan turns it on.

use egui::{Context, RichText};
use plancraft_core::ccpm::{self, BufferKind, BufferMethod, CcpmReport, CcpmSettings};
use plancraft_core::prelude::*;
use plancraft_core::workspace::Document;

use crate::columns::TaskTable;
use crate::edit::EditExt;
use crate::format;
use crate::state::{ToastKind, UiState};
use crate::theme;

pub struct CriticalChain {
    settings: CcpmSettings,
    percent: String,
    min_buffer: String,
    /// Fill in estimates: the focused share of a task's duration, in percent.
    fill_percent: String,
    error: Option<String>,
}

impl CriticalChain {
    pub fn new(p: &Project) -> Self {
        let settings = p.ccpm.as_ref().map(|c| c.settings.clone()).unwrap_or_default();
        let min_buffer = if settings.min_buffer > 0 { p.format_duration(settings.min_buffer, false) } else { String::new() };
        Self { percent: settings.percent.to_string(), min_buffer, settings, fill_percent: "50".into(), error: None }
    }

    /// The settings as typed, or what is wrong with them.
    fn read_settings(&self, p: &Project) -> Result<CcpmSettings, String> {
        let mut s = self.settings.clone();
        if s.method == BufferMethod::Percent {
            s.percent = self
                .percent
                .trim()
                .trim_end_matches('%')
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|v| (1..=ccpm::MAX_PERCENT).contains(v))
                .ok_or(format!("The percentage must be a whole number from 1 to {}.", ccpm::MAX_PERCENT))?;
        }
        let min = self.min_buffer.trim();
        s.min_buffer = if min.is_empty() {
            0
        } else {
            p.parse_duration(min).map(|(m, _)| m).filter(|m| *m >= 0).ok_or(format!("'{min}' is not a duration like 2d or 4h."))?
        };
        Ok(s)
    }

    fn turn_on(&mut self, doc: &mut Document, st: &mut UiState) -> Result<(), String> {
        let settings = self.read_settings(&doc.project)?;
        let was_on = doc.project.ccpm.is_some();
        let label = if was_on { "Work Out Critical Chain Again" } else { "Turn On Critical Chain" };
        let r = doc.edit_msg(label, |p| p.enable_critical_chain(settings).map_err(|e| e.to_string()))?;
        if !was_on && st.table == TaskTable::Entry {
            st.table = TaskTable::CriticalChain;
        }
        st.toast(ToastKind::Success, summary(&doc.project, &r));
        Ok(())
    }

    fn turn_off(doc: &mut Document, st: &mut UiState) -> Result<(), String> {
        doc.edit_msg("Turn Off Critical Chain", |p| p.disable_critical_chain().map_err(|e| e.to_string()))?;
        if st.table == TaskTable::CriticalChain {
            st.table = TaskTable::Entry;
        }
        st.toast(ToastKind::Success, "Critical Chain is off: buffers removed, durations and constraints put back");
        Ok(())
    }

    fn fill(&mut self, doc: &mut Document, st: &mut UiState) -> Result<(), String> {
        let percent = self
            .fill_percent
            .trim()
            .trim_end_matches('%')
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|v| (1..=100).contains(v))
            .ok_or("The focused share must be a whole number from 1 to 100.")?;
        let n = doc.edit_msg("Fill In Estimates", |p| Ok(p.fill_chain_estimates(percent)))?;
        let msg = match n {
            0 => "Every task that can have one already has a focused estimate".to_string(),
            1 => "1 task got estimates".to_string(),
            n => format!("{n} tasks got estimates"),
        };
        st.toast(ToastKind::Info, msg);
        Ok(())
    }

    pub fn show(&mut self, ctx: &Context, doc: &mut Document, st: &mut UiState) -> bool {
        let mut open = true;
        let mut close = false;
        let weak = theme::pal().TEXT_WEAK;
        egui::Window::new("Critical Chain")
            .id(egui::Id::new("critical_chain"))
            .pivot(egui::Align2::CENTER_TOP)
            .default_pos(ctx.content_rect().center_top() + egui::vec2(0.0, 120.0))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                let report = ccpm::report(&doc.project);
                match &report {
                    None => {
                        ui.label(RichText::new("Critical Chain is off for this plan.").strong());
                        ui.label(
                            RichText::new(
                                "Turning it on schedules each task on its focused (aggressive) estimate and pools the safety \
                                 taken out of the tasks into buffers: one after the critical chain, and one where each other \
                                 chain joins it. Turning it off puts the plan back.",
                            )
                            .small()
                            .color(weak),
                        );
                    }
                    Some(r) => status(ui, &doc.project, r),
                }
                ui.add_space(6.0);
                ui.separator();

                // Estimates.
                let (with, of) = estimate_counts(&doc.project);
                ui.label(RichText::new("Estimates").strong());
                ui.label(format!("{with} of {of} tasks have a focused estimate (Focused and Safe columns)."));
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(with < of, |ui| {
                        if ui.button("Fill In the Rest").on_hover_text("Focused: this share of the duration; Safe: the duration").clicked()
                            && let Err(e) = self.fill(doc, st)
                        {
                            self.error = Some(e);
                        }
                    });
                    ui.label("focused =");
                    ui.add(egui::TextEdit::singleline(&mut self.fill_percent).desired_width(36.0));
                    ui.label("% of the duration");
                });
                ui.add_space(4.0);
                ui.separator();

                // Settings.
                ui.label(RichText::new("Buffers").strong());
                ui.radio_value(&mut self.settings.method, BufferMethod::CutAndPaste, "Half the chain's safety (cut and paste)");
                ui.radio_value(&mut self.settings.method, BufferMethod::RootSquareError, "Root square error (smaller for long chains)");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.settings.method, BufferMethod::Percent, "A percentage of the chain:");
                    ui.add_enabled(
                        self.settings.method == BufferMethod::Percent,
                        egui::TextEdit::singleline(&mut self.percent).desired_width(44.0),
                    );
                    ui.label("%");
                });
                ui.checkbox(&mut self.settings.whole_days, "Round buffers up to whole days");
                ui.horizontal(|ui| {
                    ui.label("Smallest buffer:");
                    ui.add(egui::TextEdit::singleline(&mut self.min_buffer).desired_width(60.0).hint_text("none"));
                });
                ui.checkbox(&mut self.settings.milestone_buffers, "A buffer before each milestone on the critical chain");
                ui.checkbox(&mut self.settings.level, "Level resources first (the chain follows who waits for whom)");

                if let Some(e) = &self.error {
                    ui.colored_label(theme::pal().ERROR, e);
                }
                ui.separator();
                let on = report.is_some();
                let row = egui::vec2(ui.available_width(), 24.0);
                ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                    let main = if on { "  Work Out Again  " } else { "  Turn On  " };
                    if ui.add(egui::Button::new(RichText::new(main).color(egui::Color32::WHITE)).fill(theme::pal().ACCENT)).clicked() {
                        self.error = self.turn_on(doc, st).err();
                    }
                    if on && ui.button("Turn Off").clicked() {
                        self.error = Self::turn_off(doc, st).err();
                    }
                });
            });
        open && !close
    }
}

/// How many tasks have a focused estimate, of those that can take one.
fn estimate_counts(p: &Project) -> (usize, usize) {
    let can = p.tasks.iter().filter(|t| {
        t.buffer.is_none() && !t.sched.is_summary && !t.is_milestone() && t.mode == ScheduleMode::Auto && t.actual_start.is_none()
    });
    can.fold((0, 0), |(with, of), t| (with + usize::from(t.focused_duration.is_some()), of + 1))
}

/// Where a plan in the mode stands, as a few lines.
fn status(ui: &mut egui::Ui, p: &Project, r: &CcpmReport) {
    ui.label(RichText::new("Critical Chain is on.").strong());
    egui::Grid::new("ccpm_status").num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
        ui.label("Critical chain:");
        ui.label(chain_text(p, &r.critical_chain));
        ui.end_row();
        ui.label("Focused finish:");
        ui.label(format::date_long(r.focused_finish));
        ui.end_row();
        ui.label("Committed finish:");
        let project = r.buffers.iter().find(|b| b.kind == BufferKind::Project);
        let buffer = project.map(|b| format!(" (project buffer {})", p.format_duration(b.size, false))).unwrap_or_default();
        ui.label(format!("{}{buffer}", format::date_long(r.committed_finish)));
        ui.end_row();
        let feeding: Vec<_> = r.buffers.iter().filter(|b| b.kind == BufferKind::Feeding).collect();
        let short = feeding.iter().filter(|b| b.shortened_by > 0).count();
        ui.label("Feeding buffers:");
        let mut text = feeding.len().to_string();
        if short > 0 {
            text += &format!(" ({short} shorter than their chains call for: no more room)");
        }
        ui.label(text);
        ui.end_row();
        let milestone = r.buffers.iter().filter(|b| b.kind == BufferKind::Milestone).count();
        if milestone > 0 {
            ui.label("Milestone buffers:");
            ui.label(milestone.to_string());
            ui.end_row();
        }
        if !r.dangling.is_empty() {
            ui.label("Not protected:");
            ui.colored_label(theme::pal().WARN, format!("{} (lead to neither the chain nor a buffer)", chain_text(p, &r.dangling)));
            ui.end_row();
        }
    });
}

/// "12 tasks: Design … Launch" (names of the first and last).
fn chain_text(p: &Project, ids: &[TaskId]) -> String {
    let name = |id: Option<&TaskId>| id.and_then(|id| p.task(*id)).map_or_else(|| "?".to_string(), |t| t.name.clone());
    match ids.len() {
        0 => "none".into(),
        1 => format!("1 task: {}", name(ids.first())),
        n => format!("{n} tasks: {} … {}", name(ids.first()), name(ids.last())),
    }
}

/// One line saying what turning it on gave.
fn summary(p: &Project, r: &CcpmReport) -> String {
    let mut msg = format!("Critical Chain: {} on the chain, {} buffers", chain_text(p, &r.critical_chain), r.buffers.len());
    if r.committed_finish.is_some() {
        msg += &format!(", committed finish {}", format::date(r.committed_finish));
    }
    if !r.dangling.is_empty() {
        msg += &format!(". {} not protected", r.dangling.len());
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_settings_are_checked() {
        let p = Project::new("P", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
        let mut w = CriticalChain::new(&p);
        assert_eq!(w.read_settings(&p).unwrap(), CcpmSettings::default());
        w.settings.method = BufferMethod::Percent;
        w.percent = "40 %".into();
        assert_eq!(w.read_settings(&p).unwrap().percent, 40);
        w.percent = "0".into();
        assert!(w.read_settings(&p).is_err());
        w.percent = "50".into();
        w.min_buffer = "2d".into();
        assert_eq!(w.read_settings(&p).unwrap().min_buffer, 960);
        w.min_buffer = "soon".into();
        assert!(w.read_settings(&p).is_err());
    }
}
