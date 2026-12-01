//! Critical Chain: turn the mode on or off for a plan, choose how buffers are sized, and see where
//! the plan stands (Project ▸ Critical Chain). The mode is off unless a plan turns it on.

use egui::{Context, RichText};
use plancraft_core::ccpm::{self, BufferKind, BufferMethod, BufferPoint, BufferStatus, CcpmReport, CcpmSettings, Zone};
use plancraft_core::montecarlo::{self, SimSettings, Simulation, Spread};
use plancraft_core::prelude::*;
use plancraft_core::workspace::Document;

use crate::columns::TaskTable;
use crate::edit::EditExt;
use crate::format;
use crate::state::{ToastKind, UiState};
use crate::theme;

/// A finish date simulation, with the plan's revision it ran on and the dates it gives odds for
/// (as the plan had them then).
#[derive(Clone, Debug)]
struct Odds {
    revision: u64,
    sim: Simulation,
    marks: Vec<(&'static str, Date)>,
}

pub struct CriticalChain {
    settings: CcpmSettings,
    percent: String,
    min_buffer: String,
    /// The plan's settings the form was last filled from (it follows undo, redo and agents).
    synced: CcpmSettings,
    /// Fill in estimates: the focused share of a task's duration, in percent.
    fill_percent: String,
    /// Finish date odds: the last simulation.
    odds: Option<Odds>,
    /// Just simulated: bring the results into view.
    show_odds: bool,
    error: Option<String>,
}

/// The settings a plan has (the defaults while the mode is off).
fn plan_settings(p: &Project) -> CcpmSettings {
    p.ccpm.as_ref().map(|c| c.settings.clone()).unwrap_or_default()
}

impl CriticalChain {
    pub fn new(p: &Project) -> Self {
        let settings = plan_settings(p);
        let mut w = Self {
            percent: String::new(),
            min_buffer: String::new(),
            synced: settings.clone(),
            settings,
            fill_percent: "50".into(),
            odds: None,
            show_odds: false,
            error: None,
        };
        w.load(p);
        w
    }

    /// Fills the form from the plan's settings.
    fn load(&mut self, p: &Project) {
        let s = plan_settings(p);
        self.percent = s.percent.to_string();
        self.min_buffer = if s.min_buffer > 0 { p.format_duration(s.min_buffer, false) } else { String::new() };
        self.synced = s.clone();
        self.settings = s;
    }

    /// Undo, redo or an agent changed the plan's settings: the form follows.
    fn follow(&mut self, p: &Project) {
        if plan_settings(p) != self.synced {
            self.load(p);
        }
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

    /// The focused share typed for Fill In.
    fn fill_share(&self) -> Result<u8, String> {
        self.fill_percent
            .trim()
            .trim_end_matches('%')
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|v| (1..=100).contains(v))
            .ok_or_else(|| "The focused share must be a whole number from 1 to 100.".to_string())
    }

    /// Turns the mode on (filling in estimates first when no task has one), or works the buffers
    /// out again. `active`: the window's plan is the one on screen (its table may switch).
    fn turn_on(&mut self, doc: &mut Document, st: &mut UiState, active: bool) -> Result<(), String> {
        let settings = self.read_settings(&doc.project)?;
        let was_on = doc.project.ccpm.is_some();
        let fill = if estimate_counts(&doc.project).0 == 0 { Some(self.fill_share()?) } else { None };
        let label = if was_on { "Re-plan Critical Chain Buffers" } else { "Turn On Critical Chain" };
        let r = doc.edit_msg(label, |p| {
            if let Some(share) = fill {
                p.fill_chain_estimates(share);
            }
            p.enable_critical_chain(settings).map_err(|e| e.to_string())
        })?;
        self.load(&doc.project);
        if !was_on && active {
            // The chain shows as critical, next to the estimates.
            st.gantt.show_critical = true;
            if st.table == TaskTable::Entry {
                st.table = TaskTable::CriticalChain;
            }
        }
        st.toast(ToastKind::Success, summary(&doc.project, &r));
        Ok(())
    }

    fn turn_off(&mut self, doc: &mut Document, st: &mut UiState, active: bool) -> Result<(), String> {
        doc.edit_msg("Turn Off Critical Chain", |p| p.disable_critical_chain().map_err(|e| e.to_string()))?;
        self.load(&doc.project);
        if active && st.table == TaskTable::CriticalChain {
            st.table = TaskTable::Entry;
        }
        st.toast(ToastKind::Success, "Critical Chain is off: buffers removed, durations and constraints put back");
        Ok(())
    }

    /// Updates the buffers' status as of the status date (today when none is set).
    fn track(doc: &mut Document, st: &mut UiState) -> Result<(), String> {
        let date = as_of(&doc.project);
        let status = doc.edit_msg("Update Buffer Status", |p| p.track_buffers(date).map_err(|e| e.to_string()))?;
        let worst = status.iter().map(|s| s.zone).max_by_key(|z| match z {
            Zone::Green => 0,
            Zone::Yellow => 1,
            Zone::Red => 2,
        });
        let day = format::day(date);
        let (kind, msg) = match worst {
            None => (ToastKind::Info, "This plan has no buffers to track".to_string()),
            Some(Zone::Red) => (ToastKind::Warning, format!("Buffer status as of {day}: a buffer needs action")),
            Some(Zone::Yellow) => (ToastKind::Warning, format!("Buffer status as of {day}: a buffer needs watching")),
            Some(Zone::Green) => (ToastKind::Info, format!("Buffer status as of {day}: on track")),
        };
        st.toast(kind, msg);
        Ok(())
    }

