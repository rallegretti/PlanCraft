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
    /// hand, or after the plan changed).
    file: Project,
    notes: Vec<String>,
    /// The plan revision the list was worked out for.
    revision: u64,
    error: Option<String>,
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

impl XmlUpdate {
    /// Works out the update of `doc` from `file` (read from `path`, with `notes`).
    pub fn new(doc: &Document, file: Project, path: &str, notes: Vec<String>) -> Result<Self, String> {
        let update = update::prepare(&doc.project, file.clone(), path, notes.clone(), &[]).map_err(|e| e.to_string())?;
        let chosen = update.defaults();
        Ok(Self { update, chosen, file, notes, revision: doc.revision, error: None })
    }

    /// Works the list out again (tasks paired by hand, or the plan changed). A change still
    /// listed the same (same item, values and origin) keeps its tick; any other starts as
    /// suggested.
    pub fn redo(&mut self, doc: &Document, pairs: Vec<(u32, u32)>) {
        match update::prepare(&doc.project, self.file.clone(), &self.update.file, self.notes.clone(), &pairs) {
            Ok(u) => {
                let old = &self.update.changes;
                self.chosen = u
                    .changes
                    .iter()
                    .filter(|c| match old.iter().find(|o| o.same_as(c)) {
                        Some(o) => self.chosen.contains(&o.index),
                        None => c.default,
                    })
                    .map(|c| c.index)
                    .collect();
                self.update = u;
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        self.revision = doc.revision;
    }

    pub fn show(&mut self, ctx: &Context, doc: &mut Document) -> Outcome {
        let stale = doc.revision != self.revision;
        let name = file_name(&self.update.file);
        let mut open = true;
        let mut outcome = Outcome::Open;
        let mut pairs_changed: Option<Vec<(u32, u32)>> = None;
        let mut refresh = false;
        let screen = ctx.content_rect();
        egui::Window::new("Update from Microsoft Project XML")
            .id(egui::Id::new("xml_update_dialog"))
            .pivot(egui::Align2::CENTER_TOP)
            .default_pos(screen.center_top() + egui::vec2(0.0, 60.0))
            .default_width((screen.width() - 40.0).clamp(400.0, 1000.0))
            .max_height((screen.height() - 80.0).max(300.0))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .show(ctx, |ui| {
                let pal = theme::pal();
                ui.label(RichText::new(format!("Changes in {name}")).strong());
                let how = if self.update.linked {
                    "Values changed only in Project are ticked. Values changed both here and in Project are unticked: tick the ones where Project's value should win. Changes left unticked are not offered again unless Project changes them once more."
                } else {
                    "The plan isn't linked to this file, so PlanCraft can't tell which side changed a value: the file's values are ticked, and tasks only in this plan are kept unless you tick them. Changes left unticked are not offered again."
                };
                ui.label(RichText::new(how).small().color(pal.TEXT_WEAK));
                match (&self.update.linked_to, self.update.linked) {
                    (Some(other), true) => {
                        ui.label(
                            RichText::new(format!(
                                "The plan is linked to {}. This file holds the same plan, so it is compared with what that file held; afterwards the plan is linked to this one.",
                                file_name(other)
                            ))
                            .small()
                            .color(pal.TEXT_WEAK),
                        );
                    }
                    (Some(other), false) => {
                        ui.colored_label(
                            pal.WARN,
                            format!("The plan is linked to {}, and this file holds a different plan. Check the file before applying.", file_name(other)),
                        );
                    }
                    _ => {}
                }
                if stale {
                    ui.horizontal(|ui| {
                        ui.colored_label(pal.WARN, "The plan changed since this list was made.");
                        refresh |= ui.button("Refresh").clicked();
                    });
                }
                if !self.notes.is_empty() {
                    egui::CollapsingHeader::new(format!("What reading the file noted ({})", self.notes.len())).id_salt("xml_update_notes").show(ui, |ui| {
                        egui::ScrollArea::vertical().id_salt("xml_update_notes_scroll").max_height(110.0).show(ui, |ui| {
                            for n in &self.notes {
                                ui.label(RichText::new(format!("• {n}")).small());
                            }
                        });
                    });
                }
                self.pairing(ui, doc, &mut pairs_changed);
                ui.separator();
                self.list(ui, doc, screen.height());
                if let Some(e) = &self.error {
                    ui.colored_label(pal.ERROR, e);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let nothing = self.update.changes.is_empty();
                    let settled = nothing && self.update.linked && self.update.linked_to.is_none();
                    if settled {
                        if ui.button("Close").clicked() {
                            outcome = Outcome::Closed;
                        }
                        return;
                    }
                    let label = if nothing {
                        "Link to This File"
                    } else if self.chosen.is_empty() {
                        "Keep This Plan's Values"
                    } else {
                        "Apply"
                    };
                    let tip = "Takes in the ticked changes as one step (Undo takes them back) and links the plan to the file as it is now: changes left unticked are not offered again";
                    let ready = !stale && self.error.is_none();
                    let button = ui.add_enabled(ready, egui::Button::new(label)).on_hover_text(tip).on_disabled_hover_text("Refresh the list first");
                    if button.clicked() {
                        let (u, chosen) = (&self.update, &self.chosen);
                        outcome = match doc.try_edit("Update from Project XML", ChangeSource::User, |p| p.apply_xml_update(u, chosen)) {
                            Ok(done) => Outcome::Applied(format!("Updated from {name}: {}", done.summary())),
                            Err(e) => Outcome::Failed(format!("Could not update the plan from {name}: {e}")),
                        };
                    }
                    if ui.button("Cancel").clicked() {
                        outcome = Outcome::Closed;
                    }
                });
            });
        if let Some(pairs) = pairs_changed {
            self.redo(doc, pairs);
        } else if refresh {
            let pairs = self.update.pairs.clone();
            self.redo(doc, pairs);
        }
        if !open {
            return Outcome::Closed;
        }
        outcome
    }

    /// Match tasks by hand: each of the file's unmatched tasks (and each already paired) with a
    /// choice of the plan's unmatched tasks; "(a new task)" undoes a pairing.
    fn pairing(&self, ui: &mut egui::Ui, doc: &Document, changed: &mut Option<Vec<(u32, u32)>>) {
        let u = &self.update;
        if u.paired.is_empty() && (u.new_in_file.is_empty() || u.unmatched_here.is_empty()) {
            return;
        }
        let title = format!("Match tasks by hand ({} new in the file, {} matched by hand)", u.new_in_file.len(), u.paired.len());
        egui::CollapsingHeader::new(title).id_salt("xml_update_pairs").default_open(!u.linked).show(ui, |ui| {
            ui.label(
                RichText::new("A task the file names differently can be matched to this plan's task here.")
                    .small()
                    .color(theme::pal().TEXT_WEAK),
            );
            egui::ScrollArea::vertical().id_salt("xml_update_pairs_scroll").max_height(140.0).show(ui, |ui| {
                egui::Grid::new("xml_update_pairs_grid").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                    let rows = u.paired.iter().map(|(f, h)| (f, Some(h))).chain(u.new_in_file.iter().map(|f| (f, None)));
                    for (theirs, ours) in rows {
                        ui.add_sized([260.0, 18.0], egui::Label::new(&theirs.name).truncate());
                        let shown = ours.map_or_else(|| "(a new task)".to_string(), |h| h.name.clone());
                        egui::ComboBox::from_id_salt(("xml_pair", theirs.id)).width(260.0).truncate().selected_text(shown).show_ui(
                            ui,
                            |ui| {
                                let mut pick = |h: Option<u32>| {
                                    let mut pairs: Vec<(u32, u32)> = u.pairs.iter().copied().filter(|(f, _)| *f != theirs.id).collect();
                                    if let Some(h) = h {
                                        pairs.push((theirs.id, h));
                                    }
                                    *changed = Some(pairs);
                                };
                                if ui.selectable_label(ours.is_none(), "(a new task)").clicked() {
                                    pick(None);
                                }
                                for h in ours.into_iter().chain(&u.unmatched_here) {
                                    let here =
                                        doc.project.task(plancraft_core::ids::TaskId(h.id)).map_or(h.name.as_str(), |t| t.name.as_str());
                                    if ui.selectable_label(ours.is_some_and(|o| o.id == h.id), here).clicked() {
                                        pick(Some(h.id));
                                    }
                                }
                            },
                        );
                        ui.end_row();
                    }
                });
            });
        });
    }

    /// The changes, a row each, with All / None / As suggested.
    fn list(&mut self, ui: &mut egui::Ui, doc: &Document, screen_height: f32) {
        let pal = theme::pal();
        let changes = &self.update.changes;
        if changes.is_empty() {
            ui.label("Nothing to take in: the plan already holds what the file holds.");
            return;
        }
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
                ui.colored_label(pal.WARN, format!("{both} changed in both places"));
            }
        });
        let row = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
        // The tick box, then the item, what changed, this plan's value and the file's, sharing
        // the window's width.
        let tick = 24.0;
        let rest = (ui.available_width() - tick - 24.0).max(400.0);
        let [w_item, w_what, w_here, w_file] = [rest * 0.30, rest * 0.20, rest * 0.25, rest * 0.25];
        ui.horizontal(|ui| {
            for (w, h) in [(tick, ""), (w_item, "Item"), (w_what, "What"), (w_here, "This plan"), (w_file, "The file")] {
                cell(ui, w, row, RichText::new(h).strong());
            }
        });
        let height = (screen_height * 0.45).clamp(120.0, 420.0);
        egui::ScrollArea::vertical().id_salt("xml_update_list").max_height(height).auto_shrink([false, true]).show_rows(
            ui,
            row,
            changes.len(),
            |ui, range| {
                for c in changes.get(range).unwrap_or_default() {
                    ui.horizontal(|ui| {
                        let mut on = self.chosen.contains(&c.index);
                        if ui.add_sized([tick, row], egui::Checkbox::without_text(&mut on)).changed() {
                            if on {
                                self.chosen.insert(c.index);
                            } else {
                                self.chosen.remove(&c.index);
                            }
                        }
                        let [item, what, here, there] = texts(c, &self.update, &doc.project);
                        let warn = c.origin == Origin::Both;
                        for (w, text, flag) in [(w_item, item, false), (w_what, what, warn), (w_here, here, false), (w_file, there, false)]
                        {
                            let text = if flag { RichText::new(text).color(pal.WARN) } else { RichText::new(text) };
                            cell(ui, w, row, text).on_hover_ui(|ui| {
                                ui.label(text_of(c, &self.update, &doc.project));
                            });
                        }
                    });
                }
            },
        );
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
        Kind::Plan => "Plan",
        Kind::Calendar => "Calendar",
        Kind::CustomField => "Field",
        Kind::Resource => "Resource",
        Kind::Task => "Task",
        Kind::Assignment => "Assignment",
    }
}

