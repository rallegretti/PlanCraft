# Shared editing (design)

Several people work on the same plans over the office network: one machine hosts a folder of
plans, and everyone else opens them from it. Changes go to the host, which puts them in one
order, checks and recalculates each one, saves it safely, and passes it on to everyone else.
The model is the multi-user setup of desktop accounting programs: one copy is the real one, and
any PlanCraft can be the host.

Status: phase 1 (the sync engine, `plancraft_core::sync`), phase 2 (the server, `plancraft-server`),
phase 3 (PlanCraft as a client) and phase 4 (discovery and *Share Folder*) are built. Of phase 5,
the server program in every package and *Keep sharing* (from every login on) are built; the
system-wide service is planned below. Phase 6 (managing a server from PlanCraft: people,
passwords, and moving plans onto it) is built.

## Off unless someone turns it on

Shared editing is entirely optional and opt-in. Out of the box:

- nothing listens on the network (no server, no port);
- nothing announces itself or looks for servers on the network (no mDNS until someone shares a
  folder, or opens the *Open from Server* or *Move to Server* window);
- no service is installed or started;
- plans open, edit and save exactly as they do now.

A host runs only when someone starts one (*Share Folder…*, `plancraft serve <folder>` or
`plancraft-server <folder>`). Their PlanCraft connects only when they open a plan from a
server, move one onto it, or manage it. The service installers run only when chosen, and say what they install and how to
remove it. `plancraft_core::sync` is plain logic with no networking; nothing calls it for a plan
opened from a file.

## Why one host, not peer-to-peer merging

PlanCraft's dates are worked out from the plan. If every copy merged changes on its own, the
merged plan could break even though each change was fine on its own: a circular link, a task
under a deleted summary, or two people's PlanCraft showing different finish dates. With one host:

- there is one order of changes;
- every change passes the same checks as a local edit (`limits::check_edit`, recalculation),
  in one place;
- logins and permissions have one place to live.

Any PlanCraft can be the host, and servers on the office network are found by themselves. So it
feels like peer-to-peer without the merge problems.

## The sync engine (phase 1, `plancraft_core::sync`)

### Changes are patches

Every edit already goes through `Document::edit`, which keeps the plan from before. A `Patch` is
what differs between two versions:

- top-level values;
- for each list (tasks, resources, assignments, calendars, time entries, linked projects, custom
  fields, tables, board columns), items matched by id, field by field: added items whole,
  changed fields, deleted items, and the new order when the order changed.

The schedule (`sched`) is left out, because every copy recalculates it from the same plan and
gets the same dates. Id counters are left out too (see *Ids*). A list whose items cannot be
matched by key (two items with one key, from a damaged file) is replaced whole.

`diff(before, after)` works out a patch. `apply(plan, patch)` applies one and returns a plan for
the caller to check and recalculate. Applying refuses:

- changes to fixed values: the plan's id, its format and version, schedules, an item's key;
- an added item whose key is taken or does not match its own key;
- a change to an item that does not exist;
- anything that does not read back as a plan.

### Rebasing and conflicts

A change made from version *n* while the host is at *n+k* is rebased over the *k* changes made
since (`rebase`). These combine:

- different fields of the same task (Ana changes the duration, Ben the name);
- different tasks;
- items added by both people. Each new item stays right after the item it followed, so new tasks
  added at the same time keep their places.

These are conflicts, and the later change is not applied:

| Kind | Example |
|---|---|
| `BothChanged` | both set the duration of one task, to different values |
| `ChangedDeleted` | you renamed a task Ana deleted |
| `DeletedChanged` | you deleted a task Ana changed, or a summary Ana just put a task under |
| `BothMoved` | both reordered the task list |
| `SameNewKey` | both added an item with one key (a lease ran out) |
| `NoLongerFits` | your new assignment is to a task Ana deleted; your new, moved or indented subtask sat under a summary Ana deleted |

`Conflict::describe` turns each one into a sentence, e.g. *"Ana changed the duration of task
'Pour slab' at the same time"*. A value both people set to the same thing is no conflict, and
neither is the same move made by both (only the items both had before are compared).

A new item goes after the item it followed. A patch records the summary each task sits under
when it is new or came to sit under another summary (moved, indented, outdented:
`ListPatch::parents`). Either way round, a deleted summary never quietly takes someone's task
somewhere else:

- if someone else deleted that summary, a new task would land under another one: it is left out
  (`NoLongerFits`); a moved or indented one keeps its old place, its move dropped with the
  outline levels it set;
- deleting a summary someone else just put a task under is `DeletedChanged`: the summary stays
  (the rest of the deletion, its other subtasks, still goes in).

Deleting only a neighbouring task is no conflict; the new task stays under its summary. When a
move is dropped (`BothMoved`, or the case above), the outline levels it set go with it: kept
alone they would put tasks under summaries nobody chose.

Merging works field by field, and a field holding a list counts as one value. Two people adding
different predecessors to the same task at the same time is a conflict (`BothChanged` on
`predecessors`), not a merge. That is safe but coarse; finer merges of such lists can come later
if they turn out to matter.

### Host and replicas

`Host` holds the agreed plan, its `Version` and the last 1,000 accepted changes. `submit`:

1. returns `AlreadyApplied` for a change it has seen (the same `ChangeId` sent twice; it
   remembers the ids of the last 100,000 accepted changes, `Host::was_applied`);
2. returns `Resync` when the base is unknown or older than the kept changes, and refuses a
   change whose lists hold more items than a plan may, or whose order names an item twice
   (`check_size`: rebasing costs time in proportion to them);
3. rebases the change over everything since its base;
4. refuses it as a whole on any conflict (`Conflicts`);
5. applies it, checks it and recalculates, behind `guard::catch`. A plan out of range, a damaged
   patch, a caught panic, or a new item with an id above the host's counters (one no lease
   handed out) is `Refused`, and nothing changes;
6. bumps the version and returns the `Entry` for everyone, the author included. The entry carries
   the change's whole effect, worked out after recalculation, so every replica ends up with the
   host's plan exactly. A change with no effect makes no version (no journal record, no
   broadcast): it is answered as `AlreadyApplied`, and the author settles on the host's plan.