    /// Runs the plan's finish date simulation.
    pub(crate) fn simulate(&mut self, doc: &Document) -> Result<(), String> {
        let sim = montecarlo::simulate(&doc.project, &SimSettings::default()).map_err(|e| e.to_string())?;
        // The dates to give odds for: the committed and focused finish in Critical Chain mode,
        // else the planned finish (as the printed report gives them).
        let marks = plancraft_core::print::chain::odds_marks(&doc.project, &sim);
        self.odds = Some(Odds { revision: doc.revision, sim, marks });
        self.show_odds = true;
        Ok(())
    }

    /// Finish date odds: when the plan is likely to finish, from its tasks' ranges.
    fn odds_section(&mut self, ui: &mut egui::Ui, doc: &Document) {
        let weak = theme::pal().TEXT_WEAK;
        ui.label(RichText::new("Finish date odds").strong());
        let Some(Odds { revision, sim, marks }) = &self.odds else {
            ui.label(
                RichText::new(format!(
                    "Runs the plan {} times, each task taking a duration drawn from its range: between its focused and safe \
                     estimates (even odds and nine in ten), or its three-point estimate.",
                    montecarlo::DEFAULT_RUNS
                ))
                .small()
                .color(weak),
            );
            if ui.button("Simulate").clicked() {
                self.error = self.simulate(doc).err();
            }
            return;
        };
        let stale = *revision != doc.revision;
        let again = stale
            && ui
                .horizontal(|ui| {
                    let clicked = ui.button("Simulate Again").clicked();
                    ui.label(RichText::new("These odds are for the plan before its latest changes.").small().color(theme::pal().WARN));
                    clicked
                })
                .inner;
        let p = &doc.project;
        egui::Grid::new("ccpm_odds").num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
            for (label, day) in marks {
                ui.label(format!("{label} {}:", format::day(*day)));
                ui.label(RichText::new(format!("{:.0}% likely", sim.chance_by(*day) * 100.0)).strong());
                ui.end_row();
            }
            let at = |pc: f64| sim.percentile(pc).map_or_else(|| "?".to_string(), format::day);
            for (label, pc) in [("Half the runs finish by:", 50.0), ("8 in 10 finish by:", 80.0), ("9 in 10 finish by:", 90.0)] {
                ui.label(label);
                ui.label(at(pc));
                ui.end_row();
            }
        });
        odds_chart(ui, sim, marks);
        // Tasks with a range on the path that sets the finish: where a shorter task helps most.
        let top: Vec<String> = sim
            .critical
            .iter()
            .filter_map(|(id, share)| p.task(*id).filter(|t| montecarlo::spread(t) != Spread::Fixed).map(|t| (t, share)))
            .take(3)
            .map(|(t, share)| format!("{} ({:.0}%)", short_name(&t.name), share * 100.0))
            .collect();
        if !top.is_empty() {
            ui.label(RichText::new(format!("Most often setting the finish: {}", top.join(", "))).small().color(weak));
        }
        let tasks = if sim.uncertain == 1 { "1 task".to_string() } else { format!("{} tasks", sim.uncertain) };
        ui.label(RichText::new(format!("{} runs, {tasks} with a range", sim.runs)).small().color(weak));
        if again {
            self.error = self.simulate(doc).err();
        }
    }

    fn fill(&mut self, doc: &mut Document, st: &mut UiState) -> Result<(), String> {
        let share = self.fill_share()?;
        let n = doc.edit_msg("Fill In Estimates", |p| Ok(p.fill_chain_estimates(share)))?;
        let msg = match n {
            0 => "Every task that can have one already has a focused estimate".to_string(),
            1 => "1 task got estimates".to_string(),
            n => format!("{n} tasks got estimates"),
        };
        st.toast(ToastKind::Info, msg);
        Ok(())
    }

    /// `active`: the window's plan is the one on screen.
    pub fn show(&mut self, ctx: &Context, doc: &mut Document, st: &mut UiState, active: bool) -> bool {
        self.follow(&doc.project);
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
                ui.set_max_width(470.0);
                let report = ccpm::report(&doc.project);
                let on = report.is_some();
                // The body scrolls on a short screen; the buttons stay in view.
                let room = (ctx.content_rect().height() - 340.0).max(160.0);
                egui::ScrollArea::vertical().max_height(room).auto_shrink([false, true]).show(ui, |ui| {
                    match &report {
                        None => {
                            ui.label(RichText::new("Critical Chain is off for this plan.").strong());
                            ui.label(
                                "Turning it on plans each task on its focused estimate and pools the padding taken out of the \
                             tasks into buffers: one before the finish, and one where each other chain of tasks joins the \
                             critical chain. Turning it off puts the plan back as it was.",
                            );
                        }
                        Some(r) => status(ui, &doc.project, r),
                    }
                    ui.add_space(6.0);
                    ui.separator();
                    if report.is_some() {
                        let tracked = ccpm::buffer_status(&doc.project);
                        ui.label(RichText::new("Buffer status").strong());
                        status_table(ui, &doc.project, &tracked);
                        let history = doc.project.ccpm.as_ref().map(|c| c.history.as_slice()).unwrap_or_default();
                        fever_chart(ui, &doc.project, &tracked, history);
                        ui.horizontal(|ui| {
                            let date = doc.project.status_date.map_or_else(|| "today".to_string(), format::day);
                            if ui
                                .button("Update Buffer Status")
                                .on_hover_text(format!(
                                    "As of {date}: each buffer gives up what its chain has used, so the dates it protects hold, \
                                 and the status goes on the chart"
                                ))
                                .clicked()
                            {
                                self.error = Self::track(doc, st).err();
                            }
                            ui.label(RichText::new(format!("as of {date}")).small().color(weak));
                        });
                        ui.add_space(4.0);
                        ui.separator();
                    }
                    if has_ranges(&doc.project) {
                        // (Only once the results are drawn: the frame a first simulation runs in
                        // drew only the button, so it scrolls on the next.)
                        let drawn = self.odds.is_some();
                        let shown = ui.scope(|ui| self.odds_section(ui, doc)).response.rect;
                        if drawn && std::mem::take(&mut self.show_odds) {
                            ui.scroll_to_rect(shown, Some(egui::Align::Max));
                        }
                        ui.add_space(4.0);
                        ui.separator();
                    }
                    egui::CollapsingHeader::new("Estimates and buffer settings").default_open(!on).show(ui, |ui| {
                        // Estimates.
                        let (with, of) = estimate_counts(&doc.project);
                        ui.label(RichText::new("Estimates").strong());
                        ui.label(
                            RichText::new(
                                "Focused: the time a task takes with no padding (about even odds). \
                         Safe: with the usual padding. A buffer holds part of the difference.",
                            )
                            .small()
                            .color(weak),
                        );
                        ui.horizontal(|ui| {
                            ui.label(format!("{with} of {of} tasks have a focused estimate."));
                            // The table is offered once the plan uses Critical Chain (it has estimates).
                            let offered = crate::fields::uses_critical_chain(&doc.project);
                            if active
                                && offered
                                && st.table != TaskTable::CriticalChain
                                && ui.link("Show them").on_hover_text("The Critical Chain table: Focused and Safe columns").clicked()
                            {
                                st.table = TaskTable::CriticalChain;
                            }
                        });
                        ui.add_enabled_ui(with < of, |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Focused =");
                                ui.add(egui::TextEdit::singleline(&mut self.fill_percent).desired_width(36.0));
                                ui.label(format!("% of the duration for the {} without one:", of.saturating_sub(with)));
                                if ui.button("Fill In").on_hover_text("Safe: the task's duration").clicked() {
                                    self.error = self.fill(doc, st).err();
                                }
                            });
                        });
                        if report.is_none() && with == 0 && of > 0 {
                            ui.label(
                                RichText::new("No task has a focused estimate yet: Turn On fills them in first, as above.")
                                    .small()
                                    .color(weak),
                            );
                        }
                        ui.add_space(4.0);
                        ui.separator();

                        // Settings.
                        ui.label(RichText::new("Buffers").strong());
                        ui.radio_value(&mut self.settings.method, BufferMethod::CutAndPaste, "Half the chain's padding (cut and paste)");
                        ui.radio_value(
                            &mut self.settings.method,
                            BufferMethod::RootSquareError,
                            "Root square error (smaller for long chains)",
                        );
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
                    });
                });
                // Next to the button it is about, so it shows with the settings folded away.
                if on && (has_progress(&doc.project) || doc.project.ccpm.as_ref().is_some_and(|c| !c.history.is_empty())) {
                    ui.label(
                        RichText::new(
                            "Re-planning sizes the buffers afresh: their status is tracked from then on, and the chart starts over.",
                        )
                        .small()
                        .color(theme::pal().WARN),
                    );
                }

                if let Some(e) = &self.error {
                    ui.colored_label(theme::pal().ERROR, e);
                }
                ui.separator();
                let row = egui::vec2(ui.available_width(), 24.0);
                ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                    let main = if on { "  Re-plan Buffers  " } else { "  Turn On  " };
                    let tip = if on {
                        "Work the chain and buffers out again with these settings"
                    } else {
                        "Turn Critical Chain on for this plan"
                    };
                    if ui
                        .add(egui::Button::new(RichText::new(main).color(egui::Color32::WHITE)).fill(theme::pal().ACCENT))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        self.error = self.turn_on(doc, st, active).err();
                    }
                    if on && ui.button("Turn Off").clicked() {
                        self.error = self.turn_off(doc, st, active).err();
                    }
                });
            });
        open && !close
    }
}

