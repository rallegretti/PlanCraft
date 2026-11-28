//! File › Update from Microsoft Project XML: what a changed Project XML file would change in the
//! plan, each change ticked or not, before it is taken in (see `plancraft_core::mspdi::update`).

use std::collections::BTreeSet;

use egui::{Context, RichText};
use plancraft_core::model::Project;
use plancraft_core::mspdi::update::{self, Kind, Origin, Update, What};
use plancraft_core::workspace::{ChangeSource, Document};

use crate::theme;

/// What the window asks for.
pub enum Outcome {
    Open,
    Closed,
    /// The changes were taken in: what was done.
    Applied(String),
    /// Taking them in failed (the plan is as it was).
    Failed(String),
}

pub struct XmlUpdate {
    pub update: Update,
    pub chosen: BTreeSet<usize>,
    /// The file's plan as read (the update is worked out again from it when tasks are paired by
    /// hand, or the plan changes meanwhile).
    file: Project,
    notes: Vec<String>,
    /// The plan revision the list was worked out for.
    revision: u64,
    /// Said once the list was worked out again because the plan changed.
    redone: bool,
    error: Option<String>,
}

impl XmlUpdate {
    /// Works out the update of `doc` from `file` (read from `path`, with `notes`).
    pub fn new(doc: &Document, file: Project, path: &str, notes: Vec<String>) -> Result<Self, String> {
        let update = update::prepare(&doc.project, file.clone(), path, notes.clone(), &[]).map_err(|e| e.to_string())?;
        let chosen = update.defaults();
        Ok(Self { update, chosen, file, notes, revision: doc.revision, redone: false, error: None })
    }

