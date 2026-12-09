#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Managing a real server from PlanCraft over the network: admins manage people, everyone changes
//! their own password, editors add plans (docs/COLLABORATION.md › Phase 6).

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use plancraft_core::dates::ymd;
use plancraft_core::model::Project;
use plancraft_core::sample::demo_project;
use plancraft_server::client::{Client, ClientError};
use plancraft_server::protocol::{CatchUp, ClientId, ClientMsg, Features, Role, Secret, ServerMsg, UserChange};
use plancraft_server::server::{self, Running};
use plancraft_server::users::Users;

/// The common setup, with ada as an admin.
fn admin_setup() -> Setup {
    let s = setup();
    Users::change(&server::users_path(&s.config), |u| u.add("ada", PASSWORD, Role::Admin)).unwrap();
    s
}

/// A server whose log lines are kept, to look at.
fn start_logged(s: &Setup) -> (Running, Arc<Mutex<Vec<String>>>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let mut o = s.options();
    let kept = Arc::clone(&lines);
    o.log = Arc::new(move |line: &str| kept.lock().unwrap().push(line.to_string()));
    (server::start(o).unwrap(), lines)
}

fn plan() -> Project {
    demo_project(ymd(2026, 1, 5).unwrap())
}

/// The message of a refused request.
fn refusal<T: std::fmt::Debug>(r: Result<T, ClientError>) -> String {
    match r {
        Err(ClientError::Refused(m) | ClientError::Temporary(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn add(name: &str, password: &str, role: Role) -> UserChange {
    UserChange::Add { name: name.into(), password: Secret(password.into()), role }
}

#[test]
fn the_server_says_what_it_offers_and_each_persons_role() {
    let s = admin_setup();
    let server = s.start();
    let c = connect(&server);
    assert_eq!(c.features, Features::ALL);
    for (user, role) in [("ada", Role::Admin), ("ana", Role::Editor), ("vic", Role::Viewer)] {
        let mut c = connect(&server);
        c.login(user, PASSWORD).unwrap();
        assert_eq!(c.role, role, "{user}");
    }
    server.stop();
}

#[test]
fn an_admin_manages_people_from_plancraft() {
    let s = admin_setup();
    let (server, log) = start_logged(&s);
    let mut ada = signed_in(&server, "ada");
    let list = ada.users().unwrap();
    let names: Vec<&str> = list.users.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["ana", "ben", "vic", "eve", "ada"]);
    assert_eq!(list.users[3].plans.get("Secret.plancraft"), Some(&Role::None), "rules for single plans are shown");
    assert_eq!(list.plans, ["Plan.plancraft", "Secret.plancraft"], "the folder's plans, not its other files");

    // Added: cleo signs in with the password the admin gave.
    let list = ada.change_user(add("cleo", "battery staple", Role::Viewer)).unwrap();
    assert_eq!(list.done.as_deref(), Some("Added cleo (viewer)."));
    assert!(list.users.iter().any(|u| u.name == "cleo" && u.role == Role::Viewer));
    let mut cleo = connect(&server);
    cleo.login("cleo", "battery staple").unwrap();
    assert_eq!(cleo.role, Role::Viewer);
    assert_eq!(cleo.list().unwrap().len(), 2);

    // A rule for one plan applies at once, to people signed in now too.
    ada.change_user(UserChange::Role { name: "cleo".into(), role: Role::None, plan: Some("Secret.plancraft".into()) }).unwrap();
    let plans: Vec<String> = cleo.list().unwrap().into_iter().map(|p| p.name).collect();
    assert_eq!(plans, ["Plan.plancraft"]);
    ada.change_user(UserChange::ClearPlan { name: "cleo".into(), plan: "secret.PLANCRAFT".into() }).unwrap();
    assert_eq!(cleo.list().unwrap().len(), 2);
    let list = ada.change_user(UserChange::Role { name: "CLEO".into(), role: Role::Editor, plan: None }).unwrap();
    assert_eq!(list.done.as_deref(), Some("cleo is now editor."));

    // A new password: the old one no longer signs in.
    ada.change_user(UserChange::Password { name: "cleo".into(), password: Secret("correct battery".into()) }).unwrap();
    assert!(connect(&server).login("cleo", "battery staple").is_err());
    connect(&server).login("cleo", "correct battery").unwrap();
    let too_short = ada.change_user(UserChange::Password { name: "cleo".into(), password: Secret("short".into()) });
    assert!(refusal(too_short).contains("at least 8"));
    assert!(refusal(ada.change_user(add("cleo", "another horse", Role::Viewer))).contains("already a user"));

    // Removed while in a plan: shut out at once.
    let mut open = connect(&server);
    open.login("cleo", "correct battery").unwrap();
    open.open("Plan.plancraft", ClientId::new(), None, None).unwrap();
    let list = ada.change_user(UserChange::Remove { name: "cleo".into() }).unwrap();
    assert_eq!(list.done.as_deref(), Some("Removed cleo."));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match open.recv() {
            Ok(ServerMsg::Closing { for_good: true, .. }) | Err(_) => break,
            Ok(_) => assert!(Instant::now() < deadline, "cleo was not shut out"),
        }
    }
    assert!(connect(&server).login("cleo", "correct battery").is_err());

    // The log says who changed what, and never a password.
    let lines = log.lock().unwrap().join("\n");
    assert!(lines.contains("ada changed who may sign in: Added cleo (viewer)."), "{lines}");
    assert!(lines.contains("ada changed who may sign in: Removed cleo."), "{lines}");
    for secret in ["battery staple", "correct battery", "argon2"] {
        assert!(!lines.contains(secret), "{secret} in the log");
    }
    server.stop();
}

#[test]
fn only_admins_manage_people_and_one_always_stays() {
    let s = admin_setup();
    let server = s.start();
    let mut ana = signed_in(&server, "ana");
    let mut vic = signed_in(&server, "vic");
    for c in [&mut ana, &mut vic] {
        assert!(matches!(c.users(), Err(ClientError::Refused(m)) if m.contains("only admins")));
        assert!(matches!(c.change_user(add("mal", "correct horse", Role::Admin)), Err(ClientError::Refused(_))));
    }
    let mut ada = signed_in(&server, "ada");
    // The last admin cannot step down or be removed.
    for last in [UserChange::Role { name: "ada".into(), role: Role::Editor, plan: None }, UserChange::Remove { name: "ada".into() }] {
        assert!(refusal(ada.change_user(last)).contains("at least one admin"));
    }
    // ana becomes an admin: on the connection she signed in with before, too.
    ada.change_user(UserChange::Role { name: "ana".into(), role: Role::Admin, plan: None }).unwrap();
    assert_eq!(ana.users().unwrap().users.len(), 5);
    // Now ada may step down, and from then on she manages nobody.
    ada.change_user(UserChange::Role { name: "ada".into(), role: Role::Editor, plan: None }).unwrap();
    assert!(matches!(ada.users(), Err(ClientError::Refused(_))));
    // ana removes herself... no: she is the last admin now.
    assert!(refusal(ana.change_user(UserChange::Remove { name: "ana".into() })).contains("at least one admin"));
    // A plan opened on the connection: management is for connections without one.
    let mut in_plan = signed_in(&server, "ana");
    in_plan.open("Plan.plancraft", ClientId::new(), None, None).unwrap();
    in_plan.send(&ClientMsg::Users).unwrap();
    loop {
        match in_plan.recv().unwrap() {
            ServerMsg::People { .. } => continue,
            ServerMsg::Error { message, .. } => {
                assert!(message.contains("already has a plan open"), "{message}");
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    server.stop();
}

#[test]
fn people_change_their_own_password() {
    let s = admin_setup();
    let (server, log) = start_logged(&s);
    let mut vic = signed_in(&server, "vic");
    assert!(refusal(vic.change_password(PASSWORD, "short")).contains("at least 8"));
    assert!(refusal(vic.change_password("not my password", "brand new horse")).contains("current password is wrong"));
    vic.change_password(PASSWORD, "brand new horse").unwrap();
    assert!(connect(&server).login("vic", PASSWORD).is_err());
    connect(&server).login("vic", "brand new horse").unwrap();
    let lines = log.lock().unwrap().join("\n");
    assert!(lines.contains("vic changed their password"), "{lines}");
    assert!(!lines.contains("brand new horse"));
    server.stop();
}

#[test]
fn guessing_the_current_password_is_as_slow_as_signing_in() {
    let s = admin_setup();
    let server = s.start();
    let mut eve = signed_in(&server, "eve");
    let answers: Vec<String> = (0..7).map(|_| refusal(eve.change_password("a guess, wrong", "brand new horse"))).collect();
    assert!(answers.iter().take(5).all(|a| a.contains("current password is wrong")), "{answers:?}");
    assert!(answers.last().unwrap().contains("too many wrong passwords"), "{answers:?}");
    server.stop();
}

#[test]
fn editors_add_plans_that_others_then_open() {
    let s = admin_setup();
    let (server, log) = start_logged(&s);
    let mut ana = signed_in(&server, "ana");
    assert_eq!(ana.add_plan("Office move.plancraft", &plan()).unwrap(), "Office move.plancraft");
    let on_disk = plancraft_core::io::load(s.folder.join("Office move.plancraft")).unwrap();
    assert_eq!(on_disk.tasks.len(), plan().tasks.len());
    // Listed for everyone with access, and it opens.
    let mut ben = signed_in(&server, "ben");
    assert!(ben.list().unwrap().iter().any(|p| p.name == "Office move.plancraft"));
    let opened = ben.open("Office move.plancraft", ClientId::new(), None, None).unwrap();
    let CatchUp::Snapshot { snapshot } = opened.catch_up else { panic!() };
    assert!(snapshot.plan.contains(&plan().tasks[0].name));
    assert!(log.lock().unwrap().iter().any(|l| l.starts_with("ana added the plan Office move.plancraft")));

    // Never over a plan that is there, in any case.
    for taken in ["Office move.plancraft", "OFFICE MOVE.plancraft", "Plan.plancraft"] {
        assert!(refusal(ana.add_plan(taken, &plan())).contains("already a plan named"), "{taken}");
    }
    for bad in ["../Escape.plancraft", ".hidden.plancraft", "plan.txt", "sub/x.plancraft"] {
        assert!(refusal(ana.add_plan(bad, &plan())).contains("cannot be a plan's name"), "{bad}");
    }
    // A plan that is no plan.
    ana.send(&ClientMsg::AddPlan { name: "Junk.plancraft".into(), plan: "{\"format\":".into() }).unwrap();
    assert!(matches!(ana.recv().unwrap(), ServerMsg::Error { message, .. } if message.contains("could not be read")));
    assert!(!s.folder.join("Junk.plancraft").exists());

    // Viewers add nothing; nor does someone kept out of that name by a rule.
    let mut vic = signed_in(&server, "vic");
    assert!(refusal(vic.add_plan("Mine.plancraft", &plan())).contains("only editors and admins"));
    let mut eve = signed_in(&server, "eve");
    Users::change(&server::users_path(&s.config), |u| u.set_role("eve", Role::Viewer, Some("Kept.plancraft"))).unwrap();
    assert!(refusal(eve.add_plan("kept.plancraft", &plan())).contains("may not add"));
    // An editor made a viewer since signing in adds nothing either.
    Users::change(&server::users_path(&s.config), |u| u.set_role("eve", Role::Viewer, None)).unwrap();
    assert!(refusal(eve.add_plan("Other.plancraft", &plan())).contains("only editors and admins"));

    // A plan shared now whose file was taken away by hand: not added under its name, as the
    // server would save the shared plan there.
    let mut in_it = signed_in(&server, "ben");
    in_it.open("Plan.plancraft", ClientId::new(), None, None).unwrap();
    std::fs::remove_file(s.folder.join("Plan.plancraft")).unwrap();
    assert!(refusal(ana.add_plan("Plan.plancraft", &plan())).contains("already a plan named"));
    server.stop();
}

#[test]
fn adding_plans_is_rationed_per_person() {
    let s = admin_setup();
    let server = s.start();
    let mut ana = signed_in(&server, "ana");
    let small = Project::new("Small", ymd(2026, 1, 5).unwrap());
    for i in 0..20 {
        ana.add_plan(&format!("Plan {i}.plancraft"), &small).unwrap();
    }
    assert!(refusal(ana.add_plan("One more.plancraft", &small)).contains("try again in a minute"));
    // Refused tries use nothing up, and others are not held back.
    signed_in(&server, "ben").add_plan("Ben's.plancraft", &small).unwrap();
    server.stop();
}

/// An admin's own connection is not special: a frame the size of a plan is read only from
/// editors and admins, the rest are cut off before it is read.
#[test]
fn a_viewer_cannot_send_a_plan_sized_frame() {
    let s = admin_setup();
    let server = s.start();
    let mut vic = signed_in(&server, "vic");
    let msg = ClientMsg::AddPlan { name: "Big.plancraft".into(), plan: "x".repeat(200_000) };
    let _ = vic.send(&msg);
    assert!(vic.recv().is_err(), "closed before reading it");
    assert!(!s.folder.join("Big.plancraft").exists());
    let mut c: Client = signed_in(&server, "ada");
    assert!(refusal(c.add_plan(".bad.plancraft", &plan())).contains("cannot be a plan's name"));
    server.stop();
}