Values must come back from JSON exactly as they went: `serde_json` is built with
`float_roundtrip`. Without it some numbers (a resource's units of 300/1440, say) read back off in
the last place, the copy never matched the host's, and the replica sent its "change" for ever.
The `shared_editing` sweep sends every change, entry and whole plan through JSON.

After a restart, `Host::resume` continues at the version the plan was saved at, with the ids of
the changes accepted before that save (`Host::applied_ids`). `Host::replay` and
`Host::replay_lease` then apply the journal written since, entries and leases in order.

Each person's PlanCraft keeps a `Replica`:

- `confirmed`: the host's plan at its version;
- `pending`: everything this person changed that the host has not confirmed yet;
- `local`: `confirmed` with `pending` applied, which is what the person sees and edits.

A local edit hands the new plan to `edited`. `next_change` sends everything pending, at most one
change at a time; edits made while a change is on its way go with the next one. When the host's
entries come in (`receive`):

- someone else's change is applied to `confirmed`, and `pending` is rebased over it. Parts that
  clash are dropped and reported (`Merged::conflicts`); the rest of the person's work stays.
- our own change coming back confirms it; what remains pending is whatever the person did since.
- if the merged plan fails the checks (an assignment to a task someone deleted), the pending work
  is tried piece by piece. Pieces are a value, a new item, one item's changes, a deletion or an
  order, each tried twice so one that needs another goes in. Pieces that no longer fit are
  dropped and reported as `NoLongerFits`; all unconfirmed work is dropped when nothing fits or
  there are more than 200 pieces. Each piece is a full check and recalculation, so on a large
  plan this can take seconds: phase 3 runs merging off the user interface thread.
- if the host refuses a change for a reason this copy cannot see (nothing changed since it was
  sent, yet the host would not take it), all unconfirmed work is dropped rather than sent again
  and again.

A missing entry (`SyncError::Gap`), a `Resync` reply, or a reconnection calls `resync` with the
host's plan. The replica compares the old confirmed plan with the new one and rebases its
pending work over the difference, so work done while disconnected is kept, except where it
clashes. A change on its way when the connection dropped may have been applied, with the reply
lost: the replica asks the host (`Host::was_applied`) and passes the answer to `resync`, which
then treats that change as confirmed. Without that, someone who changed those values back
meanwhile would see their change silently undone when the old change was sent again. When the
host still has the missed entries, catching up with `Host::since` is better still: the
replica's own entry confirms its change by id.

### Ids

New tasks get their ids from the plan's counters. Two people adding a task at the same time
would take the same id. To prevent that:

- the host leases each replica a block of 1,000 ids of every kind (`Host::lease`), and moves its
  own counters past the block;
- the replica counts from its lease (`Replica::ids`) and asks for another block when
  `Replica::ids_left` runs low (phase 3). Its cursor never goes back, not even when an undo
  restores older counters, and it refuses a new block that starts below ids it already used;
- if a block runs out anyway, a clashing id is refused (`SameNewKey`, or `Exists` on apply), and
  two items are never merged into one;
- a lease past `limits::MAX_ID` is refused.

The host raises its counters above every id in use after each change (`fit_counters`), so the
saved file stays correct for later standalone use. A replica's own copy is not raised (that would
step into someone else's lease). A "save a copy" from a replica must call `fit_counters` first.

### Undo

Undo in a shared plan cannot restore a whole-project snapshot, because that would also undo
other people's changes made since. Shared plans undo with inverse patches instead
(`sync::reverse`): each undo step keeps the plan before and after the step, and undoing applies
`diff(after, before)` rebased over everything that changed since. If someone changed any of the
same values since, the undo is refused, nothing changes, and the app says what was changed; that
step leaves the undo list (it can no longer be taken back without undoing theirs), so the steps
before it stay within reach. Redo works the same way.

### Tests

- Unit tests (`sync/tests.rs`): round trips; field merges; each conflict kind; adds at the same
  time; duplicate sends; lost replies; hostile patches refused with the plan untouched (repeated
  or oversized orders, ids no lease handed out); resync; restart and replay; leases.
- Property sweep (`tests/hostile.rs` › `shared_editing`): three people make random edits (every
  edit in the hostile sweep, leveling and baselines included), and changes, replies and dropped
  connections arrive in random order. In the end, every copy equals the host's plan, schedules
  included; ids stay unique; the host's plan stays within limits; and an accepted change always
  applies on every copy. It checks that everyone agrees, not that nothing was undone: the unit
  tests cover changes that must not come back (lost replies).
- Speed (`tests/speed.rs`): one shared edit round on 2,000 tasks (edit, diff, host check and
  recalculation, replica update) takes about 90 ms here, with a 400 ms limit. The diff alone
  takes about 16 ms.

## Phase 2: the server (`plancraft-server`)

### Running it

```text
plancraft-server user add ana --role admin      # asks for a password twice
plancraft-server "/srv/Plans"                    # shares the folder until stopped
plancraft serve "/srv/Plans"                     # the same server, from PlanCraft's own program
```

- A crate with no user interface that depends only on `plancraft-core`: `plancraft-server`, with
  the same code behind `plancraft serve`. Plain threads, like the MCP server: a reader and a
  writer per connection, plus one for upkeep.
- It listens on port 47340 on every network unless `--port` / `--bind` say otherwise, and only
  when started. It refuses to start while nobody can sign in.
- Ctrl+C, or a service manager's stop signal, stops it cleanly: every plan is saved and its lock
  given back, and everyone is told, before the program exits. A server killed outright recovers
  from the journals.
- Its private folder (`--config`, by default `server` in PlanCraft's settings folder) holds its key
  pair (`server-key.json`) and the users file (`users.json`), both owner-only. With `--key-dir
  DIR` the key lives in a folder of its own instead: something given only user-management duties
  on the file level (an add-on built on the server's own users code) need not be able to read the
  key. Nothing else moves — the users file, the sign-in throttle's trusted list and the
  background files stay in `--config`. *Share Folder* always uses the default, so nothing
  changes for anyone who does not pass the flag.
- It announces itself on the network (mDNS) unless `--no-announce`. `--watch-stdin` is for
  *Share Folder* (phase 4): it says on standard output when it listens, and stops cleanly once its
  standard input closes. `--background` is for *Keep sharing* (phase 5): one per private folder,
  logging to its `server.log`, and stopped with `plancraft-server stop`.
- `plancraft-server user add|passwd|role|remove|list` manages people; `--password-stdin` reads
  the password from a script. `plancraft-server fingerprint` shows the key's fingerprint
  (`--key-dir` too, when the key is kept apart).

### The folder

- It serves the `.plancraft` files directly in the folder: no subfolders, hidden files, symbolic
  links or names spelled differently from the folder's own spelling (on Windows and the Mac,
  `plan.plancraft` and `Plan.plancraft` are one file and must never be shared twice).
- A plan opens when its first person asks for it and closes when its last person leaves (saved,
  lock given back). While shared, the server holds its lock file, so anyone opening the file
  directly sees "open in PlanCraft Server 0.6.0 on …". A plan that is open in PlanCraft elsewhere
  is not shared until it is closed there.

### Durability (`plan.rs`, `journal.rs`)

Each shared plan has a journal next to it (`.NAME.journal`, owner-only, one JSON record per line):

1. A header: the version the plan file holds, a hash (BLAKE2s) of that file, the run of the
   plan (`epoch`, see below) and the accepted change ids (`Host::applied_ids`).
2. Every accepted change, written and flushed to disk (`sync_data`) before anyone hears of it.
3. Every block of ids, written before it is handed out (`Host::replay_lease` on recovery).
4. A `saving` record with the new version and hash, just before the plan file is replaced.

The plan file is saved with `io::write_atomic` three seconds after changes stop, at least every
minute while they continue, once 64 MB were written to the journal, when the last person leaves
and when the server stops; the journal then starts afresh with a new header. It is written
through the file handle that created it, never by opening its name again, and the plan file is
saved with `Privacy::NoLinks`: a link planted in place of either is replaced, never followed.
Plan files, journals and lock files are opened with `io::open_regular`, which checks the file it
actually opened (not the name) and never blocks: a FIFO or device swapped in for a plan is
refused at once instead of hanging the plan's lock. Opening a plan:

- the file's hash matches the header: the file is at the header's version; replay what follows;
- it matches a `saving` record: the power failed after the plan was written but before the
  journal started afresh; the file is at that version, and only later records are replayed;
- neither: the file was changed outside the server (someone edited it while it was not shared).
  The plan starts a new run (`epoch`) at version 1, so no version from before is mistaken for one
  after; a copy reconnecting with an old epoch gets the whole plan. Changes in the journal that
  never reached the file are kept in a hidden `.NAME.journal unused <time>.journal` and logged.

A line cut short by a crash ends the journal. A damaged line (the header included) stops the
replay there; the journal is kept aside the same way, and the plan starts a new epoch, because
copies may know changes lost with the damaged part at versions this run will give to others. A
recovered plan is saved at once.

Any failed journal write (a full or failing disk), the save record and restarting the journal
included, ends all writing to it for good, from every connection: a half-written line followed by
more records would hide those records from recovery. The change is not confirmed, the plan is closed for everyone without
saving, and the next opening starts from what is on disk. If the plan file was changed on disk
while shared (someone ignored the lock), or replaced by a link, it is not overwritten: the shared
plan is saved to a new hidden `.NAME shared copy <time>.plancraft` instead (never through a link,
and not listed as a plan of its own, so it cannot bypass the plan's access rules), and the log
says so. The journal names that copy (in the save record, written before the copy, and then in
the header, `saved_to`): until a person keeps one version as
the plan (and removes the journal if they keep the outside one), the server refuses to open the
plan again, rather than starting afresh from the outside file and leaving every shared change in
the copy unnoticed. A plan file that cannot be written is tried again after 30 seconds. The
file's stamp after a save is taken from the file as written, before it takes the plan's name, so
another program's write landing just after is never taken for the server's own.

An editor cannot make a plan unusable:
- A change that would grow it beyond 56 MB as saved (below the 64 MB any plan file may hold) is
  refused (`Host::submit_checked`, before anything changes). Past a sixteenth of that, by an
  estimate counting each change eight times its size, the plan a change would make is measured
  exactly. Adding tasks grows a saved plan about 3.5 times the change; hostile minimal tasks
  about 40 times; overshooting would take over 120. The size starts from what the plan saves at
  when it opens, not the file's bytes (a compact file grows when saved), and a plan already
  over 56 MB as saved is not shared.
- While saves keep failing (a plan file made read-only), changes are refused once the journal
  holds 512 MB, half of what recovery reads, so the plan always opens again; until then they
  are accepted, and a save is tried at most every 30 seconds, not after each change.
- Each person gets 20 blocks of new ids in a row per plan, then one every 30 seconds, kept by the
  server across reopenings, so the ids (about a million blocks) cannot be used up.
- The host keeps at most 64 MB of recent changes for catching up (`sync::LOG_BYTES`), whatever
  their number.
- A change may set at most 256 values of one item (or of the plan), with names of at most 64
  characters, and 2,000,000 values in all (`sync::check_size`, before rebasing; room for a few
  values on every task and assignment of the largest plan): rebasing costs time in proportion to
  them, and one change of 300,000 made-up fields on one task held a plan for most of a minute.
- Large frames (over 1 MiB) from all connections together may hold at most 256 MB while they are
  read and handled (`server::MAX_INBOUND_BYTES`), one at a time per account; one that does not
  fit is answered "busy" and closes its connection, and the client sends it again after
  reconnecting. Once its length is known a frame must arrive within a minute, or longer at
  256 KB/s for a large one (`wire::frame_deadline`), so a sender trickling bytes cannot keep its
  room.

Nor can a viewer flood the others: who is where goes out from upkeep (every 200 ms at most),
not once per message, and one connection gets the whole plan at most every 2 seconds (asks
in between are answered once, from upkeep). The whole plan is written out once per version and
shared by every join and resync until it changes.

The server does not check whose block a new item's id came from: an undo may rightly bring back a
task with an id from someone else's block. Each copy refuses ids outside its own blocks instead
(`Replica::new_ids_outside_leases`).

### Protocol (`protocol.rs`)

One JSON object per frame, tagged by `type`; see the types for the fields.

- From PlanCraft: `hello`, `login`, `list`, `open` (with the version it already has and the change
  whose reply went missing), `change`, `lease`, `resync`, `presence`, `ping`; and, before opening
  a plan, `users`, `change_user`, `change_password` and `add_plan` (phase 6).
- From the server: `welcome` (with what it offers, phase 6), `logged_in` (with the person's role
  for the whole folder), `login_failed` (with how long to wait, and whether the name or password was wrong), `plans`,
  `opened` (the whole plan or only the missed changes, a lease for editors, whether the in-flight
  change went in, who is there), `entry` (to everyone, its author included), `rejected` (conflicts
  or a reason), `snapshot`, `leased`, `people`, `pong`, `error`, `closing`; and `users`,
  `password_changed` and `plan_added` (phase 6).
- A connection serves one plan once it has opened it. Its requests are handled one at a time, in
  order, under the plan's lock. A copy that reconnects (same `ClientId`) replaces its old
  connection, which is closed, and requests the old one still sends are dropped; so the answer to
  "did my change go in?" is final.
- Frames are capped before they are read: 64 KiB, except 65 MiB from an editor with a plan open
  (a plan's worth of new items) or from an editor of the whole folder before opening one (a plan
  to add), and 128 MiB from the server. Missed changes beyond 32 MB are sent
  as the whole plan instead.
- Signing in must take under 30 seconds in all (checked by upkeep, however slowly bytes trickle
  in) and 10 requests; at most half the connections may be waiting to sign in, and at most 4 from
  one address, counted before the connection's thread starts. 20 requests that
  are not understood close the connection. A connection idle for two minutes is closed (PlanCraft pings every 30
  seconds).
- Nothing that holds a plan waits on a connection: a connection whose messages pile up (4,096, or
  160 MB) is closed rather than holding everyone up, and catches up when it reconnects. When 512
  MB wait for everyone together, the connection holding the most is closed, not whoever sends
  next. A message to several people is held, and counted, once. So a reader that never reads, or asks for the whole plan over and over, only cuts itself
  off. Each frame counts its bytes back when it is dropped, sent or not.
- At most 64 connections, 16 from one address (each takes three file handles; macOS allows a
  program 256).
- A copy belongs to the person who opened it: another user cannot take over its connection.

### Signing in (`users.rs`)

- Argon2id hashes (`argon2`, pure Rust) in the users file; never the passwords, and never in debug
  output. The file is read again when it changes, so user commands take effect without a restart,
  on open connections too: someone removed or no longer allowed is disconnected within a moment,
  even if they only listen or ping.
- Roles: `viewer` (opens and watches), `editor` (also changes; for the whole folder, also adds
  plans), `admin` (also manages people from their own PlanCraft, phase 6; whoever runs the server
  manages them too, wherever it runs), and `none`; one for the whole folder plus any per plan. A plan someone may
  not open is not listed, and opening it gives the same answer as a plan that does not exist.
- Per-plan rules match plan names ignoring case and Unicode form (macOS stores accented names
  decomposed, people type them composed), one rule per plan: `--plan` must be a plan file name,
  and replaces a rule written another way. If a hand-edited file holds two rules for one plan,
  the stricter applies.
- After five failed sign-ins for one name from one address, or from one address for any names,
  each try waits twice as long as the last (1 s up to 15 minutes). A try counts as failed from
  the moment it starts, so tries sent at once cannot all slip through; names count per address,
  so nobody can lock someone out from another computer. Addresses count exactly, IPv6 too: on
  an office network every computer shares one /64. After 30 failures for one name from all
  addresses together, each try for that name waits up to a minute, so someone guessing from many
  addresses gets about a try a minute. Networks where that name signed in during the last 30
  days skip this wait (an IPv4 address, or an IPv6 /64, as a computer's temporary IPv6 addresses
  change within it), so the guesser cannot keep the real person out; ten failures for the name
  from inside such a network within the hour end that network's exemption, since one computer
  can use any address in a /64. The list is kept, owner-only, in `trusted-sign-ins.json` in the
  server's private folder (written from upkeep, never while a sign-in waits), so a restart does
  not lose it.
  Unknown names take as long to check as known ones; at most two passwords are checked at once.
- On Unix the key and users files are 0600 and made so again if loosened. On Windows they rely on
  the folder's permissions (owner-only access lists need platform code: phase 5).

### Encryption (`wire.rs`)

- Normal TLS through `rustls` needs `aws-lc-rs` or `ring`, which compile C and are banned by
  `deny.toml`. The server uses the Noise protocol instead: `Noise_NX_25519_ChaChaPoly_BLAKE2s`
  through `snow` with its pure-Rust crypto (no `ring`).
- The server has a long-term key pair (its two halves are checked to belong together on loading).
  A client learns its key in the handshake and checks it
  against the fingerprint it pinned on its first visit (`Trust::Pinned`), as SSH does; on a first
  visit (`Trust::FirstUse`) the person confirms the fingerprint the server prints at start-up.
- The password travels only inside the encrypted connection; tampered bytes end the connection.
- `rustls` with the `rustls-rustcrypto` backend stays the fallback if standard certificates are
  ever needed.

### Scope

The office network or a VPN; it is not meant to be exposed to the internet. 5–10 people at once is
the target, with no hard limit below the connection caps.

### Tests

- `plan/tests.rs`: crashes at each step of a save, a torn or damaged journal (a damaged header,
  a new epoch that sticks), a plan changed outside the server (with and without unsaved shared
  changes), a plan file changed or replaced by a link while shared, a plan open in PlanCraft
  elsewhere, reconnections and late requests, a copy taken over by someone else, a slow
  connection, a full disk for a change and for a save and nothing written after it (`/dev/full`,
  Linux), large journals saved early, catch-up too large, a plan grown too large and the size
  estimate's margin (hostile minimal items too), the shared queue budget (closing the connection
  holding the most, a broadcast counted once) and its byte counts, changes refused while saves
  fail and no save retried before its wait, the size measured as saved when a plan opens, a FIFO in place of the plan or journal, rationed leases across reopenings, access taken
  away.
- `tests/server.rs`: a real server over the network: sign-ins and access, refused requests,
  another protocol, a pinned client meeting another key, password guessing (one at a time and
  all at once), connections that never sign in or trickle bytes, a few computers holding every
  place for signing in, large frames from viewers,
  viewers flooding without reading, someone removed while signed in (requesting, listening or
  pinging, or kept out of one plan), two people editing, conflicts, viewers, saving when the last person leaves,
  restarts, stopping (also from another thread, as Ctrl+C does, with a large plan).
- `tests/garbage.rs`: every message type with junk in each field, at every stage of a connection,
  plus nearly-right changes and random patches. A panic hook fails the test on any panic in the
  process, even one a guard caught, and the shared plan must still read back within limits.
- `tests/cli.rs`: managing users and starting a server from the command line.

### Left for later phases

Both items left here were settled in phase 4: *Share Folder* runs the server as a separate program,
so it has its own lock identity, and the warning shown when a shared plan's file is opened directly
points to *Share Folder*, which offers that plan's folder.

## Phase 3: PlanCraft as a client

### Opening a plan

*File › Open from Server…* (also on the Start Page) asks for the server's address (`host`,
`host:port`, an IPv6 address; port 47340 when none is given), user name and password:

A web page (or a document, or a chat message) can start this for someone with a
`plancraft://` link:

```
plancraft://open?server=plans.example.com:47340&fingerprint=338c%20aede…&account=pat&plan=Alpha.plancraft
```

Every part works alone; `fingerprint` pins the server's key (a server showing another is
refused as a pinned one is). The link never carries a password, and nothing connects by
itself: it opens the window with the server, the account and the plan filled in, and the
person checks the fingerprint and signs in. A link never saves, edits, moves a plan or manages
people. Only the `open` form is understood; unknown parameters are ignored.

