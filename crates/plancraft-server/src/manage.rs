//! Managing a server from PlanCraft (docs/COLLABORATION.md › Phase 6): admins change who may sign
//! in, and editors add plans to the shared folder. The server checks who asks (`server.rs`); this
//! module makes the changes, refusing anything that would leave the server without an admin or
//! put a plan in place of anything already in the folder.

use std::path::Path;

use plancraft_core::io::{Privacy, write_atomic};

use crate::protocol::{Role, UserChange, UserInfo};
use crate::server::valid_plan_name;
use crate::users::{NewPassword, Users, plan_key};

/// Most plans in a folder: adding more is refused (the server lists no more than this).
pub const MAX_PLANS: usize = 10_000;

/// Refused for anyone but an admin of the whole folder.
pub const ONLY_ADMINS: &str = "only admins can manage people on this server";

/// Text from the network, safe to show or log: no control characters, cut short.
pub fn printable(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// The list admins see: names, roles and rules, never a password's hash.
pub fn user_infos(users: &Users) -> Vec<UserInfo> {
    users.list().iter().map(|u| UserInfo { name: u.name.clone(), role: u.role, plans: u.plans.clone() }).collect()
}

/// The plan files directly in `folder`, as the server lists them, by name.
pub fn plan_names(folder: &Path) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut names: Vec<String> = dir
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_plan_name(n))
        .take(MAX_PLANS)
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// The new password a change sets, checked and hashed (Argon2id takes a moment: done before the
/// users file is locked, and by the caller's gate).
pub fn hash_for(change: &UserChange) -> Result<Option<NewPassword>, String> {
    match change {
        UserChange::Add { password, .. } | UserChange::Password { password, .. } => NewPassword::new(&password.0).map(Some),
        UserChange::Role { .. } | UserChange::ClearPlan { .. } | UserChange::Remove { .. } => Ok(None),
    }
}

/// Makes `change` to the users file at `path` on behalf of `admin`, with the password hashed by
/// [`hash_for`]. Returns what it did. Nothing is saved when `admin` is no longer an admin in the
/// file as it is now (someone else took that away a moment ago), or when the change would leave
/// no admin: then nobody could manage people from PlanCraft any more.
pub fn change_users(path: &Path, admin: &str, change: &UserChange, hashed: Option<&NewPassword>) -> Result<String, String> {
    Users::change(path, |users| {
        if !users.get(admin).is_some_and(|u| u.role == Role::Admin) {
            return Err(ONLY_ADMINS.into());
        }
        let did = apply(users, change, hashed)?;
        if !users.list().iter().any(|u| u.role == Role::Admin) {
            return Err("a server needs at least one admin: make someone else an admin first".into());
        }
        Ok(did)
    })
    .map_err(|e| printable(&e, 300))
}

/// `name` as the users file spells it (as typed when there is no such user).
fn spelled(users: &Users, name: &str) -> String {
    printable(users.get(name).map_or(name.trim(), |u| u.name.as_str()), 80)
}

fn apply(users: &mut Users, change: &UserChange, hashed: Option<&NewPassword>) -> Result<String, String> {
    let missing = || "the new password is missing".to_string();
    match change {
        UserChange::Add { name, role, .. } => {
            users.add_with(name, hashed.ok_or_else(missing)?, *role)?;
            Ok(format!("Added {} ({}).", spelled(users, name), role.name()))
        }
        UserChange::Password { name, .. } => {
            users.set_password_with(name, hashed.ok_or_else(missing)?)?;
            Ok(format!("Changed the password of {}.", spelled(users, name)))
        }
        UserChange::Role { name, role, plan: None } => {
            users.set_role(name, *role, None)?;
            Ok(format!("{} is now {}.", spelled(users, name), role.name()))
        }
        UserChange::Role { name, role, plan: Some(plan) } => {
            // As `plancraft-server user role --plan`: a rule names a plan as the folder lists it.
            if !valid_plan_name(plan) {
                return Err(format!(
                    "'{}' is not a plan's file name: give it as the server lists it, e.g. 'Office move.plancraft'",
                    printable(plan, 80)
                ));
            }
            users.set_role(name, *role, Some(plan))?;
            Ok(format!("{} is now {} for {plan}.", spelled(users, name), role.name()))
        }
        UserChange::ClearPlan { name, plan } => {
            users.clear_plan_role(name, plan)?;
            Ok(format!("{} has the same access to {} as to the other plans again.", spelled(users, name), printable(plan, 80)))
        }
        UserChange::Remove { name } => {
            let shown = spelled(users, name);
            users.remove(name)?;
            Ok(format!("Removed {shown}."))
        }
    }
}