/// How many tasks have a focused estimate, of those that can take one the mode uses.
fn estimate_counts(p: &Project) -> (usize, usize) {
    p.tasks
        .iter()
        .filter(|t| ccpm::takes_estimate(t))
        .fold((0usize, 0usize), |(with, of), t| (with.saturating_add(usize::from(t.focused_duration.is_some())), of.saturating_add(1)))
}

/// Where a plan in the mode stands, as a few lines.
fn status(ui: &mut egui::Ui, p: &Project, r: &CcpmReport) {
    ui.label(RichText::new("Critical Chain is on.").strong());
    egui::Grid::new("ccpm_status").num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
        ui.label("Critical chain:");
        ui.label(chain_text(p, &r.critical_chain));
        ui.end_row();
        ui.label("Focused finish:");
        ui.label(format::date(r.focused_finish));
        ui.end_row();
        ui.label("Committed finish:");
        let project = r.buffers.iter().find(|b| b.kind == BufferKind::Project);
        let buffer = project.map(|b| format!(" (project buffer {})", p.format_duration(b.size, false))).unwrap_or_default();
        ui.label(format!("{}{buffer}", format::date(r.committed_finish)));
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
        let phase = r.buffers.iter().filter(|b| b.kind == BufferKind::Phase).count();
        if phase > 0 {
            ui.label("Phase buffers:").on_hover_text("After each phase that ends before a task held by a date (Start No Earlier Than or Must Start On, its own or its summary's)");
            ui.label(phase.to_string());
            ui.end_row();
        }
        if !r.overlaps.is_empty() {
            ui.label("Into next phase:");
            ui.colored_label(theme::pal().ERROR, plancraft_core::print::chain::overlap_text(p, &r.overlaps)).on_hover_text(
                "These phases, with their buffers, run past the start of the next phase, which is held by its date. \
                 Move that date, link the phases, or win the time back in the phase.",
            );
            ui.end_row();
        }
        if !r.dangling.is_empty() {
            ui.label("Not protected:");
            ui.colored_label(theme::pal().ERROR, format!("{} (lead to neither the chain nor a buffer)", chain_text(p, &r.dangling)));
            ui.end_row();
        }
    });
}

