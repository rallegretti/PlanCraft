//! The people who may sign in to a PlanCraft Server, with forms to add someone, change a role or
//! password, set access to single plans, and remove someone (asked twice).
//!
//! Shared by *Share Folder*, which changes the users file on this computer, and *Open from Server
//! › Manage People*, which asks the server (an admin signed in from their own PlanCraft). The
//! window that shows it makes the changes and says how they went; this only draws and collects
//! what was typed. Passwords typed here are not kept once their change is made.

use egui::RichText;
use plancraft_server::protocol::{Role, Secret, UserChange, UserInfo};

use crate::theme;

/// The part of the window a change was typed into: cleared once the change is made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Form {
    None,
    Add,
    Password,
    Rule,
    /// Someone was removed: forms naming them go too.
    Removed(String),
}

impl Form {
    pub fn of(change: &UserChange) -> Form {
        match change {
            UserChange::Add { .. } => Form::Add,
            UserChange::Password { .. } => Form::Password,
            UserChange::Role { plan: Some(_), .. } => Form::Rule,
            UserChange::Remove { name } => Form::Removed(name.clone()),
            UserChange::Role { plan: None, .. } | UserChange::ClearPlan { .. } => Form::None,
        }
    }
}

/// What the window says while `change` is made.
pub fn describe(change: &UserChange) -> String {
    match change {
        UserChange::Add { name, .. } => format!("Adding {name}…"),
        UserChange::Password { name, .. } => format!("Changing {name}'s password…"),
        UserChange::Role { name, plan: None, .. } => format!("Changing {name}'s role…"),
        UserChange::Role { name, plan: Some(plan), .. } | UserChange::ClearPlan { name, plan } => {
            format!("Changing {name}'s access to {plan}…")
        }
        UserChange::Remove { name } => format!("Removing {name}…"),
    }
}

pub fn role_label(role: Role) -> &'static str {
    match role {
        Role::None => "No access",
        Role::Viewer => "Viewer",
        Role::Editor => "Editor",
        Role::Admin => "Admin",
    }
}

pub fn role_combo(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, role: &mut Role, with_none: bool, enabled: bool) -> bool {
    let before = *role;
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt(id).selected_text(role_label(*role)).width(96.0).show_ui(ui, |ui| {
            let roles: &[Role] =
                if with_none { &[Role::None, Role::Viewer, Role::Editor, Role::Admin] } else { &[Role::Viewer, Role::Editor, Role::Admin] };
            for r in roles {
                ui.selectable_value(role, *r, role_label(*r));
            }
        });
    });
    *role != before
}

/// What was typed into the list's forms.
pub struct PeopleForm {
    pub new_name: String,
    pub new_password: String,
    pub new_role: Role,
    /// Someone whose password is being changed, and the new one.
    pub password_for: Option<(String, String)>,
    /// Someone the person asked to remove (asked again before it happens).
    pub remove_asked: Option<String>,
    /// A rule for one plan being set: who, the plan and the role.
    pub new_rule: Option<(String, String, Role)>,
    /// The plans offered for that rule, looked up when it was started.
    rule_plans: Vec<String>,
}

impl Default for PeopleForm {
    fn default() -> Self {
        PeopleForm {
            new_name: String::new(),
            new_password: String::new(),
            new_role: Role::Editor,
            password_for: None,
            remove_asked: None,
            new_rule: None,
            rule_plans: Vec::new(),
        }
    }
}

impl PeopleForm {
    /// The change typed into `form` was made: that form is cleared, and only that one (someone
    /// half-way through adding a person keeps what they typed when they change another person's
    /// role meanwhile).
    pub fn done(&mut self, form: &Form) {
        match form {
            Form::Add => {
                self.new_name.clear();
                self.new_password.clear();
            }
            Form::Password => self.password_for = None,
            Form::Rule => self.new_rule = None,
            Form::Removed(name) => {
                let gone = |n: &String| n.trim().eq_ignore_ascii_case(name.trim());
                if self.password_for.as_ref().is_some_and(|(n, _)| gone(n)) {
                    self.password_for = None;
                }
                if self.new_rule.as_ref().is_some_and(|(n, _, _)| gone(n)) {
                    self.new_rule = None;
                }
            }
            Form::None => {}
        }
    }

