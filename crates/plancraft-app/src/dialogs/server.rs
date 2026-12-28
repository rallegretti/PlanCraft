//! File › Open from Server…: the server's address, its key fingerprint on the first visit, user
//! name and password, then the plan (docs/COLLABORATION.md › Phase 3). Signed in, an admin also
//! manages who may sign in, and anyone changes their own password (Phase 6).
//!
//! File › Move to Server… is the same window moving the plan open here onto the server instead:
//! signed in, the person names it there, and it goes as it is now, then opens from the server in
//! its place (Phase 6).
//!
//! Network work runs on a background thread, so the window keeps drawing while a server is slow
//! to answer. Each step signs in afresh. The password is held only while the window is open and
//! by the plan's link (to sign in again after the connection drops); it is never saved.

use std::sync::Arc;
use std::sync::mpsc;

use egui::{Context, RichText};
use plancraft_core::model::Project;
use plancraft_server::client::{Client, ClientError, UserList};
use plancraft_server::link::{Account, Link, OpenedLink, Waker, normalise_address};
use plancraft_server::protocol::{Features, PlanInfo, Role, Secret, UserChange};
use plancraft_server::wire::{Fingerprint, Trust, WireError};

use crate::dialogs::people::{self, Form, PeopleForm};
use crate::settings::{AppSettings, KnownServer, same_address};
use crate::theme;

/// A plan opened from a server, for the app to show.
pub struct Opened {
    pub opened: OpenedLink,
    pub address: String,
    pub user: String,
    pub plan: String,
    /// The document moved to the server to make it (Move to Server), and its revision when the
    /// move began: the app closes it only if it has not changed since.
    pub moved_from: Option<(u64, u64)>,
}

pub enum Outcome {
    /// Still open.
    Open,
    Closed,
    Opened(Box<Opened>),
    /// Still open; this person's password on the server at `address` changed: the plans open from
    /// there sign in with the new one from now on.
    PasswordChanged {
        address: String,
        user: String,
        password: Secret,
    },
}

/// A plan open here, being moved to a server (File › Move to Server…).
pub struct Moving {
    /// The document's handle.
    pub doc: u64,
    /// The plan's name, as its tab shows it.
    pub title: String,
    /// Whether it was saved to a file here (the file is left as it is).
    pub has_file: bool,
    /// The name it gets on the server, as typed.
    pub name: String,
}

impl Moving {
    /// The plan named `title`, saved here as `file` (if it was): on the server it is called after
    /// the file, or else the plan.
    pub fn new(doc: u64, title: &str, file: Option<&std::path::Path>) -> Moving {
        let stem = file.and_then(|f| f.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| title.to_string());
        // What a name on the server cannot hold.
        let cleaned: String = stem
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':'))
            .collect::<String>()
            .trim_start_matches('.')
            .trim()
            .to_string();
        let name = if cleaned.is_empty() { "Plan".to_string() } else { cleaned };
        Moving { doc, title: title.to_string(), has_file: file.is_some(), name: with_suffix(&name) }
    }
}

/// `name` as a plan file's name: with `.plancraft` at the end.
fn with_suffix(name: &str) -> String {
    let name = name.trim();
    if name.to_lowercase().ends_with(".plancraft") { name.to_string() } else { format!("{name}.plancraft") }
}

enum Stage {
    Form,
    /// First visit: the person checks the server's key fingerprint before sending a password.
    Confirm {
        address: String,
        fingerprint: Fingerprint,
        server: String,
    },
    /// Signed in: the plans this person may open.
    Plans {
        address: String,
        fingerprint: Fingerprint,
        server: String,
        plans: Vec<PlanInfo>,
        chosen: Option<String>,
        /// This person's role for the whole folder.
        role: Role,
        features: Features,
    },
}

pub(crate) enum Done {
    NewServer {
        address: String,
        fingerprint: Fingerprint,
        server: String,
    },
    Plans {
        address: String,
        fingerprint: Fingerprint,
        server: String,
        plans: Vec<PlanInfo>,
        role: Role,
        features: Features,
    },
    Opened(Box<Opened>),
    /// The server shows another key than the one confirmed before.
    WrongKey {
        address: String,
    },
    Failed(String),
    /// The plan went to the server but did not open from there: the window stops moving it.
    MovedNotOpened(String),
    /// Who may sign in (after a change too: `done` says what it did).
    People(UserList),
    /// A change to people or to the password that did not go in, and why.
    NotChanged(String),
    /// This person's password is now this one.
    PasswordChanged(String),
}

pub struct OpenFromServer {
    address: String,
    user: String,
    password: String,
    /// The plan a plancraft:// link names (issue #81): chosen on the plans list.
    plan_hint: Option<String>,
    /// What a link filled in, for tests.
    #[cfg(test)]
    pub linked: Option<crate::link_open::LinkRequest>,
    stage: Stage,
    error: Option<String>,
    /// What the background thread is doing, and where its answer arrives.
    busy: Option<(String, mpsc::Receiver<Done>)>,
    /// The server at this address showed another key: offer to forget the old one.
    wrong_key: Option<String>,
    /// A key confirmed in this window whose sign-in then failed (a mistyped password): signing in
    /// again with it does not ask to confirm it again.
    confirmed: Option<(String, Fingerprint)>,
    /// Listening for servers announced on the network while the window is open (`None`: it
    /// could not, or in tests).
    browser: Option<plancraft_server::discovery::Browser>,
    /// The browser redraws the window when it hears something.
    browser_wakes: bool,
    found: Vec<plancraft_server::discovery::Found>,
    /// Moving a plan open here to the server, instead of opening one from it.
    moving: Option<Moving>,
    /// An admin managing who may sign in: the list as the server last sent it.
    managing: Option<UserList>,
    people: PeopleForm,
    /// The form a change to people came from (cleared once it is made), and the new password it
    /// gives this person, when it is their own.
    pending: Option<(Form, Option<String>)>,
    /// What the last change to people, or to this person's password, said.
    note: Option<Result<String, String>>,
    /// This person's new password, typed twice (Change Password…).
    own_password: Option<(String, String)>,
    /// A password changed in this window, for the plans open from this server.
    changed_password: Option<String>,
}

/// A sentence for a failed connection or sign-in.
pub(crate) fn describe(e: &ClientError, address: &str) -> String {
    match e {
        ClientError::Wire(WireError::Io(io)) => match io.kind() {
            std::io::ErrorKind::ConnectionRefused => {
                format!("No PlanCraft Server answered at {address}. Check the address, and that the server is running.")
            }
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => format!("The server at {address} did not answer in time."),
            _ => format!("Cannot reach {address}: {io}"),
        },
        other => other.to_string(),
    }
}

/// A sentence starting with a capital letter (the server's messages start in lower case).
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    out.extend(chars);
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

pub(crate) fn sign_in(address: &str, trust: &Trust, user: &str, password: &str) -> Result<Client, ClientError> {
    let mut client = Client::connect(address, trust, "PlanCraft")?;
    client.login(user, password)?;
    // A server that stops answering must not leave the window waiting for ever.
    client.set_read_timeout(Some(std::time::Duration::from_secs(60)))?;
    Ok(client)
}