/// Whether any task has progress (re-planning buffers then restarts their tracking).
fn has_progress(p: &Project) -> bool {
    p.tasks.iter().any(|t| t.percent_complete > 0 || t.actual_start.is_some())
}

/// A short name for a buffer: its kind, and what it protects.
/// Whether some task has a range for the finish date simulation.
fn has_ranges(p: &Project) -> bool {
    plancraft_core::print::chain::has_ranges(p)
}

fn short_name(n: &str) -> String {
    if n.chars().count() > 24 { format!("{}…", n.chars().take(23).collect::<String>()) } else { n.to_string() }
}

/// The finish days of the runs (bars), the share finished by each day (a line), and the dates
/// given odds for.
fn odds_chart(ui: &mut egui::Ui, sim: &Simulation, marks: &[(&str, Date)]) {
    use egui::{Align2, FontId, Shape, Stroke, pos2, vec2};
    let pal = theme::pal();
    let (Some(first), Some(last)) = (sim.days.first().map(|(d, _)| *d), sim.days.last().map(|(d, _)| *d)) else { return };
    // From the earliest finish (or date marked) to the latest, a day or more either side.
    let from = marks.iter().map(|(_, d)| *d).fold(first, Date::min);
    let to = marks.iter().map(|(_, d)| *d).fold(last, Date::max);
    let from = plancraft_core::dates::prev_day(from).unwrap_or(from);
    let to = plancraft_core::dates::next_day(to).unwrap_or(to);
    let span = plancraft_core::dates::days_between(from, to).max(1) as f32;
    let width = ui.available_width().clamp(240.0, 460.0);
    let (resp, painter) = ui.allocate_painter(vec2(width, 130.0), egui::Sense::hover());
    let frame = resp.rect;
    let plot = egui::Rect::from_min_max(frame.min + vec2(36.0, 6.0), frame.max - vec2(18.0, 20.0));
    let x_of = |d: Date| plot.left() + plot.width() * (plancraft_core::dates::days_between(from, d) as f32 / span);
    let most = sim.days.iter().map(|(_, n)| *n).max().unwrap_or(1).max(1) as f32;
    let bar = (plot.width() / span * 0.8).clamp(1.0, 14.0);
    painter.rect_stroke(plot, 0.0, Stroke::new(1.0, pal.GRID_LINE_STRONG), egui::StrokeKind::Inside);
    for (d, n) in &sim.days {
        let x = x_of(*d);
        let h = plot.height() * 0.9 * (*n as f32 / most);
        let r = egui::Rect::from_min_max(pos2(x - bar / 2.0, plot.bottom() - h), pos2(x + bar / 2.0, plot.bottom()));
        painter.rect_filled(r, 0.0, pal.ACCENT_MID.gamma_multiply(0.7));
    }
    // The share finished by each day, 0 to 100% up the plot.
    let mut done = 0u64;
    let mut line = vec![pos2(plot.left(), plot.bottom())];
    for (d, n) in &sim.days {
        done = done.saturating_add(u64::from(*n));
        let y = plot.bottom() - plot.height() * (done as f32 / sim.runs.max(1) as f32);
        line.push(pos2(x_of(*d), y));
    }
    line.push(pos2(plot.right(), plot.top()));
    painter.add(Shape::line(line, Stroke::new(1.5, pal.TEXT)));
    let small = FontId::proportional(10.0);
    for (v, label) in [(0.0, "0%"), (0.5, "50%"), (1.0, "100%")] {
        painter.text(pos2(plot.left() - 4.0, plot.bottom() - plot.height() * v), Align2::RIGHT_CENTER, label, small.clone(), pal.TEXT_WEAK);
    }
    // A label on the panel's colour, so the bars and lines never run through it.
    let tag = |at: egui::Pos2, align: Align2, text: &str, color: egui::Color32| {
        let galley = painter.layout_no_wrap(text.to_string(), small.clone(), color);
        let r = align.anchor_size(at, galley.size()).expand(1.0);
        painter.rect_filled(r, 2.0, pal.PANEL_BG);
        painter.galley(r.min + vec2(1.0, 1.0), galley, color);
    };
    tag(pos2(plot.left() + 3.0, plot.top() + 3.0), Align2::LEFT_TOP, "share finished", pal.TEXT_WEAK);
    for (i, (label, d)) in marks.iter().enumerate() {
        let x = x_of(*d);
        let color = match (marks.len(), i) {
            (1, _) => pal.ACCENT_MID,
            (_, 0) => pal.OK,
            _ => pal.WARN,
        };
        painter.line_segment([pos2(x, plot.top()), pos2(x, plot.bottom())], Stroke::new(1.5, color));
        // Its name halfway down beside the line (to the left near the right edge).
        let short = label.split(' ').next().unwrap_or(label);
        let y = plot.center().y + 14.0 * i as f32;
        let (at, align) =
            if x > plot.right() - 60.0 { (pos2(x - 3.0, y), Align2::RIGHT_CENTER) } else { (pos2(x + 3.0, y), Align2::LEFT_CENTER) };
        tag(at, align, short, color);
    }
    painter.text(pos2(plot.left(), plot.bottom() + 3.0), Align2::LEFT_TOP, format::day(from), small.clone(), pal.TEXT_WEAK);
    painter.text(pos2(plot.right(), plot.bottom() + 3.0), Align2::RIGHT_TOP, format::day(to), small.clone(), pal.TEXT_WEAK);
    if let Some(pos) = resp.hover_pos() {
        // The bar under the pointer (the nearest within a few pixels), else the day there.
        let reach = (bar / 2.0).max(3.0);
        let near = sim
            .days
            .iter()
            .map(|(d, n)| (*d, *n, (x_of(*d) - pos.x).abs()))
            .filter(|(_, _, dx)| *dx <= reach)
            .min_by(|a, b| a.2.total_cmp(&b.2));
        let days = ((pos.x - plot.left()) / plot.width() * span).round() as i64;
        let hit = near.map(|(d, n, _)| (d, n)).or_else(|| plancraft_core::dates::add_days(from, days).map(|d| (d, 0)));
        if let Some((day, on)) = hit {
            let runs = if on == 1 { "1 run finishes".to_string() } else { format!("{on} runs finish") };
            resp.on_hover_text(format!("{}: {:.0}% finished by then ({runs} that day)", format::day(day), sim.chance_by(day) * 100.0));
        }
    }
}

