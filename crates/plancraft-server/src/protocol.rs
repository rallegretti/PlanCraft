//! The messages between PlanCraft and PlanCraft Server: one JSON object per frame, tagged by
//! `type`. Frames from the other side are hostile input: their size is capped before they are
//! read, and anything that does not parse is refused.

use std::collections::BTreeMap;
use std::fmt;

use plancraft_core::ids::{IdCounters, TaskId};
use plancraft_core::limits::MAX_FILE_BYTES;
use plancraft_core::sync::{Change, ChangeId, Conflict, Entry, Version};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The protocol both sides speak. A client speaking another one is turned away.
pub const PROTOCOL: u32 = 1;

/// The port the server listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 47340;

/// Largest frame accepted before signing in.
pub const MAX_LOGIN_FRAME: usize = 64 * 1024;
/// Largest frame a signed-in person may send (a change can carry a plan's worth of new items).
pub const MAX_CLIENT_FRAME: usize = MAX_FILE_BYTES as usize + 1024 * 1024;
/// Largest frame a client accepts from the server (a whole plan, or a batch of changes).
pub const MAX_SERVER_FRAME: usize = 2 * MAX_FILE_BYTES as usize;

/// Identifies one person's copy of a plan across reconnections (a new one per opened plan).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ClientId(pub Uuid);

impl ClientId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ClientId {
    fn default() -> Self {
        Self::new()
    }
}

/// A password: never shown in debug output or logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("\"***\"")
    }
}

/// What someone may do with a plan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// No access: the plan is not listed and cannot be opened.
    #[default]
    None,
    /// Opens the plan and sees changes as they come in.
    Viewer,
    /// Also changes it, and (for the whole folder) adds plans to it.
    Editor,
    /// Also manages people and their access, from their own PlanCraft (whoever runs the server
    /// manages them too, in *Share Folder* or on the command line, whatever their role).
    Admin,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Role::None),
            "viewer" => Some(Role::Viewer),
            "editor" => Some(Role::Editor),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::None => "none",
            Role::Viewer => "viewer",
            Role::Editor => "editor",
            Role::Admin => "admin",
        }
    }

    pub fn can_edit(self) -> bool {
        self >= Role::Editor
    }
}

/// What a server offers beyond opening plans, said in its welcome. Servers that say nothing
/// (before PlanCraft 0.12) offer none of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Features {
    /// Admins manage who may sign in ([`ClientMsg::Users`], [`ClientMsg::ChangeUser`]).
    #[serde(default)]
    pub people: bool,
    /// People change their own password ([`ClientMsg::ChangePassword`]).
    #[serde(default)]
    pub password: bool,
    /// Editors add plans to the folder ([`ClientMsg::AddPlan`]).
    #[serde(default)]
    pub add_plans: bool,
}

impl Features {
    /// Everything this version offers.
    pub const ALL: Features = Features { people: true, password: true, add_plans: true };
}

/// A change to who may sign in, made by an admin. (Its passwords never show in debug output.)
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum UserChange {
    Add {
        name: String,
        password: Secret,
        role: Role,
    },
    Password {
        name: String,
        password: Secret,
    },
    /// The role for the whole folder, or (with `plan`) for that plan only.
    Role {
        name: String,
        role: Role,
        #[serde(default)]
        plan: Option<String>,
    },
    /// Takes away the rule for one plan: the role for the whole folder applies to it again.
    ClearPlan {
        name: String,
        plan: String,
    },
    Remove {
        name: String,
    },
}

/// Someone who may sign in, as admins see them: never their password's hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInfo {
    pub name: String,
    /// The role for every plan in the folder.
    pub role: Role,
    /// Other roles for single plans, by file name.
    #[serde(default)]
    pub plans: BTreeMap<String, Role>,
}

/// The plan version a client already has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    /// Which run of the shared plan the version counts in (see [`Snapshot::epoch`]).
    pub epoch: Uuid,
    pub version: Version,
}

/// A request from PlanCraft.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    /// The first frame: which protocol the client speaks.
    Hello {
        protocol: u32,
        /// The program, e.g. "PlanCraft 0.6.0" (for the server's log).
        #[serde(default)]
        app: String,
    },
    Login {
        user: String,
        password: Secret,
    },
    /// The plans this person may open.
    List,
    /// Opens a plan; the connection then serves that plan only.
    Open {
        plan: String,
        client: ClientId,
        /// The version this copy already has (after a reconnection): the server sends only the
        /// changes since, when it still has them.
        #[serde(default)]
        known: Option<Known>,
        /// A change sent before the connection dropped, whose reply never came.
        #[serde(default)]
        in_flight: Option<ChangeId>,
    },
    Change {
        change: Change,
    },
    /// Asks for another block of new ids.
    Lease,
    /// Asks for the whole plan again.
    Resync,
    /// The task this person is working on (shown to the others).
    Presence {
        #[serde(default)]
        task: Option<TaskId>,
    },
    Ping,
    /// Who may sign in, and the folder's plans (admins, before opening a plan).
    Users,
    /// Changes who may sign in (admins, before opening a plan); answered with the list as it is
    /// then.
    ChangeUser {
        change: UserChange,
    },
    /// Changes this person's own password (before opening a plan).
    ChangePassword {
        old: Secret,
        new: Secret,
    },
    /// Adds a plan to the shared folder, never in place of one that is there (editors and
    /// admins of the whole folder, before opening a plan).
    AddPlan {
        /// Its file name, e.g. "Office move.plancraft".
        name: String,
        /// The plan as saved in a file (compact JSON keeps the frame small).
        plan: String,
    },
}

/// A plan the server offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanInfo {
    /// The file name in the shared folder, e.g. "Office move.plancraft".
    pub name: String,
    pub role: Role,
    /// How many people have it open.
    pub people: usize,
}