/// Whether two user names are one person's (as the server compares them).
fn same_user(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

impl OpenFromServer {
    /// The window, filled in with the server used last (tests; the app says whether to browse).
    #[cfg(test)]
    pub fn new(settings: &AppSettings) -> Self {
        Self::new_with(settings, true)
    }

    /// The window; `browse`: look for servers on the network while it is open.
    pub fn new_with(settings: &AppSettings, browse: bool) -> Self {
        let last = settings.servers.first().cloned().unwrap_or_default();
        let mut d = OpenFromServer {
            address: last.address,
            user: last.user,
            password: String::new(),
            plan_hint: None,
            #[cfg(test)]
            linked: None,
            stage: Stage::Form,
            error: None,
            busy: None,
            wrong_key: None,
            confirmed: None,
            // Opening this window is what lets PlanCraft look for servers on the network; it stops
            // when the window closes. Tests never touch the network.
            browser: if cfg!(test) || !browse { None } else { plancraft_server::discovery::Browser::start().ok() },
            found: Vec::new(),
            browser_wakes: false,
            moving: None,
            managing: None,
            people: PeopleForm::default(),
            pending: None,
            note: None,
            own_password: None,
            changed_password: None,
        };
        // Servers whose key is trusted here always make the list, first.
        if let Some(b) = d.browser.as_mut() {
            b.set_trusted(settings.servers.iter().filter(|k| !k.fingerprint.is_empty()).map(|k| k.address.as_str()));
        }
        d
    }

    /// The window as a `plancraft://` link asks for it (issue #81): the server, the account and
    /// the plan filled in, and the link's fingerprint pinned. Nothing connects: the person
    /// types the password and presses Connect, as always.
    pub fn from_link(settings: &AppSettings, link: &crate::link_open::LinkRequest) -> Self {
        let mut d = Self::new_with(settings, false);
        d.address = link.server.clone();
        d.user = link.account.clone();
        d.plan_hint = Some(link.plan.clone());
        #[cfg(test)]
        {
            d.linked = Some(link.clone());
        }
        // A fingerprint in the link pins the key: a server showing another is refused, as a
        // pinned one always is. Without one, the first-visit check shows it to the person.
        if !link.fingerprint.is_empty() {
            d.confirmed = Some((link.server.clone(), Fingerprint(link.fingerprint.clone())));
        }
        d
    }

    /// The window moving a plan open here to a server (File › Move to Server…).
    pub fn for_move(settings: &AppSettings, browse: bool, moving: Moving) -> Self {
        let mut w = Self::new_with(settings, browse);
        w.moving = Some(moving);
        w
    }

    /// The window for a server this PlanCraft started (Share Folder): its key is known, so it is
    /// not asked about.
    pub fn for_own_server(settings: &AppSettings, address: &str, fingerprint: &str) -> Self {
        // Its address is known: no looking for servers on the network.
        let mut w = Self::new_with(settings, false);
        w.address = address.to_string();
        if let Some(k) = settings.servers.iter().find(|k| same_address(&k.address, address)) {
            w.user = k.user.clone();
        }
        if let Ok(a) = normalise_address(address) {
            w.confirmed = Some((a, Fingerprint(fingerprint.to_string())));
        }
        w
    }

    /// The window as it looks signed in to a server as an admin, with made-up plans (and people,
    /// or a plan to move), for screenshots (`PLANCRAFT_CMD=ServerPlans`, `ServerPeople` or
    /// `MoveServerSignedIn`). No server is contacted.
    pub fn sample(settings: &AppSettings, people: bool, moving: Option<Moving>) -> Self {
        use std::collections::BTreeMap;
        let mut w = Self::new_with(settings, false);
        w.user = "ada".into();
        let (office, website) = ("Office move.plancraft", "Website relaunch.plancraft");
        let plans = vec![
            PlanInfo { name: office.into(), role: Role::Admin, people: 2 },
            PlanInfo { name: website.into(), role: Role::Admin, people: 0 },
        ];
        w.stage = Stage::Plans {
            address: "office-pc:47340".into(),
            fingerprint: Fingerprint(String::new()),
            server: "office-pc".into(),
            plans,
            chosen: Some(office.into()),
            role: Role::Admin,
            features: Features::ALL,
        };
        if people {
            let rule: BTreeMap<String, Role> = [(website.to_string(), Role::Viewer)].into_iter().collect();
            let users = vec![
                plancraft_server::protocol::UserInfo { name: "ada".into(), role: Role::Admin, plans: BTreeMap::new() },
                plancraft_server::protocol::UserInfo { name: "ben".into(), role: Role::Editor, plans: rule },
                plancraft_server::protocol::UserInfo { name: "cleo".into(), role: Role::Viewer, plans: BTreeMap::new() },
            ];
            w.managing = Some(UserList { users, plans: vec![office.into(), website.into()], done: None });
            w.note = Some(Ok("Added cleo (viewer).".into()));
        }
        w.moving = moving;
        w
    }

    /// Signing in or opening a plan is going on.
    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    /// Servers heard of on the network (tests).
    #[cfg(test)]
    pub fn set_found(&mut self, found: Vec<plancraft_server::discovery::Found>) {
        self.found = found;
    }

    fn run(&mut self, ctx: &Context, what: &str, job: impl FnOnce() -> Done + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new().name("plancraft-open-from-server".into()).spawn(move || {
            let done = plancraft_core::guard::catch("talking to a server", job)
                .unwrap_or_else(|p| Done::Failed(format!("PlanCraft hit an internal error ({})", p.message)));
            let _ = tx.send(done);
            ctx.request_repaint();
        });
        match started {
            Ok(_) => {
                self.error = None;
                self.busy = Some((what.to_string(), rx));
            }
            Err(e) => self.error = Some(format!("Cannot start connecting: {e}")),
        }
    }

    /// Connects; signs in and lists the plans when the server's key is known.
    fn connect(&mut self, ctx: &Context, settings: &AppSettings) {
        let address = match normalise_address(&self.address) {
            Ok(a) => a,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        // A key confirmed in this window (or known because this PlanCraft runs the server) comes
        // first: a server started again on this computer keeps its key, but a stale pin for the
        // same address must not hide the one just shown.
        let known = self
            .confirmed
            .as_ref()
            .filter(|(a, _)| *a == address)
            .map(|(_, f)| f.clone())
            .or_else(|| settings.fingerprint_for(&address).map(|f| Fingerprint(f.to_string())));
        let (user, password) = (self.user.trim().to_string(), self.password.clone());
        self.run(ctx, &format!("Connecting to {address}…"), move || match known {
            None => match Client::connect(address.as_str(), &Trust::FirstUse, "PlanCraft") {
                Ok(c) => Done::NewServer { address, fingerprint: c.fingerprint.clone(), server: c.server.clone() },
                Err(e) => Done::Failed(describe(&e, &address)),
            },
            Some(fp) => Self::list(address, fp, &user, &password),
        });
    }

    fn list(address: String, fingerprint: Fingerprint, user: &str, password: &str) -> Done {
        match sign_in(&address, &Trust::Pinned(fingerprint.clone()), user, password) {
            Ok(mut c) => match c.list() {
                Ok(plans) => Done::Plans { address, fingerprint, server: c.server.clone(), plans, role: c.role, features: c.features },
                Err(e) => Done::Failed(describe(&e, &address)),
            },
            Err(ClientError::Wire(WireError::WrongServer { .. })) => Done::WrongKey { address },
            Err(e) => Done::Failed(describe(&e, &address)),
        }
    }

    fn open(&mut self, ctx: &Context, address: String, fingerprint: Fingerprint, plan: String) {
        let (user, password) = (self.user.trim().to_string(), self.password.clone());
        let repaint = ctx.clone();
        let waker: Waker = Arc::new(move || repaint.request_repaint());
        self.run(ctx, &format!("Opening {plan}…"), move || {
            let client = match sign_in(&address, &Trust::Pinned(fingerprint.clone()), &user, &password) {
                Ok(c) => c,
                Err(ClientError::Wire(WireError::WrongServer { .. })) => return Done::WrongKey { address },
                Err(e) => return Done::Failed(describe(&e, &address)),
            };
            let account = Account { address: address.clone(), fingerprint, user: user.clone(), password: Secret(password) };
            match Link::open(client, account, &plan, waker) {
                Ok(opened) => Done::Opened(Box::new(Opened { opened, address, user, plan, moved_from: None })),
                Err(e) => Done::Failed(e),
            }
        });
    }

    /// The server and the key signed in with, once signed in.
    fn signed_in_to(&self) -> Option<(String, Fingerprint)> {
        match &self.stage {
            Stage::Plans { address, fingerprint, .. } => Some((address.clone(), fingerprint.clone())),
            _ => None,
        }
    }

    /// Asks for the list of people, or (with `change`) changes it.
    fn people_request(&mut self, ctx: &Context, change: Option<UserChange>) {
        let Some((address, fingerprint)) = self.signed_in_to() else { return };
        let (user, password) = (self.user.trim().to_string(), self.password.clone());
        let what = change.as_ref().map_or_else(|| "Loading the list of people…".to_string(), people::describe);
        self.pending = change.as_ref().map(|c| {
            // This person's own new password: the window signs in with it from then on.
            let own = match c {
                UserChange::Password { name, password } if same_user(name, &user) => Some(password.0.clone()),
                _ => None,
            };
            (Form::of(c), own)
        });
        self.note = None;
        self.run(ctx, &what, move || {
            let mut c = match sign_in(&address, &Trust::Pinned(fingerprint), &user, &password) {
                Ok(c) => c,
                Err(ClientError::Wire(WireError::WrongServer { .. })) => return Done::WrongKey { address },
                Err(e) => return Done::NotChanged(describe(&e, &address)),
            };
            let list = match change {
                None => c.users(),
                Some(change) => c.change_user(change),
            };
            match list {
                Ok(list) => Done::People(list),
                Err(e) => Done::NotChanged(describe(&e, &address)),
            }
        });
    }

    /// Changes this person's own password to `new`.
    fn change_own_password(&mut self, ctx: &Context, new: String) {
        let Some((address, fingerprint)) = self.signed_in_to() else { return };
        let (user, password) = (self.user.trim().to_string(), self.password.clone());
        self.note = None;
        self.run(ctx, "Changing your password…", move || {
            let mut c = match sign_in(&address, &Trust::Pinned(fingerprint), &user, &password) {
                Ok(c) => c,
                Err(ClientError::Wire(WireError::WrongServer { .. })) => return Done::WrongKey { address },
                Err(e) => return Done::NotChanged(describe(&e, &address)),
            };
            match c.change_password(&password, &new) {
                Ok(()) => Done::PasswordChanged(new),
                Err(e) => Done::NotChanged(describe(&e, &address)),
            }
        });
    }

    /// Adds `project` to the server as `name`, then opens it from there.
    fn move_plan(&mut self, ctx: &Context, doc: u64, revision: u64, name: String, project: Project) {
        let Some((address, fingerprint)) = self.signed_in_to() else { return };
        let (user, password) = (self.user.trim().to_string(), self.password.clone());
        let repaint = ctx.clone();
        let waker: Waker = Arc::new(move || repaint.request_repaint());
        self.run(ctx, &format!("Moving the plan to the server as {name}…"), move || {
            let mut client = match sign_in(&address, &Trust::Pinned(fingerprint.clone()), &user, &password) {
                Ok(c) => c,
                Err(ClientError::Wire(WireError::WrongServer { .. })) => return Done::WrongKey { address },
                Err(e) => return Done::Failed(describe(&e, &address)),
            };
            let name = match client.add_plan(&name, &project) {
                Ok(n) => n,
                Err(e) => return Done::Failed(sentence(&describe(&e, &address))),
            };
            drop(project);
            let account = Account { address: address.clone(), fingerprint, user: user.clone(), password: Secret(password) };
            match Link::open(client, account, &name, waker) {
                Ok(opened) => Done::Opened(Box::new(Opened { opened, address, user, plan: name, moved_from: Some((doc, revision)) })),
                Err(e) => Done::MovedNotOpened(format!(
                    "{name} is on the server now, but it could not be opened from there: {e}. The plan here stays open; open \
                     {name} with Open from Server."
                )),
            }
        });
    }

    /// Takes the background thread's answer, if it has come.
    fn collect(&mut self, settings: &mut AppSettings) -> Option<Box<Opened>> {
        let (_, rx) = self.busy.as_ref()?;
        let done = match rx.try_recv() {
            Ok(d) => d,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Done::Failed("Connecting stopped unexpectedly.".into()),
        };
        self.busy = None;
        match done {
            Done::NewServer { address, fingerprint, server } => self.stage = Stage::Confirm { address, fingerprint, server },
            Done::Plans { address, fingerprint, server, plans, role, features } => {
                let last = settings.servers.iter().find(|k| same_address(&k.address, &address)).map(|k| k.plan.clone());
                // The plan a plancraft:// link named (issue #81) takes the choice over the
                // server's remembered one, when it is there.
                let last = self.plan_hint.clone().or(last);
                // The key is pinned once the person confirmed it and signed in with it.
                settings.remember_server(KnownServer {
                    address: address.clone(),
                    user: self.user.trim().to_string(),
                    fingerprint: fingerprint.0.clone(),
                    plan: last.clone().unwrap_or_default(),
                    name: server.clone(),
                });
                self.confirmed = None;
                let chosen = last.filter(|l| plans.iter().any(|p| &p.name == l)).or_else(|| plans.first().map(|p| p.name.clone()));
                self.stage = Stage::Plans { address, fingerprint, server, plans, chosen, role, features };
            }
            Done::Opened(opened) => {
                if let Some(k) = settings.servers.iter().find(|k| same_address(&k.address, &opened.address)).cloned() {
                    settings.remember_server(KnownServer { plan: opened.plan.clone(), ..k });
                }
                self.password.clear();
                return Some(opened);
            }
            Done::WrongKey { address } => {
                self.stage = Stage::Form;
                self.managing = None;
                self.error = Some(format!(
                    "The server at {address} shows a different key than when you first connected. It may be another computer \
                     pretending to be the server. Ask whoever runs it whether its key changed."
                ));
                self.wrong_key = Some(address);
            }
            Done::Failed(e) => {
                // Signing in after confirming a key failed (a mistyped password, most likely): back
                // to the form to type it again; the key stays confirmed for this window.
                if let Stage::Confirm { address, fingerprint, .. } = &self.stage {
                    self.confirmed = Some((address.clone(), fingerprint.clone()));
                    self.stage = Stage::Form;
                }
                self.error = Some(e);
            }
            Done::MovedNotOpened(e) => {
                self.moving = None;
                self.error = Some(e);
            }
            Done::People(list) => {
                if let Some(done) = &list.done {
                    if let Some((form, own)) = self.pending.take() {
                        self.people.done(&form);
                        if let Some(new) = own {
                            self.password = new.clone();
                            self.changed_password = Some(new);
                        }
                    }
                    self.note = Some(Ok(done.clone()));
                }
                self.pending = None;
                self.managing = Some(list);
            }
            Done::NotChanged(why) => {
                self.pending = None;
                self.note = Some(Err(sentence(&why)));
            }
            Done::PasswordChanged(new) => {
                self.password = new.clone();
                self.changed_password = Some(new);
                self.own_password = None;
                self.note = Some(Ok("Your password is changed.".into()));
            }
        }
        None
    }

    /// Draws the window. `plan_of` gives the plan of a document open here, by handle, with its
    /// revision (the one being moved to the server, as it is when Move Here is clicked). If that
    /// revision changes before the move completes, the document here is not closed.
    pub fn show(&mut self, ctx: &Context, settings: &mut AppSettings, plan_of: &dyn Fn(u64) -> Option<(Project, u64)>) -> Outcome {
        if let Some(opened) = self.collect(settings) {
            return Outcome::Opened(opened);
        }
        if let Some(b) = self.browser.as_mut() {
            if !self.browser_wakes {
                // News from the network redraws the window; nothing to look for otherwise.
                let repaint = ctx.clone();
                b.set_waker(Arc::new(move || repaint.request_repaint()));
                self.browser_wakes = true;
            }
            if b.poll() {
                self.found = b.found();
            }
        }
        let mut open = true;
        let mut cancel = false;
        let title = if self.moving.is_some() { "Move to Server" } else { "Open from Server" };
        egui::Window::new(title)
            .id(egui::Id::new("open_from_server"))
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .pivot(egui::Align2::CENTER_TOP)
            .default_pos(ctx.content_rect().center_top() + egui::vec2(0.0, 120.0))
            .open(&mut open)
            .show(ctx, |ui| {
                let busy = self.busy.is_some();
                match &self.stage {
                    Stage::Form => self.form(ui, ctx, settings, busy),
                    Stage::Confirm { .. } => cancel = self.confirm(ui, ctx, settings, busy),
                    Stage::Plans { .. } if self.managing.is_some() => self.manage(ui, ctx, busy),
                    Stage::Plans { .. } if self.moving.is_some() => cancel = self.move_here(ui, ctx, busy, plan_of),
                    Stage::Plans { .. } => cancel = self.plans(ui, ctx, busy),
                }
                if let Some((what, _)) = &self.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(what.as_str());
                    });
                }
                if let Some(e) = &self.error {
                    ui.add_space(4.0);
                    ui.colored_label(theme::pal().ERROR, e.as_str());
                }
                if let Some(address) = self.wrong_key.clone()
                    && ui.button("Forget the old key").on_hover_text("Only if whoever runs the server says its key changed").clicked()
                {
                    settings.servers.retain(|k| !same_address(&k.address, &address));
                    settings.save();
                    self.wrong_key = None;
                    self.error = None;
                }
            });
        if cancel {
            self.stage = Stage::Form;
            self.own_password = None;
            self.note = None;
        }
        if let Some(new) = self.changed_password.take()
            && let Some((address, _)) = self.signed_in_to()
        {
            return Outcome::PasswordChanged { address, user: self.user.trim().to_string(), password: Secret(new) };
        }
        if open { Outcome::Open } else { Outcome::Closed }
    }

    fn form(&mut self, ui: &mut egui::Ui, ctx: &Context, settings: &AppSettings, busy: bool) {
        match &self.moving {
            Some(m) => ui.label(format!(
                "Move “{}” to a PlanCraft Server on your network, so people can work on it together. Sign in to the server first.",
                m.title
            )),
            None => ui.label("Open a plan shared from a PlanCraft Server on your network."),
        };
        ui.add_space(6.0);
        let mut submit = false;
        egui::Grid::new("server_form").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label("Server:");
            ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut self.address).hint_text("office-pc or 192.168.1.20").desired_width(280.0),
            );
            ui.end_row();
            ui.label("User name:");
            ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.user).desired_width(280.0));
            ui.end_row();
            ui.label("Password:");
            let r = ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.password).password(true).desired_width(280.0));
            submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.end_row();
        });
        if !self.found.is_empty() {
            ui.label(RichText::new("On your network:").color(theme::pal().TEXT_WEAK));
            // All of them (trusted ones first), scrolling: a long list never hides one.
            egui::ScrollArea::vertical().id_salt("found_servers").max_height(84.0).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for f in &self.found {
                        // An address already trusted, if the server gave one, before the best: anyone
                        // can add addresses to another server's announcement.
                        let pinned = |a: &String| settings.fingerprint_for(&normalise_address(a).unwrap_or_default()).is_some();
                        let known = f.addresses.iter().find(|a| pinned(a));
                        let address = known.unwrap_or(&f.address).clone();
                        // A trusted server by the name it had when its key was confirmed (an
                        // announcement may pair a trusted address with any name).
                        let remembered = known
                            .and_then(|a| settings.servers.iter().find(|k| same_address(&k.address, a)))
                            .map(|k| k.name.clone())
                            .filter(|n| !n.is_empty());
                        let full = remembered.unwrap_or_else(|| f.name.clone());
                        // Cut, not squeezed: a name near the end of a row would shrink to "…".
                        let shown: String = match full.char_indices().nth(40) {
                            Some((cut, _)) => format!("{}…", full.get(..cut).unwrap_or(&full)),
                            None => full.clone(),
                        };
                        let r = ui
                            .add_enabled(!busy, egui::Button::new(RichText::new(shown)).small())
                            .on_hover_text(format!("{full}\n{address}"));
                        // The address, always: two servers can call themselves the same.
                        ui.label(RichText::new(&address).small().color(theme::pal().TEXT_WEAK));
                        // Drawn by PlanCraft, beside the name (a name can't fake it).
                        if known.is_some() {
                            ui.label(RichText::new("✔").small().color(theme::pal().OK)).on_hover_text("Its key is already trusted here");
                        }
                        if r.clicked() {
                            self.address = address.clone();
                            if let Some(k) = settings.servers.iter().find(|k| same_address(&k.address, &address)) {
                                self.user = k.user.clone();
                            }
                        }
                    }
                })
            });
        } else if self.browser.is_some() {
            ui.label(RichText::new("Looking for servers on your network…").small().color(theme::pal().TEXT_WEAK));
        }
        if settings.servers.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Recent:").color(theme::pal().TEXT_WEAK));
                for k in settings.servers.iter().take(5) {
                    if ui.small_button(&k.address).clicked() {
                        self.address = k.address.clone();
                        self.user = k.user.clone();
                    }
                }
            });
        }
        ui.add_space(6.0);
        let ready = !busy && !self.address.trim().is_empty() && !self.user.trim().is_empty() && !self.password.is_empty();
        let clicked = ui
            .add_enabled(ready, egui::Button::new(RichText::new("Connect").color(egui::Color32::WHITE)).fill(theme::pal().ACCENT))
            .clicked();
        if ready && (clicked || submit) {
            self.wrong_key = None;
            self.connect(ctx, settings);
        }
    }

    /// Returns true when cancelled.
    fn confirm(&mut self, ui: &mut egui::Ui, ctx: &Context, settings: &AppSettings, busy: bool) -> bool {
        let Stage::Confirm { address, fingerprint, server } = &self.stage else { return false };
        let (address, fingerprint) = (address.clone(), fingerprint.clone());
        if let Some(known) = settings.same_name_other_key(server, &fingerprint.0) {
            // Not a first visit at all, perhaps: the same name at another address, another key.
            ui.colored_label(
                theme::pal().ERROR,
                format!(
                    "Careful: a server named {server} you used before, at {}, had a different key. This may be another computer \
                     pretending to be it. Unless whoever runs it says it moved and its key changed, choose It doesn't match.",
                    known.address
                ),
            );
        } else {
            ui.label(format!("This is your first visit to {server} ({address})."));
        }
        ui.label("Check that this key fingerprint matches the one the server shows (ask whoever runs it):");
        ui.add_space(4.0);
        egui::Frame::new().fill(theme::pal().HEADER_BG).corner_radius(4.0).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.label(RichText::new(&fingerprint.0).monospace().size(14.0));
        });
        ui.label(
            RichText::new("PlanCraft remembers it, and refuses a server showing another key from then on.")
                .small()
                .color(theme::pal().TEXT_WEAK),
        );
        ui.add_space(6.0);
        let mut cancel = false;
        ui.horizontal(|ui| {
            let ok = egui::Button::new(RichText::new("It matches: sign in").color(egui::Color32::WHITE)).fill(theme::pal().ACCENT);
            if ui.add_enabled(!busy, ok).clicked() {
                let (user, password) = (self.user.trim().to_string(), self.password.clone());
                self.run(ctx, "Signing in…", move || Self::list(address, fingerprint, &user, &password));
            }
            cancel = ui.add_enabled(!busy, egui::Button::new("It doesn't match")).clicked();
        });
        if cancel {
            self.error = Some("Not connected: the key did not match. Ask whoever runs the server.".into());
        }
        cancel
    }

    /// Returns true when the person goes back to the form.
    fn plans(&mut self, ui: &mut egui::Ui, ctx: &Context, busy: bool) -> bool {
        let Stage::Plans { address, fingerprint, server, plans, chosen, role, features } = &mut self.stage else { return false };
        ui.label(format!("Signed in to {server} as {}.", self.user.trim()));
        ui.add_space(4.0);
        let mut open_now = None;
        if plans.is_empty() {
            ui.label(RichText::new("There are no plans you may open on this server.").color(theme::pal().TEXT_WEAK));
        }
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for p in plans.iter() {
                let selected = chosen.as_deref() == Some(p.name.as_str());
                let people = match p.people {
                    0 => String::new(),
                    1 => " · 1 person in it".into(),
                    n => format!(" · {n} people in it"),
                };
                let role = if p.role == Role::Viewer { " · view only" } else { "" };
                let r = ui.selectable_label(selected, format!("📄 {}{role}{people}", p.name));
                if r.clicked() {
                    *chosen = Some(p.name.clone());
                }
                if r.double_clicked() {
                    open_now = Some(p.name.clone());
                }
            }
        });
        ui.add_space(6.0);
        let mut back = false;
        let (mut manage, mut change_password) = (false, false);
        let (admin, features) = (*role == Role::Admin, *features);
        ui.horizontal(|ui| {
            let ok = egui::Button::new(RichText::new("Open").color(egui::Color32::WHITE)).fill(theme::pal().ACCENT);
            if ui.add_enabled(!busy && chosen.is_some(), ok).clicked() {
                open_now = chosen.clone();
            }
            back = ui.add_enabled(!busy, egui::Button::new("Back")).clicked();
        });
        // On a row of their own: a right-aligned group would stretch the window to the screen's width.
        if features.people && admin || features.password {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if features.people && admin {
                    manage = ui
                        .add_enabled(!busy, egui::Button::new("Manage People…"))
                        .on_hover_text("Who may sign in to this server, and what each person may do")
                        .clicked();
                }
                if features.password {
                    change_password = ui.add_enabled(!busy, egui::Button::new("Change Password…")).clicked();
                }
            });
        }
        if let Some(plan) = open_now.filter(|_| !busy) {
            let (address, fingerprint) = (address.clone(), fingerprint.clone());
            self.open(ctx, address, fingerprint, plan);
        }
        if change_password && self.own_password.is_none() {
            self.own_password = Some((String::new(), String::new()));
            self.note = None;
        }
        self.own_password_form(ui, ctx, busy);
        if manage {
            self.own_password = None;
            self.people_request(ctx, None);
        }
        back
    }

    /// Changing this person's own password: the new one, typed twice.
    fn own_password_form(&mut self, ui: &mut egui::Ui, ctx: &Context, busy: bool) {
        let min = plancraft_server::users::MIN_PASSWORD_CHARS;
        let mut change = None;
        if let Some((new, again)) = self.own_password.as_mut() {
            ui.add_space(4.0);
            let mut cancel = false;
            egui::Grid::new("own_password").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                ui.label("New password:");
                ui.add_enabled(!busy, egui::TextEdit::singleline(new).password(true).desired_width(200.0));
                ui.end_row();
                ui.label("Again:");
                ui.add_enabled(!busy, egui::TextEdit::singleline(again).password(true).desired_width(200.0));
                ui.end_row();
            });
            let long_enough = new.chars().count() >= min;
            let same = new == again;
            if !new.is_empty() && !long_enough {
                ui.label(RichText::new(format!("A password needs at least {min} characters.")).small().color(theme::pal().TEXT_WEAK));
            } else if !again.is_empty() && !same {
                ui.label(RichText::new("The two passwords differ.").small().color(theme::pal().WARN));
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy && long_enough && same, egui::Button::new("Change")).clicked() {
                    change = Some(new.clone());
                }
                cancel = ui.add_enabled(!busy, egui::Button::new("Cancel")).clicked();
            });
            ui.label(
                RichText::new("Plans you have open from this server sign in with the new password from now on.")
                    .small()
                    .color(theme::pal().TEXT_WEAK),
            );
            if cancel {
                self.own_password = None;
            }
        }
        if let Some(new) = change {
            self.change_own_password(ctx, new);
        }
        if self.managing.is_none() {
            people::status(ui, None, self.note.as_ref());
        }
    }

    /// An admin's list of who may sign in.
    fn manage(&mut self, ui: &mut egui::Ui, ctx: &Context, busy: bool) {
        let Stage::Plans { server, .. } = &self.stage else { return };
        ui.label(RichText::new(format!("People who may sign in to {server}")).strong());
        let Some(list) = &self.managing else { return };
        let (users, plans) = (list.users.clone(), list.plans.clone());
        let op = self.people.show(ui, "server", &users, busy, &mut || plans.clone());
        people::status(ui, None, self.note.as_ref());
        ui.add_space(6.0);
        let (mut refresh, mut back) = (false, false);
        ui.horizontal(|ui| {
            back = ui.add_enabled(!busy, egui::Button::new("Back to Plans")).clicked();
            refresh = ui.add_enabled(!busy, egui::Button::new("Refresh")).on_hover_text("Changes made elsewhere show up").clicked();
        });
        if let Some(op) = op.filter(|_| !busy) {
            self.people_request(ctx, Some(op));
        } else if refresh {
            self.people_request(ctx, None);
        } else if back {
            self.managing = None;
            self.note = None;
            self.people = PeopleForm::default();
        }
    }

    /// Moving the plan open here to this server: its name there. Returns true when the person
    /// goes back to the form.
    fn move_here(&mut self, ui: &mut egui::Ui, ctx: &Context, busy: bool, plan_of: &dyn Fn(u64) -> Option<(Project, u64)>) -> bool {
        let Stage::Plans { server, plans, role, features, .. } = &self.stage else { return false };
        let Some(moving) = self.moving.as_mut() else { return false };
        ui.label(format!("Signed in to {server} as {}.", self.user.trim()));
        ui.add_space(4.0);
        let refused = if !features.add_plans {
            Some("This server can't take plans from PlanCraft: it runs an older version. Update it, then try again.".to_string())
        } else if !role.can_edit() {
            Some("Only editors and admins can add plans to this server. Ask an admin to make you an editor.".to_string())
        } else {
            None
        };
        ui.horizontal(|ui| {
            ui.label("Name on the server:");
            ui.add_enabled(!busy && refused.is_none(), egui::TextEdit::singleline(&mut moving.name).desired_width(280.0));
        });
        let name = with_suffix(&moving.name);
        let key = plancraft_server::users::plan_key(&name);
        let taken = plans.iter().find(|p| plancraft_server::users::plan_key(&p.name) == key);
        let problem = refused.or_else(|| {
            if !plancraft_server::server::valid_plan_name(&name) {
                Some("A plan's name on the server can't start with a dot, or hold / \\ or :.".to_string())
            } else {
                taken.map(|p| format!("There is already a plan named {} on the server: choose another name.", p.name))
            }
        });
        if let Some(p) = &problem {
            ui.colored_label(theme::pal().WARN, p);
        }
        let how = if moving.has_file {
            "It goes as it is now, unsaved changes included, and opens from the server in place of the plan here. Its file on \
             this computer stays as it was last saved."
        } else {
            "It goes as it is now, and opens from the server in place of the plan here."
        };
        ui.label(RichText::new(how).small().color(theme::pal().TEXT_WEAK));
        if !plans.is_empty() {
            let mut names: Vec<&str> = plans.iter().take(8).map(|p| p.name.as_str()).collect();
            let more = plans.len().saturating_sub(names.len());
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            names.sort_by_key(|n| n.to_lowercase());
            ui.label(RichText::new(format!("Already on the server: {}{more}.", names.join(", "))).small().color(theme::pal().TEXT_WEAK));
        }
        ui.add_space(6.0);
        let (mut go, mut back) = (false, false);
        ui.horizontal(|ui| {
            let ok = egui::Button::new(RichText::new("Move Here").color(egui::Color32::WHITE)).fill(theme::pal().ACCENT);
            go = ui.add_enabled(!busy && problem.is_none(), ok).clicked();
            back = ui.add_enabled(!busy, egui::Button::new("Back")).clicked();
        });
        if go && problem.is_none() && !busy {
            let doc = moving.doc;
            match plan_of(doc) {
                Some((project, revision)) => self.move_plan(ctx, doc, revision, name, project),
                None => self.error = Some("The plan is no longer open here.".into()),
            }
        }
        back
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::time::{Duration, Instant};

    use super::*;
    use crate::remote::test_server::{PASSWORD, TestServer};

    /// Waits for the background thread's answer.
    fn settle(d: &mut OpenFromServer, settings: &mut AppSettings) -> Option<Box<Opened>> {
        let end = Instant::now() + Duration::from_secs(20);
        while d.busy.is_some() {
            if let Some(o) = d.collect(settings) {
                return Some(o);
            }
            assert!(Instant::now() < end, "no answer from the server");
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    fn filled(settings: &AppSettings, server: &TestServer, user: &str, password: &str) -> OpenFromServer {
        let mut d = OpenFromServer::new(settings);
        d.address = server.address();
        d.user = user.into();
        d.password = password.into();
        d
    }

    #[test]
    fn a_first_visit_checks_the_key_then_signs_in_and_opens_a_plan() {
        let server = TestServer::start();
        let ctx = Context::default();
        let mut settings = AppSettings::default();
        let mut d = filled(&settings, &server, "ana", PASSWORD);
        d.connect(&ctx, &settings);
        assert!(settle(&mut d, &mut settings).is_none());
        let Stage::Confirm { address, fingerprint, .. } = &d.stage else { panic!("the key is shown first: {:?}", d.error) };
        assert_eq!(fingerprint, server.running.fingerprint());
        assert!(settings.servers.is_empty(), "nothing is remembered before the person confirms");
        let (address, fingerprint) = (address.clone(), fingerprint.clone());
        let (a, f) = (address.clone(), fingerprint.clone());
        d.run(&ctx, "Signing in…", move || OpenFromServer::list(a, f, "ana", PASSWORD));
        settle(&mut d, &mut settings);
        let Stage::Plans { plans, chosen, .. } = &d.stage else { panic!("{:?}", d.error) };
        assert!(plans.iter().any(|p| p.name == "Plan.plancraft"));
        assert_eq!(chosen.as_deref(), Some("Plan.plancraft"));
        assert_eq!(settings.fingerprint_for(&address), Some(fingerprint.0.as_str()), "the key is remembered");
        d.open(&ctx, address.clone(), fingerprint, "Plan.plancraft".into());
        let opened = settle(&mut d, &mut settings).expect("opened");
        assert_eq!(opened.opened.role, Role::Editor);
        assert!(!opened.opened.project.tasks.is_empty());
        assert_eq!(settings.servers[0].plan, "Plan.plancraft");
        assert!(d.password.is_empty(), "the window forgets the password");
        assert!(!serde_json::to_string(&settings).unwrap().contains(PASSWORD), "never saved");

        // The next visit goes straight to the plans, filled in with the last server.
        let mut again = OpenFromServer::new(&settings);
        assert_eq!((again.address.as_str(), again.user.as_str()), (address.as_str(), "ana"));
        again.password = PASSWORD.into();
        again.connect(&ctx, &settings);
        settle(&mut again, &mut settings);
        assert!(matches!(again.stage, Stage::Plans { .. }), "{:?}", again.error);
    }

    #[test]
    fn a_wrong_password_or_another_key_is_refused() {
        let server = TestServer::start();
        let ctx = Context::default();
        let mut settings = AppSettings::default();
        settings.servers.push(KnownServer {
            address: server.address(),
            user: "ana".into(),
            fingerprint: server.running.fingerprint().0.clone(),
            plan: String::new(),
            name: String::new(),
        });
        let mut d = filled(&settings, &server, "ana", "not the password");
        d.connect(&ctx, &settings);
        settle(&mut d, &mut settings);
        assert!(matches!(d.stage, Stage::Form));
        assert!(d.error.as_deref().unwrap_or_default().contains("wrong user name or password"), "{:?}", d.error);

        // The server shows another key than the one confirmed: refused before any password.
        settings.servers[0].fingerprint = "0000 0000 0000 0000 0000 0000 0000 0000".into();
        let mut d = filled(&settings, &server, "ana", PASSWORD);
        d.connect(&ctx, &settings);
        settle(&mut d, &mut settings);
        assert!(d.error.as_deref().unwrap_or_default().contains("different key"), "{:?}", d.error);
        assert_eq!(d.wrong_key.as_deref(), Some(server.address().as_str()));

        let mut d = filled(&settings, &server, "ana", PASSWORD);
        d.address = "127.0.0.1:1".into();
        d.connect(&ctx, &settings);
        settle(&mut d, &mut settings);
        assert!(d.error.is_some());
    }

    #[test]
    fn a_mistyped_password_on_a_first_visit_goes_back_to_the_form() {
        let server = TestServer::start();
        let ctx = Context::default();
        let mut settings = AppSettings::default();
        let mut d = filled(&settings, &server, "ana", "mistyped");
        d.connect(&ctx, &settings);
        settle(&mut d, &mut settings);
        let Stage::Confirm { address, fingerprint, .. } = &d.stage else { panic!("{:?}", d.error) };
        let (a, f) = (address.clone(), fingerprint.clone());
        d.run(&ctx, "Signing in…", move || OpenFromServer::list(a, f, "ana", "mistyped"));
        settle(&mut d, &mut settings);
        assert!(matches!(d.stage, Stage::Form), "back to the form, where the password can be typed again");
        assert!(d.error.as_deref().unwrap_or_default().contains("wrong user name or password"), "{:?}", d.error);
        // Typed again: straight to the plans, without confirming the key a second time.
        d.password = PASSWORD.into();
        d.connect(&ctx, &settings);
        settle(&mut d, &mut settings);
        assert!(matches!(d.stage, Stage::Plans { .. }), "{:?}", d.error);
    }

    #[test]
    fn a_server_this_plancraft_runs_opens_without_asking_about_its_key() {
        // Share Folder knows its server's key, so it is trusted as is, even over an old pin for
        // the same address (a server run here before with another key).
        let server = TestServer::start();
        let ctx = Context::default();
        let mut settings = AppSettings::default();
        settings.servers.push(KnownServer {
            address: server.address(),
            user: "ana".into(),
            fingerprint: "0000 0000 0000 0000 0000 0000 0000 0000".into(),
            plan: String::new(),
            name: String::new(),
        });
        let mut d = OpenFromServer::for_own_server(&settings, &server.address(), &server.running.fingerprint().0);
        assert_eq!(d.user, "ana", "the user name used there before is filled in");
        d.password = PASSWORD.into();
        d.connect(&ctx, &settings);
        settle(&mut d, &mut settings);
        assert!(matches!(d.stage, Stage::Plans { .. }), "{:?}", d.error);
        assert_eq!(settings.fingerprint_for(&server.address()), Some(server.running.fingerprint().0.as_str()));
    }

    #[test]
    fn servers_found_on_the_network_fill_in_the_address() {
        use egui_kittest::kittest::Queryable;
        let mut d = OpenFromServer::new(&AppSettings::default());
        d.address.clear();
        d.set_found(vec![
            plancraft_server::discovery::Found {
                name: "Plans on studio-pc".into(),
                address: "10.0.0.2".into(),
                addresses: vec!["10.0.0.2".into()],
            },
            plancraft_server::discovery::Found {
                name: "Office on desk-7".into(),
                address: "10.0.0.7:47400".into(),
                addresses: vec!["10.0.0.7:47400".into()],
            },
        ]);
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1000.0, 800.0)).build_ui_state(
            |ui, (d, settings): &mut (OpenFromServer, AppSettings)| {
                let _ = d.show(ui.ctx(), settings, &|_| None);
            },
            (d, AppSettings::default()),
        );
        h.run();
        h.get_by_label("Office on desk-7").click();
        h.run();
        assert_eq!(h.state().0.address, "10.0.0.7:47400");
        // Only the address: the key is still checked on the first visit.
        assert!(h.state().0.confirmed.is_none());
    }

    /// Regression: anyone on the network can add an address to another server's announcement;
    /// the address already trusted is used, not the "best" one an impostor added.
    #[test]
    fn a_trusted_address_wins_over_one_added_by_someone_else() {
        use egui_kittest::kittest::Queryable;
        let mut settings = AppSettings::default();
        settings.servers.push(crate::settings::KnownServer {
            address: "192.168.1.9".into(),
            user: "ana".into(),
            fingerprint: "aa bb".into(),
            ..Default::default()
        });
        let mut d = OpenFromServer::new(&settings);
        d.address.clear();
        d.set_found(vec![plancraft_server::discovery::Found {
            name: "Plans on studio-pc".into(),
            address: "1.0.0.1".into(),
            addresses: vec!["1.0.0.1".into(), "192.168.1.9".into()],
        }]);
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1000.0, 800.0)).build_ui_state(
            |ui, (d, settings): &mut (OpenFromServer, AppSettings)| {
                let _ = d.show(ui.ctx(), settings, &|_| None);
            },
            (d, settings),
        );
        h.run();
        h.get_by_label("Plans on studio-pc").click();
        h.run();
        assert_eq!(h.state().0.address, "192.168.1.9");
        assert_eq!(h.state().0.user, "ana");
    }

    /// Signed in to the test server as `user`, its key already trusted.
    fn signed_in(server: &TestServer, settings: &mut AppSettings, user: &str, d: Option<OpenFromServer>) -> OpenFromServer {
        settings.servers.retain(|k| !same_address(&k.address, &server.address()));
        settings.servers.push(KnownServer {
            address: server.address(),
            user: user.into(),
            fingerprint: server.running.fingerprint().0.clone(),
            plan: String::new(),
            name: String::new(),
        });
        let mut d = d.unwrap_or_else(|| OpenFromServer::new(settings));
        d.address = server.address();
        d.user = user.into();
        d.password = PASSWORD.into();
        d.connect(&Context::default(), settings);
        settle(&mut d, settings);
        assert!(matches!(d.stage, Stage::Plans { .. }), "{:?}", d.error);
        d
    }

    #[test]
    fn an_admin_manages_people_from_the_window() {
        let server = TestServer::start();
        let ctx = Context::default();
        let mut settings = AppSettings::default();
        let mut d = signed_in(&server, &mut settings, "ada", None);
        let Stage::Plans { role, features, .. } = &d.stage else { panic!() };
        assert_eq!((*role, features.people), (Role::Admin, true));
        d.people_request(&ctx, None);
        settle(&mut d, &mut settings);
        let names: Vec<String> = d.managing.as_ref().unwrap().users.iter().map(|u| u.name.clone()).collect();
        assert_eq!(names, ["ana", "ben", "vic", "ada"]);

        // Adding someone clears the form it was typed into, and only that one.
        d.people.new_name = "cleo".into();
        d.people.new_password = "battery staple".into();
        d.people.password_for = Some(("ben".into(), "half typed".into()));
        let add = UserChange::Add { name: "cleo".into(), password: Secret("battery staple".into()), role: Role::Viewer };
        d.people_request(&ctx, Some(add));
        settle(&mut d, &mut settings);
        assert_eq!(d.note, Some(Ok("Added cleo (viewer).".into())));
        assert!(d.people.new_password.is_empty(), "the password is not kept once used");
        assert!(d.people.password_for.is_some());
        assert!(d.managing.as_ref().unwrap().users.iter().any(|u| u.name == "cleo"));
        // A refused change says why and keeps what was typed.
        d.people.new_name = "cleo".into();
        d.people_request(
            &ctx,
            Some(UserChange::Add { name: "cleo".into(), password: Secret("battery staple".into()), role: Role::Viewer }),
        );
        settle(&mut d, &mut settings);
        assert!(matches!(&d.note, Some(Err(e)) if e.contains("already a user")), "{:?}", d.note);
        assert_eq!(d.people.new_name, "cleo");

        // The admin's own password: the window signs in with the new one from then on, and the
        // plans open from the server are told.
        let own = UserChange::Password { name: "ADA".into(), password: Secret("new admin horse".into()) };
        d.people_request(&ctx, Some(own));
        settle(&mut d, &mut settings);
        assert_eq!(d.password, "new admin horse");
        assert_eq!(d.changed_password.as_deref(), Some("new admin horse"));
        d.people_request(&ctx, None);
        settle(&mut d, &mut settings);
        assert!(d.note.is_none(), "{:?}", d.note);
    }

    #[test]
    fn only_admins_are_offered_people_and_everyone_their_password() {
        use egui_kittest::kittest::Queryable;
        let server = TestServer::start();
        for (user, manages) in [("ada", true), ("ana", false), ("vic", false)] {
            let mut settings = AppSettings::default();
            let d = signed_in(&server, &mut settings, user, None);
            let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1000.0, 800.0)).build_ui_state(
                |ui, (d, settings): &mut (OpenFromServer, AppSettings)| {
                    let _ = d.show(ui.ctx(), settings, &|_| None);
                },
                (d, settings),
            );
            h.run();
            assert_eq!(h.query_by_label("Manage People…").is_some(), manages, "{user}");
            assert!(h.query_by_label("Change Password…").is_some(), "{user}");
        }
    }

    #[test]
    fn people_change_their_own_password_from_the_window() {
        let server = TestServer::start();
        let ctx = Context::default();
        let mut settings = AppSettings::default();
        let mut d = signed_in(&server, &mut settings, "vic", None);
        d.change_own_password(&ctx, "brand new horse".into());
        settle(&mut d, &mut settings);
        assert_eq!(d.note, Some(Ok("Your password is changed.".into())));
        assert_eq!(d.password, "brand new horse");
        let mut c = Client::connect(server.running.addr(), &Trust::Pinned(server.running.fingerprint().clone()), "test").unwrap();
        c.login("vic", "brand new horse").unwrap();
        assert!(!serde_json::to_string(&settings).unwrap().contains("brand new horse"), "never saved");
    }

    #[test]
    fn a_plan_moves_to_the_server_and_opens_from_there() {
        let server = TestServer::start();
        let ctx = Context::default();
        let mut settings = AppSettings::default();
        let moving = Moving::new(7, "Office move", None);
        assert_eq!(moving.name, "Office move.plancraft");
        let d = OpenFromServer::for_move(&settings, false, moving);
        let mut d = signed_in(&server, &mut settings, "ana", Some(d));
        let project = plancraft_core::sample::demo_project(plancraft_core::dates::ymd(2026, 1, 5).unwrap());
        d.move_plan(&ctx, 7, 1, "Office move.plancraft".into(), project.clone());
        let opened = settle(&mut d, &mut settings).expect("opened from the server");
        assert_eq!((opened.plan.as_str(), opened.moved_from), ("Office move.plancraft", Some((7, 1))));
        assert_eq!(opened.opened.project.tasks.len(), project.tasks.len());
        assert!(server.folder().join("Office move.plancraft").is_file());

        // The same name again: refused, and nothing opens.
        let d = OpenFromServer::for_move(&settings, false, Moving::new(8, "Office move", None));
        let mut d = signed_in(&server, &mut settings, "ana", Some(d));
        d.move_plan(&ctx, 8, 1, "Office move.plancraft".into(), project.clone());
        assert!(settle(&mut d, &mut settings).is_none());
        assert!(d.error.as_deref().unwrap_or_default().contains("already a plan named"), "{:?}", d.error);
        // A viewer cannot move plans to the server.
        let d = OpenFromServer::for_move(&settings, false, Moving::new(9, "Mine", None));
        let mut d = signed_in(&server, &mut settings, "vic", Some(d));
        d.move_plan(&ctx, 9, 1, "Mine.plancraft".into(), project);
        assert!(settle(&mut d, &mut settings).is_none());
        assert!(d.error.as_deref().unwrap_or_default().contains("Only editors and admins"), "{:?}", d.error);
    }

    #[test]
    fn a_moved_plan_is_named_after_its_file_or_title() {
        let file = std::path::Path::new("/plans/Office move.xml");
        assert_eq!(Moving::new(1, "Whatever", Some(file)).name, "Office move.plancraft");
        assert!(Moving::new(1, "x", Some(file)).has_file);
        assert_eq!(Moving::new(1, "Q3: plan/draft", None).name, "Q3 plandraft.plancraft");
        assert_eq!(Moving::new(1, "..hidden", None).name, "hidden.plancraft");
        assert_eq!(Moving::new(1, "", None).name, "Plan.plancraft");
        assert_eq!(Moving::new(1, "Kept.PlanCraft", None).name, "Kept.PlanCraft");
        assert_eq!(with_suffix(" Spaced "), "Spaced.plancraft");
    }
}