    /// Draws the list and its forms; `id` keeps two windows' lists apart. `plans` gives the
    /// plans to offer when a rule for one plan is started. Returns a change to make.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        users: &[UserInfo],
        busy: bool,
        plans: &mut dyn FnMut() -> Vec<String>,
    ) -> Option<UserChange> {
        let mut op: Option<UserChange> = None;
        egui::ScrollArea::vertical().id_salt((id, "people_scroll")).max_height(280.0).show(ui, |ui| {
            egui::Grid::new((id, "people")).num_columns(3).spacing([10.0, 6.0]).striped(true).show(ui, |ui| {
                for u in users {
                    ui.label(&u.name);
                    let mut role = u.role;
                    if role_combo(ui, (id, "role", &u.name), &mut role, false, !busy) {
                        op = Some(UserChange::Role { name: u.name.clone(), role, plan: None });
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!busy, egui::Button::new("Password…").small()).clicked() {
                            self.password_for = Some((u.name.clone(), String::new()));
                        }
                        if ui
                            .add_enabled(!busy, egui::Button::new("Plans…").small())
                            .on_hover_text("Other access to single plans")
                            .clicked()
                        {
                            self.rule_plans = plans();
                            self.new_rule = Some((u.name.clone(), self.rule_plans.first().cloned().unwrap_or_default(), Role::None));
                        }
                        if self.remove_asked.as_deref() == Some(u.name.as_str()) {
                            if ui
                                .add_enabled(!busy, egui::Button::new(RichText::new("Remove for good").color(theme::pal().ERROR)).small())
                                .clicked()
                            {
                                op = Some(UserChange::Remove { name: u.name.clone() });
                                self.remove_asked = None;
                            }
                            if ui.small_button("Keep").clicked() {
                                self.remove_asked = None;
                            }
                        } else if ui.add_enabled(!busy, egui::Button::new("Remove").small()).clicked() {
                            self.remove_asked = Some(u.name.clone());
                        }
                    });
                    ui.end_row();
                    for (plan, role) in &u.plans {
                        ui.label(RichText::new(format!("    {plan}")).small().color(theme::pal().TEXT_WEAK));
                        ui.label(RichText::new(role_label(*role)).small());
                        if ui.add_enabled(!busy, egui::Button::new("Same as other plans").small()).clicked() {
                            op = Some(UserChange::ClearPlan { name: u.name.clone(), plan: plan.clone() });
                        }
                        ui.end_row();
                    }
                }
            });
        });
        if let Some((name, password)) = self.password_for.as_mut() {
            ui.add_space(4.0);
            let name = name.clone();
            let mut submit = false;
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.label(format!("New password for {name}:"));
                let r = ui.add_enabled(!busy, egui::TextEdit::singleline(password).password(true).desired_width(160.0));
                submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                submit |= ui.add_enabled(!busy && !password.is_empty(), egui::Button::new("Change")).clicked();
                cancel = ui.button("Cancel").clicked();
            });
            if submit && !password.is_empty() {
                op = Some(UserChange::Password { name, password: Secret(password.clone()) });
            } else if cancel {
                self.password_for = None;
            }
        }
        if let Some((name, plan, role)) = self.new_rule.as_mut() {
            ui.add_space(4.0);
            let mut add = false;
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.label(format!("{name} for"));
                ui.add_enabled_ui(!busy, |ui| {
                    if self.rule_plans.is_empty() {
                        ui.add(egui::TextEdit::singleline(plan).hint_text("Plan.plancraft").desired_width(160.0));
                    } else {
                        egui::ComboBox::from_id_salt((id, "rule_plan")).selected_text(plan.as_str()).width(180.0).show_ui(ui, |ui| {
                            for p in &self.rule_plans {
                                ui.selectable_value(plan, p.clone(), p);
                            }
                        });
                    }
                });
                ui.label("is");
                role_combo(ui, (id, "rule_role"), role, true, !busy);
                let valid = plancraft_server::server::valid_plan_name(plan);
                add = ui.add_enabled(!busy && valid, egui::Button::new("Set")).clicked();
                cancel = ui.button("Cancel").clicked();
            });
            if add {
                op = Some(UserChange::Role { name: name.clone(), role: *role, plan: Some(plan.clone()) });
            } else if cancel {
                self.new_rule = None;
            }
        }
        ui.add_space(6.0);
        let mut submit = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Add:");
            ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.new_name).hint_text("Name").desired_width(120.0));
            let r = ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut self.new_password).hint_text("Password").password(true).desired_width(130.0),
            );
            submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let mut role = self.new_role;
            if role_combo(ui, (id, "new_role"), &mut role, false, !busy) {
                self.new_role = role;
            }
            submit |= ui
                .add_enabled(!busy && !self.new_name.trim().is_empty() && !self.new_password.is_empty(), egui::Button::new("Add"))
                .clicked();
        });
        if submit && !self.new_name.trim().is_empty() && !self.new_password.is_empty() && op.is_none() {
            op = Some(UserChange::Add {
                name: self.new_name.trim().to_string(),
                password: Secret(self.new_password.clone()),
                role: self.new_role,
            });
        }
        ui.label(
            RichText::new(format!(
                "Passwords need at least {} characters. Viewers open plans; editors also change them and add plans; admins also \
                 manage people from their own PlanCraft. Changes apply at once, also to people signed in now.",
                plancraft_server::users::MIN_PASSWORD_CHARS
            ))
            .small()
            .color(theme::pal().TEXT_WEAK),
        );
        op
    }
}

/// A change being made (with a spinner), or what the last one said.
pub fn status(ui: &mut egui::Ui, busy: Option<&str>, note: Option<&Result<String, String>>) {
    if let Some(what) = busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(what);
        });
    }
    match note {
        Some(Ok(t)) => {
            ui.colored_label(theme::pal().OK, t.as_str());
        }
        Some(Err(e)) => {
            ui.colored_label(theme::pal().ERROR, e.as_str());
        }
        None => {}
    }
}