The app takes the `plancraft://` scheme: the Mac and Linux packages register it at install
(`CFBundleURLTypes`; `x-scheme-handler/plancraft` in the desktop entry), and on Windows, where
the app is a portable zip, the first run registers it in the person's own registry (no
administrator rights; *Project ▸ AI Agents* has the checkbox to give it back). A link clicked
while PlanCraft is already running opens a second window, as any second launch does.

- On the first visit the server's key fingerprint is shown before any password is sent; the
  person checks it against the one the server prints, and PlanCraft pins it in its settings once
  they sign in with it. A server showing another key later is refused (as SSH does), with a way to
  forget the old key if whoever runs the server says it changed.
- The settings remember servers (address, user name, fingerprint, last plan; never a password).
  The password is held only by the open window and by each open plan's link, to sign in again
  after the connection drops.
- Connecting, signing in and opening run on a background thread; the window keeps drawing.

The plan opens as a document with no file (`Document::shared`): no lock file, no file watching,
no Save (the server saves every change; *Save As* writes a copy of one's own, with its id
counters raised so it stands alone). Opening the same plan again from the same server shows the
open one. A viewer's plan refuses every change.

### Keeping it in step (`plancraft_server::link`)

Each plan opened from a server has a `Link` with two threads: a reader, and a session that owns
the `Replica` and the connection. Merging never runs on the app's thread.

