//! File › Save Back to Microsoft Project XML: what writing the plan's changes into the Project
//! XML file it is linked to changes in that file, before it is written (see
//! `plancraft_core::mspdi::save_back`).

use egui::{Context, RichText};
use plancraft_core::mspdi::save_back::SaveBack;
use plancraft_core::mspdi::update::{self, Kind, What};
use plancraft_core::workspace::Document;

use crate::theme;

/// What the window asks for.
pub enum Outcome {
    Open,
    Closed,
    /// Write into the linked file (`None`) or ask for another file to write (`Some(())`).
    Save {
        elsewhere: bool,
    },
    /// Work it out again (the plan changed).
    Refresh,
    /// Update from the file first (it changed in Project).
    UpdateFirst(std::path::PathBuf),
}

pub struct SaveBackWindow {
    /// The Save Back worked out, or why it can't be.
    pub result: Result<SaveBack, String>,
    /// The file the plan is linked to.
    pub file: String,
    /// The plan revision it was worked out for.
    pub revision: u64,
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

impl SaveBackWindow {
    pub fn show(&mut self, ctx: &Context, doc: &Document) -> Outcome {
        let stale = doc.revision != self.revision;
        let name = file_name(&self.file);
        let mut open = true;
        let mut outcome = Outcome::Open;
        let screen = ctx.content_rect();
        egui::Window::new("Save Back to Microsoft Project XML")
            .id(egui::Id::new("save_back_dialog"))
            .pivot(egui::Align2::CENTER_TOP)
            .default_pos(screen.center_top() + egui::vec2(0.0, 60.0))
            .default_width((screen.width() - 40.0).clamp(400.0, 1000.0))
            .max_height((screen.height() - 80.0).max(300.0))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .show(ctx, |ui| {
                let pal = theme::pal();
                ui.label(RichText::new(format!("Write the plan's changes into {name}")).strong());
                ui.label(
                    RichText::new(
                        "Only the tasks, resources, assignments and calendars the plan changed are rewritten, and only the values PlanCraft keeps. Everything else in the file stays as it is.",
                    )
                    .small()
                    .color(pal.TEXT_WEAK),
                );
                if stale {
                    ui.horizontal(|ui| {
                        ui.colored_label(pal.WARN, "The plan changed since this was worked out.");
                        if ui.button("Refresh").clicked() {
                            outcome = Outcome::Refresh;
                        }
                    });
                }
                ui.separator();
                match &self.result {
                    Err(why) => {
                        ui.colored_label(pal.ERROR, format!("Can't save back: {why}."));
                        if why.contains("update from it first") {
                            ui.horizontal(|ui| {
                                if ui.button("Update from It First…").clicked() {
                                    outcome = Outcome::UpdateFirst(std::path::PathBuf::from(&self.file));
                                }
                                if ui.button("Close").clicked() {
                                    outcome = Outcome::Closed;
                                }
                            });
                        } else if ui.button("Close").clicked() {
                            outcome = Outcome::Closed;
                        }
                    }
                    Ok(sb) => {
                        if !sb.read_back.is_empty() {
                            ui.colored_label(
                                pal.WARN,
                                format!("Some values would read back differently from the file: {}", sb.read_back.join("; ")),
                            );
                        }
                        if !sb.notes.is_empty() {
                            egui::CollapsingHeader::new(format!("What Project XML has no place for ({})", sb.notes.len()))
                                .id_salt("save_back_notes")
                                .show(ui, |ui| {
                                    egui::ScrollArea::vertical().id_salt("save_back_notes_scroll").max_height(110.0).show(ui, |ui| {
                                        for n in &sb.notes {
                                            ui.label(RichText::new(format!("• {n}")).small());
                                        }
                                    });
                                });
                        }
                        list(ui, sb, screen.height());
                        ui.separator();
                        ui.horizontal(|ui| {
                            let ready = !stale;
                            let label = if sb.changes().is_empty() { "Save Back (Nothing Changes)" } else { "Save Back" };
                            if ui
                                .add_enabled(ready, egui::Button::new(label))
                                .on_hover_text(format!("Writes {name}, then links the plan to it as written"))
                                .on_disabled_hover_text("Refresh first")
                                .clicked()
                            {
                                outcome = Outcome::Save { elsewhere: false };
                            }
                            if ui
                                .add_enabled(ready, egui::Button::new("Save to Another File…"))
                                .on_hover_text(format!("Writes the result to a file you choose, leaving {name} as it is"))
                                .clicked()
                            {
                                outcome = Outcome::Save { elsewhere: true };
                            }
                            if ui.button("Cancel").clicked() {
                                outcome = Outcome::Closed;
                            }
                        });
                    }
                }
            });
        if !open {
            return Outcome::Closed;
        }
        outcome
    }
}

/// What changes in the file, a row each: the item, what changes, the file now and after saving.
fn list(ui: &mut egui::Ui, sb: &SaveBack, screen_height: f32) {
    let changes = sb.changes();
    if changes.is_empty() {
        ui.label("The file already holds what the plan holds: saving back changes nothing in it.");
        return;
    }
    ui.label(format!("{} in the file:", if changes.len() == 1 { "1 change".to_string() } else { format!("{} changes", changes.len()) }));
    let row = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    let rest = (ui.available_width() - 24.0).max(400.0);
    let [w_item, w_what, w_now, w_after] = [rest * 0.30, rest * 0.20, rest * 0.25, rest * 0.25];
    ui.horizontal(|ui| {
        for (w, h) in [(w_item, "Item"), (w_what, "What"), (w_now, "In the file now"), (w_after, "After saving back")] {
            cell(ui, w, row, RichText::new(h).strong());
        }
    });
    let height = (screen_height * 0.45).clamp(120.0, 420.0);
    egui::ScrollArea::vertical().id_salt("save_back_list").max_height(height).auto_shrink([false, true]).show_rows(
        ui,
        row,
        changes.len(),
        |ui, range| {
            for c in changes.get(range).unwrap_or_default() {
                ui.horizontal(|ui| {
                    let [item, what, now, after] = texts(c, sb);
                    for (w, text) in [(w_item, item), (w_what, what), (w_now, now), (w_after, after)] {
                        cell(ui, w, row, RichText::new(text.clone())).on_hover_text(text);
                    }
                });
            }
        },
    );
}

fn cell(ui: &mut egui::Ui, width: f32, height: f32, text: RichText) -> egui::Response {
    ui.allocate_ui_with_layout(egui::vec2(width, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(width);
        ui.add(egui::Label::new(text).truncate())
    })
    .inner
}

fn texts(c: &update::Change, sb: &SaveBack) -> [String; 4] {
    let noun = match c.kind {
        Kind::Plan => "",
        Kind::Calendar => "Calendar ",
        Kind::CustomField => "Field ",
        Kind::Resource => "Resource ",
        Kind::Task => "Task ",
        Kind::Assignment => "Assignment ",
    };
    let item = match (&c.what, c.kind) {
        (What::Outline { .. }, _) => "All tasks".to_string(),
        (_, Kind::Plan) => "Plan".to_string(),
        _ => format!("{noun}{}", c.label),
    };
    let (what, now, after) = match &c.what {
        What::Field { field } => (
            c.field_title(&sb.diff, sb.file_now()),
            update::shown(field, c.here.as_ref(), sb.file_now()),
            update::shown(field, c.file.as_ref(), sb.file_after()),
        ),
        What::Added => ("Added".into(), "(not in the file)".into(), "added".into()),
        What::Removed => ("Deleted".into(), "in the file".into(), "(deleted)".into()),
        What::Outline { moved } => ("Order and outline".into(), "the file's order".into(), format!("the plan's order ({moved} moved)")),
    };
    [item, what, now, after]
}