/// The day buffer status is updated as of: the status date, or today when none is set.
pub(crate) fn as_of(p: &Project) -> Date {
    p.status_date.unwrap_or_else(plancraft_core::dates::today)
}

fn buffer_name(p: &Project, s: &BufferStatus) -> String {
    let short = |n: &str| if n.chars().count() > 18 { format!("{}…", n.chars().take(17).collect::<String>()) } else { n.to_string() };
    match (s.kind, s.protects.and_then(|id| p.task(id))) {
        (BufferKind::Project, _) | (_, None) => s.kind.label().to_string(),
        (_, Some(t)) => format!("{} ({})", s.kind.label(), short(&t.name)),
    }
}

/// The colour of a zone (the status chips' colours).
pub(crate) fn zone_color(z: Zone) -> egui::Color32 {
    match z {
        Zone::Green => theme::pal().CHIP_OK,
        Zone::Yellow => theme::pal().CHIP_WARN,
        Zone::Red => theme::pal().CHIP_ERROR,
    }
}

/// Each buffer: how much of its chain is done, how much of it is used, and its zone.
fn status_table(ui: &mut egui::Ui, p: &Project, status: &[BufferStatus]) {
    egui::Grid::new("ccpm_buffers").num_columns(4).spacing([12.0, 3.0]).striped(true).show(ui, |ui| {
        let weak = theme::pal().TEXT_WEAK;
        for h in ["Buffer", "Chain done", "Buffer used", ""] {
            ui.label(RichText::new(h).small().color(weak));
        }
        ui.end_row();
        for s in status {
            ui.label(buffer_name(p, s));
            ui.label(format!("{:.0}%", s.complete_pct));
            ui.label(format!(
                "{} of {} ({:.0}%)",
                p.format_duration(s.consumed, false),
                p.format_duration(s.planned_size, false),
                s.consumed_pct
            ));
            let chip = egui::RichText::new(format!(" {} ", s.zone.label())).small().color(theme::pal().CHIP_TEXT);
            ui.label(chip.background_color(zone_color(s.zone)));
            ui.end_row();
        }
    });
}