- The app hands on each local edit as the plan before and after it, numbered. Edits are noticed
  in `Document::try_edit` itself, so the UI, undo and MCP agents all go the same way; several
  edits made in one frame go as one.
- The link hands back the plan to show with the number of the last edit it includes. The app
  shows it only when that is every edit handed on: a plan worked out before the person's latest
  edit never hides that edit. An edit made on a plan that was already behind (other people's
  changes arrived meanwhile) is fitted onto the current one (`rebase`); where both changed the
  same value, theirs stays and the person is told.
- Pings every 30 seconds; 75 seconds of silence counts as a lost connection. Reconnecting waits 1,
  2, 4 … up to 30 seconds between tries, signs in again and catches up with `known` and
  `in_flight` (missed entries, or the whole plan when the server has started a new run of it).
  Edits made offline wait and go out on reconnection.
- The server says which refusals are final (`for_good` on `error` and `closing`): no access, the
  plan gone, signed out for good, another protocol. Only those, a wrong password (the password
  changed) and a different server key stop the retries; the plan stays open as it is
  (read-only), with *Save As* to keep a copy, and opening it again from the server signs in
  afresh beside it. Anything else (the server starting, stopping or busy) is retried.
- A change the server cannot take for now (it cannot save the plan: `rejected` with `retry`) is
  kept and sent again after 30 seconds. One refused because the person may now only view the
  plan (`rejected` with their `role`) is kept, unsent, for *Save As*; the plan turns read-only.
  Other refusals drop the work and say why.