    /// Works the list out again (tasks paired by hand, or the plan changed), keeping the ticks of
    /// the changes still listed.
    fn redo(&mut self, doc: &Document, pairs: Vec<(u32, Option<u32>)>) {
        match update::prepare(&doc.project, self.file.clone(), &self.update.file, self.notes.clone(), &pairs) {
            Ok(u) => {
                let same = |a: &update::Change, b: &update::Change| a.kind == b.kind && a.id == b.id && a.what == b.what;
                let was: Vec<&update::Change> = self.update.changes.iter().filter(|c| self.chosen.contains(&c.index)).collect();
                let old: Vec<&update::Change> = self.update.changes.iter().collect();
                self.chosen = u
                    .changes
                    .iter()
                    .filter(|c| if old.iter().any(|o| same(o, c)) { was.iter().any(|o| same(o, c)) } else { c.default })
                    .map(|c| c.index)
                    .collect();
                self.update = u;
                self.revision = doc.revision;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    pub fn show(&mut self, ctx: &Context, doc: &mut Document) -> Outcome {
        if doc.revision != self.revision {
            let pairs = self.update.pairs.clone();
            self.redo(doc, pairs);
            self.redone = true;
        }
        let file_name = std::path::Path::new(&self.update.file)
            .file_name()
            .map_or_else(|| self.update.file.clone(), |n| n.to_string_lossy().into_owned());
        let mut open = true;
        let mut outcome = Outcome::Open;
        let mut pairs_changed: Option<Vec<(u32, Option<u32>)>> = None;
        egui::Window::new("Update from Microsoft Project XML")
            .id(egui::Id::new("xml_update_dialog"))
            .pivot(egui::Align2::CENTER_TOP)
            .default_pos(ctx.content_rect().center_top() + egui::vec2(0.0, 90.0))
            .default_width(900.0)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .show(ctx, |ui| {
                let weak = theme::pal().TEXT_WEAK;
                ui.label(RichText::new(format!("Changes in {file_name}")).strong());
                let how = if self.update.linked {
                    "The plan is linked to this file. Values changed only in Project are ticked. Values changed both here and in Project are left for you to pick; unticked, the plan keeps its own."
                } else {
                    "The plan isn't linked to this file yet, so PlanCraft can't tell which side changed a value. The file's values are ticked; tasks only in this plan are kept unless you tick them."
                };
                ui.label(RichText::new(how).small().color(weak));
                if self.redone {
                    ui.colored_label(theme::pal().WARN, "The plan changed meanwhile, so the list was worked out again.");
                }
                if !self.notes.is_empty() {
                    egui::CollapsingHeader::new(format!("What reading the file noted ({})", self.notes.len())).id_salt("xml_update_notes").show(ui, |ui| {
                        for n in &self.notes {
                            ui.label(RichText::new(format!("• {n}")).small());
                        }
                    });
                }
                if !self.update.new_in_file.is_empty() && !self.update.unmatched_here.is_empty() {
                    egui::CollapsingHeader::new(format!("Match tasks by hand ({} new in the file)", self.update.new_in_file.len()))
                        .id_salt("xml_update_pairs")
                        .show(ui, |ui| {
                            ui.label(RichText::new("A task the file names differently can be matched to this plan's task here.").small().color(weak));
                            egui::ScrollArea::vertical().id_salt("xml_update_pairs_scroll").max_height(140.0).show(ui, |ui| {
                                egui::Grid::new("xml_update_pairs_grid").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                                    for t in &self.update.new_in_file {
                                        ui.label(&t.name);
                                        let current = self.update.pairs.iter().find(|(f, _)| *f == t.id).and_then(|(_, h)| *h);
                                        let shown = current
                                            .and_then(|h| doc.project.task(plancraft_core::ids::TaskId(h)))
                                            .map_or_else(|| "(a new task)".to_string(), |h| h.name.clone());
                                        egui::ComboBox::from_id_salt(("xml_pair", t.id)).width(260.0).selected_text(shown).show_ui(ui, |ui| {
                                            let mut pick = |h: Option<u32>| {
                                                let mut pairs: Vec<(u32, Option<u32>)> =
                                                    self.update.pairs.iter().copied().filter(|(f, _)| *f != t.id).collect();
                                                if h.is_some() {
                                                    pairs.push((t.id, h));
                                                }
                                                pairs_changed = Some(pairs);
                                            };
                                            if ui.selectable_label(current.is_none(), "(a new task)").clicked() {
                                                pick(None);
                                            }
                                            for h in &self.update.unmatched_here {
                                                if ui.selectable_label(current == Some(h.id), &h.name).clicked() {
                                                    pick(Some(h.id));
                                                }
                                            }
                                        });
                                        ui.end_row();
                                    }
                                });
                            });
                        });
                }
                ui.separator();
                let changes = &self.update.changes;
                if changes.is_empty() {
                    ui.label("Nothing to take in: the plan already holds what the file holds.");
                } else {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} of {} ticked", self.chosen.len(), changes.len()));
                        if ui.small_button("All").clicked() {
                            self.chosen = changes.iter().map(|c| c.index).collect();
                        }
                        if ui.small_button("None").clicked() {
                            self.chosen.clear();
                        }
                        if ui.small_button("As suggested").clicked() {
                            self.chosen = self.update.defaults();
                        }
                        let both = changes.iter().filter(|c| c.origin == Origin::Both).count();
                        if both > 0 {
                            ui.colored_label(theme::pal().WARN, format!("{both} changed in both places"));
                        }
                    });
                    let row = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
                    let [w_tick, w_item, w_what, w_here, w_file]: [f32; 5] = [24.0, 260.0, 170.0, 200.0, 200.0];
                    ui.horizontal(|ui| {
                        for (w, h) in [(w_tick, ""), (w_item, "Item"), (w_what, "What"), (w_here, "This plan"), (w_file, "The file")] {
                            cell(ui, w, row, RichText::new(h).strong());
                        }
                    });
                    egui::ScrollArea::vertical().id_salt("xml_update_list").max_height(380.0).auto_shrink([false, true]).show_rows(
                        ui,
                        row,
                        changes.len(),
                        |ui, range| {
                            for c in changes.get(range).unwrap_or_default() {
                                ui.horizontal(|ui| {
                                    let mut on = self.chosen.contains(&c.index);
                                    if ui.add_sized([w_tick, row], egui::Checkbox::without_text(&mut on)).changed() {
                                        if on {
                                            self.chosen.insert(c.index);
                                        } else {
                                            self.chosen.remove(&c.index);
                                        }
                                    }
                                    let (here, there) = values(c, &self.update, &doc.project);
                                    let what = match c.origin {
                                        Origin::Both => format!("{} (changed in both)", c.field_title(&self.update, &doc.project)),
                                        _ => c.field_title(&self.update, &doc.project),
                                    };
                                    let item = format!("{} {}", noun(c.kind), c.label);
                                    for (w, text, warn) in
                                        [(w_item, item, false), (w_what, what, c.origin == Origin::Both), (w_here, here, false), (w_file, there, false)]
                                    {
                                        let text = if warn { RichText::new(text).color(theme::pal().WARN) } else { RichText::new(text) };
                                        cell(ui, w, row, text).on_hover_text(text_of(c, &self.update, &doc.project));
                                    }
                                });
                            }
                        },
                    );
                }
                if let Some(e) = &self.error {
                    ui.colored_label(theme::pal().ERROR, e);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let label = if self.update.changes.is_empty() { "Link to This File" } else { "Apply" };
                    let tip = "Takes in the ticked changes as one step (Undo takes them back) and links the plan to the file as it is now";
                    if ui.button(label).on_hover_text(tip).clicked() {
                        let (u, chosen) = (&self.update, &self.chosen);
                        outcome = match doc.try_edit("Update from Project XML", ChangeSource::User, |p| p.apply_xml_update(u, chosen)) {
                            Ok(done) => Outcome::Applied(format!("Updated from {file_name}: {}", done.summary())),
                            Err(e) => Outcome::Failed(format!("Could not update the plan from {file_name}: {e}")),
                        };
                    }
                    if ui.button("Cancel").clicked() {
                        outcome = Outcome::Closed;
                    }
                });
            });
        if let Some(pairs) = pairs_changed {
            self.redo(doc, pairs);
        }
        if !open {
            return Outcome::Closed;
        }
        outcome
    }
}