/// A plan from the network, read and ready to add to the folder ([`PlanToAdd::read`], then
/// [`PlanToAdd::put`]).
pub struct PlanToAdd {
    /// As the server saves plans.
    text: String,
    pub tasks: usize,
    /// What reading it changed (values out of range, clamped), for the log.
    pub notes: Vec<String>,
}

impl std::fmt::Debug for PlanToAdd {
    // Never the whole plan: it may be tens of megabytes.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanToAdd").field("tasks", &self.tasks).field("notes", &self.notes).finish_non_exhaustive()
    }
}

impl PlanToAdd {
    /// Reads `plan`, to add as `name`, as any file is read (hostile: limits apply); it may save at
    /// `max_bytes` at most. Done before additions take turns: a large plan takes a moment.
    pub fn read(name: &str, plan: &str, max_bytes: usize) -> Result<PlanToAdd, String> {
        if !valid_plan_name(name) {
            return Err(format!(
                "'{}' cannot be a plan's name on the server: it needs to end in .plancraft, without folders, and not start with a dot",
                printable(name, 80)
            ));
        }
        let (project, notes) =
            plancraft_core::io::from_json_with_notes(plan, Path::new(name)).map_err(|e| format!("the plan could not be read: {e}"))?;
        let text = plancraft_core::io::to_json(&project).map_err(|e| format!("the plan could not be saved: {e}"))?;
        if text.len() > max_bytes {
            return Err(format!(
                "{name} is too large to share: it saves at {} MB, and a shared plan may hold at most {} MB",
                text.len() / (1024 * 1024),
                max_bytes / (1024 * 1024)
            ));
        }
        Ok(PlanToAdd { text, tasks: project.tasks.len(), notes })
    }

    /// Puts the plan in `folder` as `name`, never in place of anything there: not over a file,
    /// folder or link of that name, nor of a name differing only in case or Unicode form (one
    /// plan's rules would cover both, and the Mac and Windows take them for one file), nor where a
    /// journal of a plan by that name was left (the server would take its changes for this
    /// plan's). The caller makes sure no other addition runs at the same time.
    pub fn put(&self, folder: &Path, name: &str) -> Result<(), String> {
        if !valid_plan_name(name) {
            return Err(format!("'{}' cannot be a plan's name on the server", printable(name, 80)));
        }
        let key = plan_key(name);
        let mut plans = 0usize;
        let dir = std::fs::read_dir(folder).map_err(|e| format!("cannot read the shared folder: {e}"))?;
        for entry in dir.filter_map(Result::ok) {
            let Ok(existing) = entry.file_name().into_string() else { continue };
            if plan_key(&existing) == key {
                return Err(format!("there is already a plan named {} on the server", printable(&existing, 80)));
            }
            if valid_plan_name(&existing) {
                plans += 1;
            }
        }
        if plans >= MAX_PLANS {
            return Err(format!("the server already shares {MAX_PLANS} plans, the most it lists"));
        }
        let path = folder.join(name);
        if crate::journal::path_for(&path).is_some_and(|j| std::fs::symlink_metadata(j).is_ok()) {
            return Err(format!(
                "a plan named {name} was shared from this folder before, and its journal is still there: choose another name, or \
                 ask whoever runs the server to remove the journal"
            ));
        }
        // An empty file takes the name first: `create_new` never replaces anything, also on
        // network shares without hard links. The plan then replaces it in one step, so a crash
        // leaves the whole plan or an empty file, never half a plan.
        create_placeholder(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!("there is already a plan named {name} on the server"),
            _ => format!("cannot add {name}: {e}"),
        })?;
        if let Err(e) = write_atomic(&path, self.text.as_bytes(), Privacy::NoLinks) {
            // The empty file this made, and nothing else.
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == 0) {
                let _ = std::fs::remove_file(&path);
            }
            return Err(format!("cannot save {name}: {e}"));
        }
        Ok(())
    }
}