/// A row's item, what changed, this plan's value and the file's.
fn texts(c: &update::Change, u: &Update, here: &Project) -> [String; 4] {
    let item = match (&c.what, c.kind) {
        (What::Outline { .. }, _) => "All tasks".to_string(),
        (_, Kind::Plan) => "Plan".to_string(),
        (_, kind) => format!("{} {}", noun(kind), c.label),
    };
    let what = match (&c.what, c.origin) {
        (What::Field { .. }, Origin::Both) => format!("{} (changed in both)", c.field_title(u, here)),
        (What::Field { .. }, _) => c.field_title(u, here),
        (What::Added, Origin::Both) => "Changed in the file, deleted here".into(),
        (What::Added, _) => "Added in the file".into(),
        (What::Removed, Origin::Both) => "Changed here, not in the file".into(),
        (What::Removed, _) => "Not in the file".into(),
        (What::Outline { moved }, _) => {
            if *moved == 1 {
                "Order and outline (1 task)".into()
            } else {
                format!("Order and outline ({moved} tasks)")
            }
        }
    };
    let (mine, theirs) = match &c.what {
        What::Field { field } => (update::shown(field, c.here.as_ref(), here), update::shown(field, c.file.as_ref(), u.file_plan())),
        What::Added => ("(not in this plan)".into(), "ticked: added to this plan".into()),
        What::Removed => ("ticked: deleted from this plan".into(), "(not in the file)".into()),
        What::Outline { .. } => ("this plan's order".into(), "ticked: the file's order".into()),
    };
    [item, what, mine, theirs]
}