/// The fever chart: buffer used against chain done, in green, yellow and red zones, with each
/// buffer's trail of updates and where it stands now.
fn fever_chart(ui: &mut egui::Ui, p: &Project, status: &[BufferStatus], history: &[BufferPoint]) {
    use egui::{Align2, FontId, Pos2, Shape, Stroke, pos2, vec2};
    let pal = theme::pal();
    let width = ui.available_width().clamp(240.0, 460.0);
    let (resp, painter) = ui.allocate_painter(vec2(width, 200.0), egui::Sense::hover());
    let frame = resp.rect;
    let plot = egui::Rect::from_min_max(frame.min + vec2(36.0, 6.0), frame.max - vec2(18.0, 32.0));
    // Up to 100% used, or as far as a buffer has gone past it (to 200%).
    let top = status.iter().map(|s| s.consumed_pct).chain(history.iter().map(|h| h.consumed)).fold(100.0f64, f64::max).min(200.0);
    let at = |done: f64, used: f64| -> Pos2 {
        let x = plot.left() + plot.width() * (done.clamp(0.0, 100.0) / 100.0) as f32;
        let y = plot.bottom() - plot.height() * (used.clamp(0.0, top) / top) as f32;
        pos2(x, y)
    };
    // The zones: below the yellow line green, up to the red line yellow, above it red.
    let band = |low: &dyn Fn(f64) -> f64, high: &dyn Fn(f64) -> f64, color: egui::Color32| {
        let steps = [0.0, 100.0];
        let mut pts: Vec<Pos2> = steps.iter().map(|d| at(*d, low(*d))).collect();
        pts.extend(steps.iter().rev().map(|d| at(*d, high(*d))));
        painter.add(Shape::convex_polygon(pts, color.gamma_multiply(0.28), Stroke::NONE));
    };
    band(&|_| 0.0, &|d| 15.0 + 0.6 * d, zone_color(Zone::Green));
    band(&|d| 15.0 + 0.6 * d, &|d| 30.0 + 0.7 * d, zone_color(Zone::Yellow));
    band(&|d| 30.0 + 0.7 * d, &|_| top, zone_color(Zone::Red));
    painter.rect_stroke(plot, 0.0, Stroke::new(1.0, pal.GRID_LINE_STRONG), egui::StrokeKind::Inside);
    let small = FontId::proportional(10.0);
    // (0% shows once, under the corner.)
    let mut used = vec![50.0, 100.0];
    if top > 150.0 {
        used.push(top);
    }
    for v in used {
        painter.text(pos2(plot.left() - 4.0, at(0.0, v).y), Align2::RIGHT_CENTER, format!("{v:.0}%"), small.clone(), pal.TEXT_WEAK);
    }
    for (v, align) in [(0.0, Align2::LEFT_TOP), (50.0, Align2::CENTER_TOP), (100.0, Align2::RIGHT_TOP)] {
        painter.text(pos2(at(v, 0.0).x, plot.bottom() + 3.0), align, format!("{v:.0}%"), small.clone(), pal.TEXT_WEAK);
    }
    painter.text(pos2(plot.center().x, frame.bottom()), Align2::CENTER_BOTTOM, "chain done", small.clone(), pal.TEXT_WEAK);
    painter.text(pos2(plot.left() + 4.0, plot.top() + 2.0), Align2::LEFT_TOP, "buffer used", small.clone(), pal.TEXT_WEAK);
    // Each buffer: its trail of updates, then where it is now.
    let mut hover: Vec<String> = Vec::new();
    let as_of = as_of(p);
    for s in status {
        let points: Vec<&BufferPoint> = history.iter().filter(|h| h.buffer == s.id).collect();
        let mut trail: Vec<Pos2> = points.iter().map(|h| at(h.complete, h.consumed)).collect();
        let now = at(s.complete_pct, s.consumed_pct);
        // Where it is now follows the trail unless an update was recorded for a later day.
        if points.last().is_none_or(|h| h.date <= as_of) {
            trail.push(now);
        }
        if trail.len() > 1 {
            painter.add(Shape::line(trail.clone(), Stroke::new(1.2, pal.TEXT_WEAK)));
        }
        for (pt, h) in trail.iter().zip(&points) {
            painter.circle_filled(*pt, 2.0, pal.TEXT_WEAK);
            if resp.hover_pos().is_some_and(|m| m.distance(*pt) < 5.0) {
                hover.push(format!("{}, {}: {:.0}% done, {:.0}% used", buffer_name(p, s), format::day(h.date), h.complete, h.consumed));
            }
        }
        let big = s.kind == BufferKind::Project;
        painter.circle(now, if big { 5.0 } else { 3.5 }, zone_color(s.zone), Stroke::new(1.0, pal.TEXT));
        if resp.hover_pos().is_some_and(|h| h.distance(now) < 7.0) {
            hover.push(format!("{} now: {:.0}% done, {:.0}% of the buffer used", buffer_name(p, s), s.complete_pct, s.consumed_pct));
        }
    }
    if !hover.is_empty() {
        resp.on_hover_text(hover.join("\n"));
    }
}