- Missed entries with a change on its way reconnect (the server then says whether that change
  went in); without one, the whole plan is asked for, once per connection (a new connection asks
  again). When catching up after reconnecting fails part way, the whole plan is asked for and
  what reopening said about the change on its way is kept for the answer (a resync's answer does
  not know of it): a change that went in is never sent again. Messages still arriving from a
  dropped connection are ignored. A plan from the server that cannot be read is not asked for
  again until the next connection.
- A wait before signing in again that the server asks for is kept to at most an hour.
- The latest plan for the app is kept in one slot, not queued: a window that runs no frames for a
  while holds one copy of the plan, not one per change that came in.
- The link asks for a new block of ids when fewer than 250 are left, and again 30 seconds after the
  server rationed it. Opened without a lease (the server rations them: 20 per person and plan,
  then one every 30 seconds), new items wait for one; changes to existing items go through. An
  edit adding more new items than a block holds (1,000) is refused with a message, rather than
  using ids no lease handed out; so is a new item whose id neither the current block nor the one
  before it handed out (an edit made before a new block arrived counts on from the old one, and
  past its end are someone else's ids). An edit fitted onto a plan that moved on counts its ids
  from the plan as it is now, raised only past its own new items.
- If the link's thread ever hits an internal error, the plan shows as signed out (never a link
  that silently stopped).

### What the person sees

- The status bar: a coloured dot and the server with *Connected*, *Sending*, *Connecting*,
  *Offline* or *Signed out* (details on hover), *view only* for viewers, and who else is in the
  plan. Tabs of plans opened from a server show 👥.
- The task table's indicators column marks tasks others are on (👥, with their names on hover):
  a warning, not a lock.
- Work that was dropped (it clashed with someone's change, or no longer fitted the plan) shows in
  a bar above the plan, with *Open Your Version*: the person's plan just before, as a new unsaved
  plan. While the bar shows, the plan counts as unsaved: closing it (or PlanCraft) first opens
  that version as a plan of its own, so it is asked about and kept by recovery copies.
- Changes not yet confirmed count as unsaved: closing asks, and *Save* there writes a copy.
- Undo passes over steps that no longer change anything (an edit the server did not keep).
- Addresses are compared in lower case without a final dot, so a known server typed another way
  is still known. A "first visit" to a server whose name matches a known one with another key
  warns that it may be another computer pretending to be it. A mistyped password after
  confirming a key goes back to the form, with the key still confirmed.
- Opening a plan's file directly while a server's journal sits next to it (the server has it
  open, or stopped before saving) warns to open it from the server instead.
- MCP agents attached to that PlanCraft edit through the same document and link; their changes go
  out labelled as an AI agent's (the server records the signed-in person as the author).

### Tests

- `crates/plancraft-server/tests/link.rs`: links against a real server: two people see each
  other's changes and places; edits made while the server is down go out when it is back; a clash
  is reported and both end with one plan; a viewer cannot change the plan; a changed password
  stops the retries; ids are topped up and too many at once are refused; an editor opened without
  a lease adds nothing until one comes; an editor made a viewer keeps unsent changes; a plan
  changed outside the server is loaded again.
- `crates/plancraft-server/tests/link_scripted.rs`: a link against a scripted server, for states
  a real server rarely reaches: a gap after reconnecting asks for the plan again; a gap with a
  change on its way reconnects; a gap while catching up does not send an applied change again; an
  edit right after a refused one is kept; an absurd wait before signing in again is not taken as
  none.
- The app's `shared_tests` (in `app.rs`): the real app with a plan from a real server: edits both
  ways, status bar, people and their tasks, Save; Save As writes a copy (it once froze the app);
  undo keeps others' changes and is refused over theirs; a viewer; closing disconnects; work the
  server dropped is kept when the plan closes; a signed-out plan is not reused; the journal
  warning. `dialogs/server.rs` tests the window's steps (first visit, pinned key, second visit,
  wrong password, another key, a mistyped password on a first visit).
- `hostile.rs` › `shared_editing` › `shared_undo_keeps_the_plan_valid`: random own edits, other
  people's edits and undo/redo on a shared document never panic (not even one a guard catches)
  and always leave a valid plan.

### Left for later

- Agents shown as "Claude for Ana" to the others needs the author to travel with each change;
  for now the label says it was an AI agent's.