/// Someone who has the plan open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub user: String,
    /// The task they are working on.
    #[serde(default)]
    pub task: Option<TaskId>,
}

/// The whole plan, as the server has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Changes when the server starts the plan afresh (its file was changed outside the server),
    /// so a version from before never matches one from after.
    pub epoch: Uuid,
    pub version: Version,
    /// The plan as saved in a file (read it like one: `plancraft_core::io::from_json_with_notes`).
    pub plan: String,
}

/// How an opened plan reaches the client.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CatchUp {
    /// The changes since the version the client knew.
    Entries {
        entries: Vec<Entry>,
    },
    Snapshot {
        snapshot: Snapshot,
    },
}

/// The reply to [`ClientMsg::Open`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    pub plan: String,
    pub role: Role,
    pub catch_up: CatchUp,
    /// The first block of new ids (editors only).
    #[serde(default)]
    pub lease: Option<IdCounters>,
    /// Whether the change named in `in_flight` went in.
    #[serde(default)]
    pub in_flight_applied: bool,
    pub people: Vec<Person>,
}

/// A message from the server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Welcome {
        protocol: u32,
        /// The server's name (its computer's name).
        server: String,
        /// What it offers beyond opening plans (none, from servers that do not say).
        #[serde(default)]
        features: Features,
    },
    LoggedIn {
        user: String,
        /// This person's role for the whole folder: an admin manages people, an editor adds
        /// plans (`none` from servers that do not say).
        #[serde(default)]
        role: Role,
    },
    LoginFailed {
        message: String,
        /// Seconds to wait before trying again (after several failures).
        #[serde(default)]
        retry_after_secs: u64,
        /// The user name or password was wrong (not a wait or a problem on the server): trying
        /// again with the same ones is pointless.
        #[serde(default)]
        credentials: bool,
    },
    Plans {
        plans: Vec<PlanInfo>,
    },
    Opened(Box<Opened>),
    /// A change the server accepted, in order: everyone gets it, its author included.
    Entry {
        entry: Entry,
    },
    /// A change that was not applied: it clashed (`conflicts`) or was refused (`reason`).
    Rejected {
        change: ChangeId,
        #[serde(default)]
        conflicts: Vec<Conflict>,
        #[serde(default)]
        reason: Option<String>,
        /// The change may go in if sent again later (the server cannot save the plan at the
        /// moment): keep it.
        #[serde(default)]
        retry: bool,
        /// This person's role now, when it is why the change was refused (no longer an editor).
        #[serde(default)]
        role: Option<Role>,
    },
    /// The whole plan, after [`ClientMsg::Resync`] or a change whose base the server no longer
    /// has. `in_flight_applied` says whether the change just sent went in already.
    Snapshot {
        snapshot: Snapshot,
        #[serde(default)]
        in_flight_applied: bool,
    },
    Leased {
        ids: IdCounters,
    },
    People {
        people: Vec<Person>,
    },
    Pong,
    /// Who may sign in, and the plans in the folder (to set rules for), after
    /// [`ClientMsg::Users`] or [`ClientMsg::ChangeUser`]; `done` says what the change did.
    Users {
        users: Vec<UserInfo>,
        plans: Vec<String>,
        #[serde(default)]
        done: Option<String>,
    },
    PasswordChanged,
    /// The plan was added to the folder, as `name`.
    PlanAdded {
        name: String,
    },
    /// A request was refused (not signed in, not allowed, not understood).
    Error {
        message: String,
        /// Trying again will not help (no access, signed out for good, another protocol);
        /// otherwise it may work later (the server is busy, starting or stopping).
        #[serde(default)]
        for_good: bool,
    },
    /// The server is closing the connection (shutting down, or the plan could not be saved).
    Closing {
        message: String,
        /// As for [`ServerMsg::Error`]: this person may not come back.
        #[serde(default)]
        for_good: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server or app from before 0.12 leaves the new fields out; one from after adds them. Both
    /// read each other's messages.
    #[test]
    fn older_and_newer_messages_read_both_ways() {
        let old_welcome = r#"{"type":"welcome","protocol":1,"server":"office-pc"}"#;
        let ServerMsg::Welcome { features, .. } = serde_json::from_str(old_welcome).unwrap() else { panic!() };
        assert_eq!(features, Features::default(), "an older server offers none of it");
        let old_login = r#"{"type":"logged_in","user":"ana"}"#;
        let ServerMsg::LoggedIn { role, .. } = serde_json::from_str(old_login).unwrap() else { panic!() };
        assert_eq!(role, Role::None);
        // Fields an older app does not know are passed over (no `deny_unknown_fields`).
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Older {
            Welcome { protocol: u32, server: String },
        }
        let new = serde_json::to_string(&ServerMsg::Welcome { protocol: PROTOCOL, server: "x".into(), features: Features::ALL }).unwrap();
        let Older::Welcome { protocol, server } = serde_json::from_str(&new).unwrap();
        assert_eq!((protocol, server.as_str()), (PROTOCOL, "x"));
    }

    #[test]
    fn passwords_in_changes_never_show() {
        let change = UserChange::Add { name: "ben".into(), password: Secret("correct horse".into()), role: Role::Editor };
        let msg = ClientMsg::ChangeUser { change };
        assert!(!format!("{msg:?}").contains("horse"));
        let msg = ClientMsg::ChangePassword { old: Secret("old horse".into()), new: Secret("new horse".into()) };
        assert!(!format!("{msg:?}").contains("horse"));
        let back: ClientMsg = serde_json::from_str(&serde_json::to_string(&msg).unwrap()).unwrap();
        assert_eq!(back, msg);
    }
}