/// "12 tasks: Design … Launch" (names of the first and last, shortened).
fn chain_text(p: &Project, ids: &[TaskId]) -> String {
    let name = |id: Option<&TaskId>| {
        let full = id.and_then(|id| p.task(*id)).map_or_else(|| "?".to_string(), |t| t.name.clone());
        if full.chars().count() > 40 { format!("{}…", full.chars().take(39).collect::<String>()) } else { full }
    };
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
    if !r.overlaps.is_empty() {
        msg += &format!(". {} running into the next phase", r.overlaps.len());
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

    fn demo() -> Document {
        Document::new(1, plancraft_core::sample::demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap()), None)
    }

    #[test]
    fn turning_on_without_estimates_fills_them_in_first() {
        let (mut doc, mut st) = (demo(), UiState::default());
        let mut w = CriticalChain::new(&doc.project);
        assert_eq!(estimate_counts(&doc.project).0, 0);
        w.turn_on(&mut doc, &mut st, true).unwrap();
        let r = ccpm::report(&doc.project).unwrap();
        assert!(r.buffers.iter().any(|b| b.size > 0), "estimates gave the buffers something to hold");
        let (with, of) = estimate_counts(&doc.project);
        assert_eq!(with, of, "the count matches what was filled in");
        assert_eq!((st.table, st.gantt.show_critical), (TaskTable::CriticalChain, true));
        assert_eq!(doc.undo_label(), Some("Turn On Critical Chain"), "one undo step");
    }

    #[test]
    fn updating_buffers_follows_the_settings_and_the_form_follows_undo() {
        let (mut doc, mut st) = (demo(), UiState::default());
        let mut w = CriticalChain::new(&doc.project);
        w.turn_on(&mut doc, &mut st, true).unwrap();
        let size =
            |doc: &Document| ccpm::report(&doc.project).unwrap().buffers.iter().find(|b| b.kind == BufferKind::Project).map(|b| b.size);
        let first = size(&doc);
        w.settings.method = BufferMethod::Percent;
        w.percent = "200".into();
        w.turn_on(&mut doc, &mut st, true).unwrap();
        assert!(size(&doc) > first);
        assert_eq!(doc.undo_label(), Some("Re-plan Critical Chain Buffers"));
        assert!(doc.undo());
        w.follow(&doc.project);
        assert_eq!((w.settings.method, size(&doc)), (BufferMethod::CutAndPaste, first), "the form shows the plan's settings again");
        // Turning it off from a window whose plan is not on screen leaves that screen's table alone.
        st.table = TaskTable::Work;
        w.turn_off(&mut doc, &mut st, false).unwrap();
        assert!(doc.project.ccpm.is_none());
        assert_eq!(st.table, TaskTable::Work);
    }

    #[test]
    fn updating_buffer_status_records_it_as_of_the_status_date() {
        let (mut doc, mut st) = (demo(), UiState::default());
        let mut w = CriticalChain::new(&doc.project);
        assert!(CriticalChain::track(&mut doc, &mut st).is_err(), "nothing to track while the mode is off");
        w.turn_on(&mut doc, &mut st, true).unwrap();
        let day = plancraft_core::dates::ymd(2026, 11, 20).unwrap();
        doc.edit("Status date", |p| p.set_status_date(Some(day))).unwrap();
        // The first task of the chain not started yet runs three days long.
        let first = *doc
            .project
            .ccpm
            .as_ref()
            .unwrap()
            .critical_chain
            .iter()
            .find(|id| doc.project.task(**id).is_some_and(|t| t.percent_complete == 0 && !t.is_milestone()))
            .unwrap();
        doc.edit_msg("late", |p| {
            let d = p.task(first).unwrap().duration;
            p.set_actual_duration(first, d + 3 * 480).map_err(|e| e.to_string())
        })
        .unwrap();
        CriticalChain::track(&mut doc, &mut st).unwrap();
        assert_eq!(doc.undo_label(), Some("Update Buffer Status"));
        let c = doc.project.ccpm.as_ref().unwrap();
        assert!(!c.history.is_empty() && c.history.iter().all(|h| h.date == day));
        let project = ccpm::buffer_status(&doc.project).into_iter().find(|s| s.kind == BufferKind::Project).unwrap();
        assert!(project.consumed > 0, "{project:?}");
        assert!(has_progress(&doc.project), "re-planning now warns that tracking starts over");
        // The toast says the day as the app shows dates, and warns when a buffer needs watching.
        let last = st.toasts.last().unwrap();
        assert!(last.text.contains(&format::day(day)), "{}", last.text);
        assert_eq!(last.kind == ToastKind::Warning, project.zone != Zone::Green, "{}", last.text);
    }

    #[test]
    fn finish_odds_are_offered_with_ranges_and_go_stale_when_the_plan_changes() {
        let mut empty = Document::new(1, Project::new("Empty", plancraft_core::dates::ymd(2026, 10, 19).unwrap()), None);
        empty.edit("Task", |p| p.add_task("A", None)).unwrap();
        assert!(!has_ranges(&empty.project), "no estimates: nothing to simulate, the section stays hidden");
        let (mut doc, mut st) = (demo(), UiState::default());
        assert!(has_ranges(&doc.project), "the demo has a three-point estimate");
        let mut w = CriticalChain::new(&doc.project);
        w.simulate(&doc).unwrap();
        let odds = w.odds.clone().unwrap();
        assert_eq!(odds.revision, doc.revision);
        assert_eq!(odds.sim.runs, montecarlo::DEFAULT_RUNS);
        assert_eq!(odds.marks.iter().map(|(l, _)| *l).collect::<Vec<_>>(), ["Planned finish"]);
        assert!(w.show_odds, "the results scroll into view");
        w.turn_on(&mut doc, &mut st, true).unwrap();
        let odds = w.odds.as_ref().unwrap();
        assert_ne!(odds.revision, doc.revision, "the plan changed since");
        assert_eq!(odds.marks.len(), 1, "stale odds keep the dates they were for");
        w.simulate(&doc).unwrap();
        let r = ccpm::report(&doc.project).unwrap();
        let odds = w.odds.as_ref().unwrap();
        assert_eq!(odds.marks.iter().map(|(l, _)| *l).collect::<Vec<_>>(), ["Committed finish", "Focused finish"]);
        assert!(odds.sim.chance_by(r.committed_finish.unwrap().date()) > odds.sim.chance_by(r.focused_finish.unwrap().date()));
    }

    #[test]
    fn a_phase_running_into_the_next_ones_date_is_reported() {
        // Phase A (8 days, 4 focused), then phase B held by a date two days after A's focused
        // finish: A's 2-day phase buffer runs past it.
        let start = plancraft_core::dates::ymd(2026, 10, 19).unwrap();
        let mut doc = Document::new(1, Project::new("Phases", start), None);
        doc.edit("Phases", |p| {
            let a = p.add_task("A", None);
            p.set_duration(a, 8 * 480, false).unwrap();
            let b = p.add_task("B", None);
            p.set_duration(b, 4 * 480, false).unwrap();
            let date = {
                use plancraft_core::dates::prelude::*;
                plancraft_core::dates::ymd(2026, 10, 26).unwrap().and_hms_opt(8, 0, 0)
            };
            p.task_mut(b).unwrap().constraint = Constraint { kind: ConstraintKind::Snet, date };
        })
        .unwrap();
        CriticalChain::new(&doc.project).turn_on(&mut doc, &mut UiState::default(), true).unwrap();
        let r = ccpm::report(&doc.project).unwrap();
        let phase: Vec<_> = r.buffers.iter().filter(|b| b.kind == BufferKind::Phase).collect();
        assert_eq!((phase.len(), phase[0].size, r.overlaps.clone()), (1, 2 * 480, vec![phase[0].id]));
        assert!(summary(&doc.project, &r).ends_with(". 1 running into the next phase"), "{}", summary(&doc.project, &r));
        assert_eq!(plancraft_core::print::chain::overlap_text(&doc.project, &r.overlaps), "1 buffer: Phase buffer (B)");
        let row = doc.project.task(phase[0].id).unwrap();
        let text = crate::columns::buffer_text(&doc.project, row, row.buffer.as_ref().unwrap());
        assert!(text.starts_with("Phase buffer: 2 days before 'B', held by a date"), "{text}");
        assert!(text.ends_with("Runs past the start of 'B': the phase runs into the next one"), "{text}");
        // Regression: a long name of the next phase is shortened, not the buffer's "(…)"; and a
        // renamed phase shows by its new name.
        let b = r.overlaps.first().and_then(|id| doc.project.task(*id)).and_then(|t| t.buffer.as_ref()).and_then(|b| b.protects).unwrap();
        doc.project.task_mut(b).unwrap().name = "Design verification and validation".into();
        let text = plancraft_core::print::chain::overlap_text(&doc.project, &r.overlaps);
        assert_eq!(text, "1 buffer: Phase buffer (Design verification and valid…)");
    }

    #[test]
    fn buffer_names_stay_short_and_without_a_status_date_it_is_today() {
        let mut doc = demo();
        CriticalChain::new(&doc.project).turn_on(&mut doc, &mut UiState::default(), true).unwrap();
        assert_eq!(as_of(&doc.project), plancraft_core::dates::today());
        for s in ccpm::buffer_status(&doc.project) {
            assert!(buffer_name(&doc.project, &s).chars().count() <= "Feeding buffer ()".len() + 18, "{}", buffer_name(&doc.project, &s));
        }
    }

    #[test]
    fn mistakes_are_reported_and_change_nothing() {
        let mut st = UiState::default();
        let mut empty = Document::new(1, Project::new("Empty", plancraft_core::dates::ymd(2026, 10, 19).unwrap()), None);
        let mut w = CriticalChain::new(&empty.project);
        assert!(w.turn_on(&mut empty, &mut st, true).is_err());
        assert!(empty.project.ccpm.is_none() && !empty.can_undo());
        let mut doc = demo();
        w.settings.method = BufferMethod::Percent;
        w.percent = "lots".into();
        assert!(w.turn_on(&mut doc, &mut st, true).is_err_and(|e| e.contains("percentage")));
        w.fill_percent = "0".into();
        assert!(w.fill(&mut doc, &mut st).is_err());
        assert!(!doc.can_undo());
    }
}