/// The whole change, for the hover text.
fn text_of(c: &update::Change, u: &Update, here: &Project) -> String {
    let [item, what, mine, theirs] = texts(c, u, here);
    let origin = match c.origin {
        Origin::File => "Changed in the file.",
        Origin::Both => "Changed both here and in the file: tick it to take the file's, leave it unticked to keep this plan's.",
        Origin::Unknown => "Which side changed it is not known.",
    };
    format!("{item}: {what}\nThis plan: {mine}\nThe file: {theirs}\n{origin}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use plancraft_core::mspdi;

    fn through_xml(p: &Project) -> Project {
        mspdi::from_xml(&mspdi::to_xml(p).0, "x").unwrap().0
    }

    fn day() -> plancraft_core::dates::Date {
        plancraft_core::dates::ymd(2026, 10, 19).unwrap()
    }

    /// Review: ticks followed provisional ids, so after pairing a task an untick moved to
    /// another new task.
    #[test]
    fn pairing_by_hand_keeps_each_tick_on_its_change_and_can_be_undone() {
        let mut file = Project::new("File", day());
        let theirs = file.add_task("Back-end services", None);
        file.add_task("QA", None);
        file.add_task("Docs", None);
        let mut here = Project::new("Here", day());
        let ours = here.add_task("Backend", None);
        let doc = Document::new(1, here, None);
        let mut w = XmlUpdate::new(&doc, through_xml(&file), "/plans/x.xml", Vec::new()).unwrap();
        let qa = |w: &XmlUpdate| w.update.changes.iter().find(|c| c.label == "QA").unwrap().index;
        let docs = |w: &XmlUpdate| w.update.changes.iter().find(|c| c.label == "Docs").unwrap().index;
        w.chosen.remove(&qa(&w));
        w.redo(&doc, vec![(theirs.0, ours.0)]);
        assert!(!w.chosen.contains(&qa(&w)), "QA stays unticked");
        assert!(w.chosen.contains(&docs(&w)), "Docs stays ticked");
        assert_eq!(w.update.paired.len(), 1);
        assert!(w.update.changes.iter().any(|c| c.label == "Backend" && c.what == What::Field { field: "name".into() }));
        // Undone: the file's task is a new one again.
        w.redo(&doc, Vec::new());
        assert!(w.update.paired.is_empty());
        assert!(w.update.new_in_file.iter().any(|t| t.name == "Back-end services"));
        assert!(!w.chosen.contains(&qa(&w)), "and QA still unticked");
    }

    /// Review: a change ticked as the file's became a conflict when the plan changed the same
    /// value meanwhile, and stayed ticked, so Apply overwrote the newest edit.
    #[test]
    fn a_change_that_becomes_a_conflict_is_unticked() {
        let mut plan = Project::new("Plan", day());
        plan.add_task("One", None);
        let mut here = through_xml(&plan);
        let one = here.tasks[0].id;
        here.project_xml = Some(std::sync::Arc::new(mspdi::update::link_for_import(&here, "/plans/x.xml")));
        let mut file = here.clone();
        file.set_duration(one, 2 * 480, false).unwrap();
        let mut doc = Document::new(1, here, None);
        let mut w = XmlUpdate::new(&doc, through_xml(&file), "/plans/x.xml", Vec::new()).unwrap();
        let duration =
            |w: &XmlUpdate| w.update.changes.iter().find(|c| c.what == What::Field { field: "duration".into() }).unwrap().clone();
        let before = duration(&w);
        assert_eq!(before.origin, Origin::File);
        assert!(w.chosen.contains(&before.index));
        doc.edit_as("Duration", ChangeSource::User, |p| p.set_duration(one, 5 * 480, false)).unwrap().unwrap();
        w.redo(&doc, Vec::new());
        let after = duration(&w);
        assert_eq!(after.origin, Origin::Both);
        assert!(!w.chosen.contains(&after.index), "left for the person to pick");
    }
}