- Who changed what recently (a list of the server's entries with their authors).
- *Open Your Version* opens the plan from just before the latest dropped work; earlier dropped
  work listed in the same bar is not in it.
- A hard lock on a task someone is editing (the marker is a warning only).
- A sweep property that a successful shared undo leaves every value others changed since as it
  was (the direct tests in `sync/tests.rs` and `workspace.rs` cover the known cases).

## Phase 4: discovery and sharing

### Finding servers (`plancraft_server::discovery`)

- PlanCraft's own mDNS (`plancraft_server::mdns`, pure Rust on the standard library's sockets and
  `socket2`; IPv4, 224.0.0.251). It replaced the `mdns-sd` library, which kept every record anyone
  sent with no limit on how many or for how long: a hostile computer on the network could fill
  memory in seconds. Ours does only what PlanCraft needs:
  - the responder answers questions about its one server (PTR, SRV, TXT, A; and the DNS-SD list
    of service types), announces it three times when it starts and on each network it joins
    (networks looked at again every 5 seconds, so starting before the network is up is fine),
    answers by multicast after a random 20–120 ms and at most once a second per network (put off,
    not dropped), answers one-shot queriers directly (their id and only their questions about us
    back, 10-second lifetimes, no cache-flush; 20 a second in all, 2 per querier, never to this
    computer's own addresses), sends everything with IP TTL 255, says goodbye when it stops (its
    PTR, SRV and TXT; not the host's address, which other servers on the computer share), and keeps
    nothing it hears;
  - the listener asks for PlanCraft servers (at once, then after 1, 2, 4… seconds, 30 seconds
    apart at most, so a server is heard again well within its records' 2-minute lifetime) and
    keeps only their records. Each server belongs to the computer that announced it (the packet's
    sender): only that computer can point it elsewhere, give its addresses or say goodbye for it.
    One computer holds at most 8 servers, 256 in all; a server not yet told where it is goes after
    20 seconds (and is the first to make room); 8 addresses each; nothing kept more than 3 minutes
    without being heard again, whatever lifetime it was sent with. A goodbye takes effect after a
    second, and the listener asks again at once (the server answers if it is still there). A fresh
    address with cache-flush replaces the old ones. Answers count only from the mDNS port. It wakes
    the window a few times a second at most when the list changes (no polling);
  - both drop, unread, every packet from a computer outside this computer's own networks (its
    address and the network's prefix length, so on Windows too; not network or broadcast
    addresses; RFC 6762 §11), so nothing from beyond the local network is heard or answered;
  - packets are read with every length, count, label and compression pointer checked (pointers
    only backwards, 64 at most; names of at most 255 bytes; 64 questions and 256 records read at
    most; 4 KiB of names decoded per packet at most, so a packet of long names pointing at each
    other costs little), and each side reads only what it needs (the responder a query's
    questions, the listener a response's records); `tests/mdns.rs` sweeps random bytes,
    mDNS-like packets and what several hostile computers could say.
  - IPv4 only: a server listening on one IPv6 address is not announced (people type its address);
    one listening on `[::]` is announced with its IPv4 addresses, which it accepts only where the
    system lets IPv6 sockets take IPv4 too (not by default on Windows: bind `0.0.0.0` there).
- A server announces `_plancraft._tcp` as "*folder* on *computer*", on each of the computer's
  networks (looked at again every 5 seconds, so new ones are announced on) when it listens on all
  of them, or on its one address's network. The announcement is withdrawn first thing when the server
  stops, so lists drop it at once. `--no-announce` (and the *List it for others on the network*
  box in *Share Folder*) turns it off; a server listening only on this computer (`--bind
  127.0.0.1`) never announces. The announcement points to `computer-plancraft.local`, not the
  computer's own `.local` name, which the system answers for (two answers with different addresses
  could make the system think another computer took its name). Container and virtual-machine
  interfaces, and VPN and overlay networks (WireGuard, Tailscale, ZeroTier, tunnels), are left out
  of announcing and listening.
- Announcing tells everyone on the network the folder's and the computer's names, on every
  network the computer joins while sharing (a laptop taken from the office to a café): the box's
  tooltip says so, and sharing stops when PlanCraft quits. The server also accepts connections on
  every network the computer is on (it listens on all of them; signing in is still needed).
- The *Open from Server* window lists the servers it hears of under *On your network*, each with
  its address; clicking one fills in its address. A ✔ (drawn beside the name, so no name can fake
  it) marks a server with an address whose key is already pinned, and that address is used over
  the "best" one, since anyone can add addresses to another server's announcement. It listens only
  while the window is open, and closing it never waits for the network.
- An announcement is anyone's word: its name is cut short with no control or invisible characters
  (direction overrides, zero-width and blank-looking characters, combining marks, variation
  selectors, tags) and no check marks or locks anywhere, and only addresses the window takes are
  offered (IPv4 addresses on the network first, then global IPv6; link-local IPv6 is passed over,
  as it needs an interface named, and loopback, which would point at whoever connects).
  It never vouches for a key: the fingerprint is still confirmed on the first visit and checked
  against the pin after that.
- No one computer can fill the list: the listener keeps 8 servers per sending computer (above),
  and `discovery::FoundList` counts what announcements say, at most 4 per host name and 4 per address
  (whatever the port), 64 in all, first come first kept. One computer sharing more than 4 folders
  shows 4 of them; the others are opened by typing the address. A server at an address whose key
  is trusted here always gets in and is listed first, once per trusted address (anyone can add a
  trusted address to an announcement; a second one claiming it is not taken in), under the name
  it had when its key was confirmed; trust is looked for among all the addresses given, not only
  the best few. The window shows them all, scrolling.
- Nothing announces or listens unless someone shares a folder or opens the window. Tests announce
  on a private mDNS port, so nothing reaches anyone listening on the usual one (the messages still
  go out on the network), with names unique to the run.
- System prompts: on Windows, the firewall asks the first time a folder is shared (the server
  listens on every network) and may ask when *Open from Server* first looks for servers (mDNS
  listens on UDP 5353). On macOS 15 and later, the first use of the local network asks for
  permission; the app's `Info.plist` explains why (`NSLocalNetworkUsageDescription`) and names the
  service (`NSBonjourServices`). Saying no there stops discovery and connections on the network.

### Share Folder (`plancraft_server::sharing`, the app's `dialogs::share`)

*File › Share Folder…* shares a folder from this PlanCraft:

- The server runs as a separate program, `plancraft serve --watch-stdin … -- FOLDER` (from an
  AppImage, the AppImage file: the executable's temporary mount goes away when PlanCraft quits,
  while the server is still saving; `APPIMAGE` counts only when PlanCraft runs inside that
  AppImage's mount, since every program an AppImage starts inherits it). It starts in the
  server's private folder, with the environment PlanCraft was started with (not its bundled
  libraries); the folder goes after `--`, so a name starting with "-", or reading like a command
  (`help`, `user`), is still a folder. Its fatal error is always one line (control characters in a
  folder's name become spaces). So:
  - the server has its own lock identity: it refuses a plan open in one of this PlanCraft's
    windows ("open elsewhere") until it is closed there, and a plan it shares warns when opened
    here directly, exactly as between two computers. The window lists the folder's plans open
    here;
  - a crash in one never takes the other down;
  - quitting PlanCraft, or a crash, closes the server's standard input and it stops cleanly: every
    plan saved, everyone told. It finishes that after PlanCraft is gone; its log writes, and the
    panic guard's, never panic on a closed pipe.
- The window shows the folder, the addresses people type (this computer's addresses, container
  and virtual-machine bridges left out, then its name as `computer.local`, looked up again every
  5 seconds, so a laptop moving between networks shows where it is now), and the key fingerprint
  people confirm, with
  copy buttons. *Open a Plan from It…* opens the *Open from Server* window on `127.0.0.1` with the
  key already trusted (this PlanCraft started that server); *Stop Sharing* saves and stops. The
  status bar shows *Sharing folder* while it runs. Sharing never starts by itself: the folder, port
  and the announcing choice are remembered for next time, nothing else.
- If the server stops by itself (it could not listen, the folder is gone, nobody may sign in) the
  window and a message say why, in the server's own words (its last log line, read to the end
  before deciding, and only when it is the server's own error; otherwise "stopped unexpectedly"
  or "stopped from outside PlanCraft"). Its log stays in the window. Starting can be cancelled.
- The server's state (ready, stopped) redraws the app at once; its log lines only while the log is
  unfolded in the open window, at most 4 times a second (a busy server logs a line per sign-in,
  plan and change). A server whose output has ended but that is not gone yet counts as stopping,
  so the app looks again rather than waiting for news that already came. The server's log never
  holds a name that is not a user's (it may be a password typed in the wrong box).
- The window scrolls when it is taller than the screen. A change to who may sign in still being
  made when the window closes is told when it is done (and the window shows it if reopened); the
  window looks at the users file every 2 seconds for changes made from the command line.
- The same window manages people: add (name, password, role), change a role, set or take away a
  role for one plan (*Plans…*, *Same as other plans*), change a password, remove (asked twice).
  It edits the server's users file directly (the one `plancraft serve user …` manages), so
  changes apply at once, also to people signed in now; passwords are hashed on a background
  thread and not kept once used. Changes take turns on a lock file beside the users file
  (`users::Users::change`: load, change, save while holding it; passwords are hashed before, so it
  is held briefly), in this PlanCraft and with `plancraft serve user …` alike, so no change is
  saved over by another made at the same moment. A change clears only the form it came from.
  Starting needs at least one person.
- A plan's file opened directly while a server's journal sits beside it says so, and *Share
  Folder* then offers that plan's folder: once the plan is closed here, sharing the folder saves
  the journal's changes into the file.

### Tests

- `crates/plancraft-server/tests/sharing.rs`: a folder shared through the real server program
  (ready line, signing in with the fingerprint shown, the plan's lock held and given back on
  stopping); a server that cannot start says why (also for a folder named "-…"); dropping the
  sharing (as when PlanCraft quits) stops the server and gives back the locks; a server whose
  output nobody reads any more still saves its plans and gives back their locks; a shared folder
  announced by the server itself, and an announcement on its own, are found on a private mDNS port
  and go away when stopped; any announcement reads safely (property test).
- `users` tests: changes made at the same time are all kept, a failed one saves nothing, the lock
  file is owner-only and never one a link points to; `tests/cli.rs`: `plancraft-server user add`
  waits for a change PlanCraft is making and keeps both.
- `discovery` tests: one computer cannot fill the list (per host name, per address), trusted
  servers still get in and come first.
- By hand, between two computers: `announce_for_others` on one and `hear_another_computer` on
  the other (`tests/sharing.rs`, ignored; `PLANCRAFT_MDNS_TEST_PORT` and `PLANCRAFT_MDNS_TEST_NAME`
  set on both). Checked Linux ↔ macOS and Linux ↔ Windows on one office network, each way.
- `sharing` unit tests: long lines cut without keeping the rest, a program replaced by an upgrade
  started from its name. `guard` tests: a caught panic still comes back with standard error closed.
- `mdns` unit tests: an announcement reads back and resolves, goodbyes remove at once, questions
  about the server are recognised, one-shot queriers get their id and short lifetimes, only
  neighbours are heard, a flood of records stays bounded and is forgotten in time, bad names
  (pointers to themselves or forwards, overlong names, reserved bits) are refused, compressed
  names read. `tests/mdns.rs`: random bytes and mDNS-like packets (property tests).
- `discovery` unit tests: the best address, names made safe (control and invisible characters,
  fake trust marks), every address kept best first, names that fit in one DNS label, container
  bridges left out (a Hyper-V external switch kept), this computer's addresses are ones the window
  takes.
- The app: `dialogs::share` tests add, change and remove people (and see people added from the
  command line), clear only the form a change came from, list only plans directly in the folder,
  run the AppImage only from inside it, offer this computer's `.local` name only when it can be
  typed, and draw the window with the reason and log of the last server (new log lines redraw
  the app only while it is unfolded); `dialogs::server` tests
  open the PlanCraft's own server without asking about its key (even over an old pin), fill in a
  found server's address (and only that), and prefer a trusted address an announcement gave over
  the "best" one; `shared_tests` checks that
  the journal warning offers the folder; `tests/cli.rs` runs Share Folder's server from the
  `plancraft` binary itself and sees it stop once let go.

### Left for later

- Moving the plans of the shared folder open here onto its server in one step (closing them here
  and opening them from it). *Move to Server* (phase 6) moves plans from anywhere else, but
  refuses a name the folder already has.

## Phase 5: packaging and services

### The server program in every package

`cargo xtask dist` ships `plancraft-server` next to the app: `bin/plancraft-server` in the Linux
tarball (and `install.sh` installs it), `plancraft-server.exe` in the Windows zip, and
`Contents/MacOS/plancraft-server` in the Mac app, signed and notarized with it. It is for a
computer with no desktop, where nobody runs PlanCraft (the Linux smoke test runs it on a clean
system). The AppImage keeps `PlanCraft-….AppImage serve`, which is the same server. PlanCraft
itself always runs its own program as `plancraft serve`, for *Share Folder* and *Keep sharing*.

### Docker

For a machine with no desktop, `plancraft-server` also runs as a container. Setup, settings, updating and backups are in [docker/INSTALL.md](../docker/INSTALL.md); the image is built from [docker/Dockerfile](../docker/Dockerfile). The image version must match the desktop app, because the protocol versions have to match.

### Keep sharing (per user, no administrator rights)

*Share Folder* has a box, *Keep sharing after PlanCraft quits, and whenever you log in*. With it
ticked, *Start Sharing* runs the server on its own (`plancraft serve FOLDER --background`) and has
the system start it at every login. It runs as the person, with their own private folder.

- The server in the background (`plancraft_server::background`) keeps in its private folder:
  - `background.lock`, locked for as long as it runs. The system gives the lock back when the
    program ends, crashed or not, so a lock nobody holds means no server, whatever else is there.
    One background server per private folder: a second one (a login while the first still runs)
    says so and ends with success, so no service manager keeps starting it.
  - `background.json`, written once it listens: the folder, address, fingerprint, version and
    whether it is listed. PlanCraft reads it (once a second) to show the window and the status
    bar as for its own server, also after PlanCraft restarts.
  - `background.stop`, made to ask it to stop: it saves every plan, tells everyone and ends.
    This is the same on every system, needs no signals or service manager, and only the private
    folder's owner can do it. A request left from before is cleared when a server starts.
  - `server.log`, its log (set aside as `server.log.1` at 1 MiB), since nobody reads a service's
    standard error. Why it could not start is written there too.
- The login item (`plancraft_server::login`) is the person's own and the only thing installed:
  - Linux: a systemd user unit, `~/.config/systemd/user/plancraft-server.service`
    (`Restart=on-failure`, 30 seconds apart, given up after 5 failures in 10 minutes; enabled and
    started with `systemctl --user`). It runs while the person is logged in; `loginctl
    enable-linger` keeps it running after they log out. Every word of its command line is quoted,
    with `%` and `$` doubled. `install.sh --uninstall` stops a server kept sharing from the copy
    it removes and takes its unit away.
  - macOS: a LaunchAgent, `~/Library/LaunchAgents/dev.plancraft.server.plist` (`RunAtLoad`,
    `KeepAlive` only after a failure, 30-second throttle, a minute to save its plans when launchd
    stops it; loaded with `launchctl bootstrap`). It shows under PlanCraft in System Settings ›
    Login Items. launchd has no limit on starts after failures: a server that can never start
    is tried every 30 seconds until *Don't Share at Login*.
  - Windows: a value named *PlanCraft Server* in the person's `Run` key (Task Scheduler's logon
    tasks need an administrator), started now as a detached process with no window. It shows in
    Task Manager › Startup apps, where it can also be turned off. Windows runs at most 260
    characters from the `Run` key, so plain words go unquoted, the usual private folder goes
    unsaid, and a folder whose path would make the line longer is refused. Logging off ends the
    server without a stop request (it has no window to be told): its plans are recovered from
    their journals when it next starts.
  - Names that a command line cannot carry are refused rather than mangled: line breaks and
    other control characters, names that are not valid text, and `%` on Windows. PlanCraft
    running from a disk image, a translocated copy or the temporary folder (by any of its names)
    is refused too: it would be gone by the next login.