/// One cell of the list: left-aligned text cut to the column's width.
fn cell(ui: &mut egui::Ui, width: f32, height: f32, text: RichText) -> egui::Response {
    ui.allocate_ui_with_layout(egui::vec2(width, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(width);
        ui.add(egui::Label::new(text).truncate())
    })
    .inner
}

fn noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Plan => "",
        Kind::Calendar => "Calendar",
        Kind::CustomField => "Field",
        Kind::Resource => "Resource",
        Kind::Task => "Task",
        Kind::Assignment => "Assignment",
    }
}

/// The value here and in the file, as the list shows them.
fn values(c: &update::Change, u: &Update, here: &Project) -> (String, String) {
    match &c.what {
        What::Field { field } => (update::shown(field, c.here.as_ref(), here), update::shown(field, c.file.as_ref(), u.file_plan())),
        What::Added => ("(not in this plan)".into(), "added".into()),
        What::Removed => ("in this plan".into(), "(not in the file)".into()),
        What::Outline { moved } => ("this plan's order".into(), format!("{moved} tasks in other places")),
    }
}

/// The whole change, for the hover text.
fn text_of(c: &update::Change, u: &Update, here: &Project) -> String {
    let (h, f) = values(c, u, here);
    let origin = match c.origin {
        Origin::File => "Changed in the file.",
        Origin::Both => "Changed both here and in the file: pick which to keep (unticked keeps this plan's).",
        Origin::Unknown => "Which side changed it is not known.",
    };
    format!("{} {}: {}\nThis plan: {h}\nThe file: {f}\n{origin}", noun(c.kind), c.label, c.field_title(u, here))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use plancraft_core::mspdi;

    fn through_xml(p: &Project) -> Project {
        mspdi::from_xml(&mspdi::to_xml(p).0, "x").unwrap().0
    }

    #[test]
    fn pairing_by_hand_keeps_the_other_ticks() {
        let start = plancraft_core::dates::ymd(2026, 10, 19).unwrap();
        let mut file = Project::new("File", start);
        let theirs = file.add_task("Back-end services", None);
        let design = file.add_task("Design", None);
        file.set_duration(design, 4 * 480, false).unwrap();
        let mut here = Project::new("Here", start);
        here.add_task("Design", None);
        let ours = here.add_task("Backend", None);
        let doc = Document::new(1, here, None);
        let mut w = XmlUpdate::new(&doc, through_xml(&file), "/plans/x.xml", Vec::new()).unwrap();
        let duration = w.update.changes.iter().find(|c| c.what == What::Field { field: "duration".into() }).unwrap().index;
        w.chosen.remove(&duration);
        w.redo(&doc, vec![(theirs.0, Some(ours.0))]);
        assert!(w.update.changes.iter().any(|c| c.what == What::Field { field: "name".into() } && w.chosen.contains(&c.index)));
        let duration = w.update.changes.iter().find(|c| c.what == What::Field { field: "duration".into() }).unwrap().index;
        assert!(!w.chosen.contains(&duration), "a change unticked stays unticked");
    }
}