/// A new, empty file readable by its owner only (as every new plan file), never one that exists
/// (a link planted there included).
fn create_placeholder(path: &Path) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Secret;

    /// Reads and adds a plan, as the server does.
    fn add_plan(folder: &Path, name: &str, plan: &str, max_bytes: usize) -> Result<PlanToAdd, String> {
        let to_add = PlanToAdd::read(name, plan, max_bytes)?;
        to_add.put(folder, name)?;
        Ok(to_add)
    }

    fn plan_text() -> String {
        let p = plancraft_core::sample::demo_project(plancraft_core::dates::ymd(2026, 1, 5).unwrap());
        serde_json::to_string(&p).unwrap()
    }

    #[test]
    fn a_plan_is_added_but_never_over_anything() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let added = add_plan(folder, "Office move.plancraft", &plan_text(), usize::MAX).unwrap();
        assert!(added.tasks > 0);
        let back = plancraft_core::io::load(folder.join("Office move.plancraft")).unwrap();
        assert_eq!(back.tasks.len(), added.tasks);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(folder.join("Office move.plancraft")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "a new plan file is its owner's only");
        }
        let before = std::fs::read(folder.join("Office move.plancraft")).unwrap();
        for taken in ["Office move.plancraft", "OFFICE MOVE.plancraft", "office move.PLANCRAFT"] {
            let e = add_plan(folder, taken, &plan_text(), usize::MAX).unwrap_err();
            assert!(e.contains("already a plan named Office move.plancraft"), "{taken}: {e}");
        }
        assert_eq!(std::fs::read(folder.join("Office move.plancraft")).unwrap(), before, "never replaced");
        // One name in two Unicode forms (the Mac stores the decomposed one).
        add_plan(folder, "Caf\u{e9}.plancraft", &plan_text(), usize::MAX).unwrap();
        assert!(add_plan(folder, "Cafe\u{301}.plancraft", &plan_text(), usize::MAX).is_err());
        // Not over a folder of that name either, nor where an old journal of the name was left.
        std::fs::create_dir(folder.join("Folder.plancraft")).unwrap();
        assert!(add_plan(folder, "folder.plancraft", &plan_text(), usize::MAX).is_err());
        std::fs::write(folder.join(".Old.plancraft.journal"), "{}\n").unwrap();
        assert!(add_plan(folder, "Old.plancraft", &plan_text(), usize::MAX).unwrap_err().contains("journal"));
        assert!(!folder.join("Old.plancraft").exists());
        #[cfg(unix)]
        {
            // A link planted under the name is never written through.
            let target = folder.join("elsewhere.txt");
            std::fs::write(&target, "mine").unwrap();
            std::os::unix::fs::symlink(&target, folder.join("Linked.plancraft")).unwrap();
            assert!(add_plan(folder, "Linked.plancraft", &plan_text(), usize::MAX).is_err());
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "mine");
        }
    }

    #[test]
    fn odd_names_and_plans_are_refused_and_leave_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        for bad in ["", ".hidden.plancraft", "../up.plancraft", "sub/plan.plancraft", "plan.txt", "a\nb.plancraft"] {
            assert!(add_plan(folder, bad, &plan_text(), usize::MAX).is_err(), "{bad:?}");
        }
        for junk in ["", "{", "null", "{\"format\":\"something else\"}", "[1,2,3]"] {
            assert!(add_plan(folder, "Junk.plancraft", junk, usize::MAX).is_err(), "{junk:?}");
        }
        let e = add_plan(folder, "Big.plancraft", &plan_text(), 1024).unwrap_err();
        assert!(e.contains("too large"), "{e}");
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0, "nothing was left behind");
    }

    fn admin_and_editor(path: &Path) {
        let mut users = Users::load(path).unwrap();
        users.add("ana", "correct horse", Role::Admin).unwrap();
        users.add("ben", "correct horse", Role::Editor).unwrap();
        users.save().unwrap();
    }

    #[test]
    fn what_admins_see_never_holds_a_hash() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("users.json");
        admin_and_editor(&path);
        let text = serde_json::to_string(&user_infos(&Users::load(&path).unwrap())).unwrap();
        assert!(text.contains("ana") && !text.contains("argon2"), "{text}");
    }

    #[test]
    fn an_admin_changes_people_but_never_leaves_no_admin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("users.json");
        admin_and_editor(&path);
        let add = UserChange::Add { name: "Cleo".into(), password: Secret("battery staple".into()), role: Role::Viewer };
        let hashed = hash_for(&add).unwrap();
        assert_eq!(change_users(&path, "ANA", &add, hashed.as_ref()).unwrap(), "Added Cleo (viewer).");
        let rule = UserChange::Role { name: "cleo".into(), role: Role::None, plan: Some("Secret.plancraft".into()) };
        assert_eq!(change_users(&path, "ana", &rule, None).unwrap(), "Cleo is now none for Secret.plancraft.");
        let bad_rule = UserChange::Role { name: "cleo".into(), role: Role::None, plan: Some("../x".into()) };
        assert!(change_users(&path, "ana", &bad_rule, None).is_err());
        let clear = UserChange::ClearPlan { name: "cleo".into(), plan: "SECRET.plancraft".into() };
        change_users(&path, "ana", &clear, None).unwrap();
        assert!(Users::load(&path).unwrap().get("cleo").unwrap().plans.is_empty());

        // Only an admin, as the file has them now.
        let promote = UserChange::Role { name: "ben".into(), role: Role::Admin, plan: None };
        assert_eq!(change_users(&path, "ben", &promote, None).unwrap_err(), ONLY_ADMINS);
        assert_eq!(change_users(&path, "nobody", &promote, None).unwrap_err(), ONLY_ADMINS);
        // The last admin stays one.
        for last in [UserChange::Remove { name: "ana".into() }, UserChange::Role { name: "ana".into(), role: Role::Editor, plan: None }] {
            assert!(change_users(&path, "ana", &last, None).unwrap_err().contains("at least one admin"));
        }
        assert_eq!(Users::load(&path).unwrap().get("ana").unwrap().role, Role::Admin, "nothing was saved");
        // With a second admin, the first may step down.
        change_users(&path, "ana", &promote, None).unwrap();
        change_users(&path, "ana", &UserChange::Role { name: "ana".into(), role: Role::Editor, plan: None }, None).unwrap();
        assert_eq!(change_users(&path, "ana", &UserChange::Remove { name: "cleo".into() }, None).unwrap_err(), ONLY_ADMINS);
        assert_eq!(change_users(&path, "ben", &UserChange::Remove { name: "cleo".into() }, None).unwrap(), "Removed Cleo.");

        // A new password is checked before anything else.
        let short = UserChange::Password { name: "ana".into(), password: Secret("short".into()) };
        assert!(hash_for(&short).is_err());
        let fine = UserChange::Password { name: "ana".into(), password: Secret("new horse battery".into()) };
        let hashed = hash_for(&fine).unwrap();
        change_users(&path, "ben", &fine, hashed.as_ref()).unwrap();
        assert!(Users::load(&path).unwrap().verify("ana", "new horse battery").is_some());
        // Names from the network are made printable in what is said.
        let odd = UserChange::Remove { name: "\u{1b}[31mnobody".into() };
        let e = change_users(&path, "ben", &odd, None).unwrap_err();
        assert!(!e.chars().any(char::is_control), "{e:?}");
    }
}