- *Stop Sharing* asks the server to stop at once (so it stops even if PlanCraft quits next), takes
  the login item away, and waits for it (a minute at most) while the window says it is saving; on
  macOS the login item goes only once the server has stopped, as taking a LaunchAgent away
  signals it. A server asked to start a moment ago is first given time to take its folder, so
  the request is not cleared as stale; *Cancel* while the login item is still being set stops it
  once that is done. Quitting PlanCraft waits up to 10 seconds for that to finish.
- PlanCraft says when a server it saw sharing in the background stops by itself, and when one is
  set to start at login but is not running (with its log, and a *Don't Share at Login* button).
- The folder, port and listing are fixed while it runs: stop, change them and start again.

### Tests

- `background.rs`: the lock, the status, a status left by a crashed server (not believed), stop
  requests (seen once, one left from before ignored), someone looking while a server starts,
  links in the private folder refused, and the log set aside and read back.
- `login.rs`: the systemd unit, the LaunchAgent and the Windows command line each read back to
  exactly the command (with systemd's and Windows' own quoting rules), whatever the folder's
  name holds; names they cannot carry are refused.
- `tests/cli.rs`: a real `--background` server says where it listens, refuses a second one, stops
  on `plancraft-server stop`, and logs why it could not start.
- `tests/login.rs` (ignored: it installs a login item for a moment; it refuses to touch one that
  is already there): the system's own login item starts the server, a client signs in, and Stop
  Sharing's steps stop it and leave nothing behind. Run on Linux, macOS and Windows.
- The app's `dialogs::share` tests drive the window with a stand-in for the login items: start,
  find it again after a restart, stop, and *Don't Share at Login*.

### Left for later: the system-wide service

*Install PlanCraft Service*, system-wide for a dedicated office machine, with administrator
rights, removed from the same place it was installed from:

- a systemd system unit through `pkexec` on Linux;
- a LaunchDaemon on macOS;
- a Windows service through the `windows-service` crate (pure Rust).

It needs an account to run as, with access to the shared folder (on Windows, a virtual service
account and access rights on the folder), and owner-only access lists for the server's key and
users files on Windows.

## Phase 6: managing a server from PlanCraft

For a server nobody sits at (a container, a computer in a cupboard): admins manage people, and
anyone may change their password and editors put plans on it, from their own PlanCraft over the
server's encrypted connection. Nothing new listens anywhere. The command line and *Share Folder*
work as before, on the same users file.

### What a server offers

- `welcome` says what the server offers (`features`: `people`, `password`, `add_plans`); a server
  from before says nothing, and PlanCraft offers none of it there. The protocol number is
  unchanged: an older PlanCraft passes over the new fields, and PlanCraft never sends the new
  requests to a server that does not offer them.
- `logged_in` says the person's role for the whole folder, so PlanCraft offers only what they may
  do.
- Everything here happens on a connection that has signed in but not opened a plan (one with a
  plan open refuses it), one request at a time, each checked against the users file as it is
  now: someone demoted a moment ago is refused at their next request.

### People (`users`, `change_user`: admins)

- Only an admin of the whole folder (not of one plan) may see or change who may sign in. `users`
  answers with every person (name, role, rules for single plans; never a hash) and the folder's
  plans, to set rules for. `change_user` adds someone, changes a role (for the folder or for one
  plan, named as the folder lists it), takes a rule away, sets a password or removes someone, and
  answers with the list as it is then and what the change did.
- Changes go through `users::Users::change`, as the command line's and *Share Folder*'s do, so
  none is saved over by another made at the same moment. New passwords are checked and hashed
  first (two hashes at once at most, sign-ins included), and the admin's own role is checked
  again under the lock (`manage::change_users`).
- A server always keeps an admin: removing or demoting the last one is refused, so nobody locks
  everyone out of managing it from PlanCraft.
- After its own change the server reads the users file again at once, so access taken away
  applies to open plans at once, as for any change to the file (a change at the same length
  within the file system's time resolution would keep the file's stamp).
- The log says who changed what ("ada changed who may sign in: Added cleo (viewer).") and never a
  password.
- In PlanCraft: *Open from Server › Manage People…*, shown to admins once signed in: the same
  list and forms as *Share Folder* (`dialogs::people`), with *Refresh* for changes made elsewhere.

### Passwords (`change_password`: everyone)

- Anyone signed in may change their own password, giving the current one. A new one that is too
  short or too long is refused before the current one is checked; checking the current one
  counts like a sign-in (`Throttle::begin`), so guessing it there is as slow as at sign-in.
- In PlanCraft: *Open from Server › Change Password…* (the new one twice). The plans open from
  that server are given the new password (`Link::set_password`), so they sign in with it after a
  dropped connection; so are they when an admin changes their own password in *Manage People*.

### Adding plans (`add_plan`: editors)

- An editor or admin of the whole folder may add a plan under a new name, unless a rule keeps
  them from that name. The server reads it as it reads any file (limits apply, values out of
  range are clamped and logged), saves it as it saves plans, and lists it like the others.
- Never in place of anything (`manage::PlanToAdd::put`): not over a file, folder or link of that name;
  nor one differing only in case or Unicode form (one plan's rules cover both, and Windows and
  the Mac take them for one file); nor a plan shared now whose file was taken away by hand (its
  next save would land there); nor where the journal of a plan by that name was left (the server
  would take its changes for the new plan's). An empty file takes the name first (`create_new`,
  which also works on network shares without hard links), then the plan replaces it in one step:
  a crash leaves the plan or an empty file, never half a plan. New plan files are owner-only, as
  everywhere.
- Additions take turns in the server (after the plan is read), so two cannot take one name. A plan may save at 56 MB at
  most (as for sharing it), the folder may hold 10,000 plans, and each person may add 20 in a
  row, then one a minute (disk space).
- The plan travels as compact JSON inside the message: a string doubles every quote, so a
  pretty-printed plan near 56 MB would not fit in a frame. PlanCraft refuses a plan too large
  before sending it.
- An editor of the whole folder may send a frame a plan's size before opening a plan; a viewer
  still may not.

### Move to Server (PlanCraft)

*File › Move to Server…* is *Open from Server* for the plan open here: sign in, give it a name
on the server (its file's name, or else the plan's), *Move Here*. It goes as it is now, unsaved
changes included, opens from the server, and takes the place of the plan here, which closes
without asking: everything it held went to the server. Its file, if it has one, stays as it was
last saved. If the plan here changed while the upload and opening ran in the background, it stays
open beside the server copy instead: those later changes did not go to the server, and the window
says so. If the plan went but could not be opened from the server, the plan here stays open
and the window says so. A plan opened from a server is on one already, and is not offered.

### Tests

- `manage` unit tests: a plan is added but never over anything (any case, either Unicode form, a
  folder, a link, an old journal), odd names and plans leave nothing behind, an admin changes
  people but never leaves the server without one.
- `tests/manage.rs`, against a real server: what it offers and each person's role; an admin
  adds, changes and removes someone, who is shut out of open plans at once, and the log names
  who did it and never a password; only admins manage people, the last stays one, and a
  connection with a plan open refuses it; people change their own password, and guessing the
  current one is slowed down; editors add plans that others then open, never over one that is
  there or under a name a rule keeps them from; adding is rationed per person; a viewer cannot
  send a frame a plan's size.
- `tests/garbage.rs`: the new requests with junk in every field at every stage (an admin's
  connection is a stage of its own), changes to people with junk in one field at a time, plans
  to add with junk names and junk plans; the admin still manages people afterwards.
- `tests/server.rs`: viewers may only send small frames, also before opening a plan; an editor
  sends a plan's worth. `tests/link.rs`: a link given a new password signs in with it when it
  reconnects.
- The app: `dialogs::server` tests (an admin adds someone and changes their own password, only
  admins are offered Manage People, a plan moves and opens, the name it gets) and `shared_tests`
  (a moved plan takes the place of the one here; one changed while it moved stays open beside the
  server copy); `dialogs::share` tests the shared list of people.

### Left for later

- A changed password ending that person's other connections: they stay until they drop, as with
  `plancraft serve user passwd` (a link then signs in with the new password, if it was told).
- Removing and renaming plans on the server from PlanCraft.
