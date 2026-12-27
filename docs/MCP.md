# PlanCraft MCP server

PlanCraft includes a [Model Context Protocol](https://modelcontextprotocol.io) (MCP) server so AI agents such as
Claude Code can create, inspect and edit PlanCraft projects: tasks and WBS outlines, milestones, dependencies
(including links between documents), resources, assignments, calendars, time tracking, workload, resource
leveling, baselines, statistics and undo history.

The server is implemented in pure Rust in the `plancraft-mcp` crate (hand-rolled JSON-RPC 2.0, `tiny_http` for HTTP).
It supports MCP protocol revisions `2025-11-25`, `2025-06-18`, `2025-03-26` and `2024-11-05`.

## Ways to connect

| Mode | When to use | Command |
|---|---|---|
| stdio, via the desktop app binary | Work on files without the GUI open | `claude mcp add plancraft -- /path/to/plancraft mcp /path/to/project.plancraft` |
| stdio, standalone binary | Headless / CI / no GUI installed | `claude mcp add plancraft -- plancraft-mcp /path/to/project.plancraft` |
| stdio bridge to the running app (recommended for Claude Code) | See the agent's changes appear live in the GUI and undo them there | `claude mcp add plancraft -- /path/to/plancraft mcp --attach` |
| HTTP, live connection to the running app | MCP clients that speak HTTP | `claude mcp add --transport http plancraft http://127.0.0.1:7878/mcp --header "Authorization: Bearer <token>"` |

### stdio

The process reads newline-delimited JSON-RPC from stdin and writes responses to stdout (logs go to stderr).

```sh
# Build the standalone server
cargo build --release -p plancraft-mcp

# Register it with Claude Code (one or more documents; a missing file becomes a new, unsaved project at that path)
claude mcp add plancraft -- /abs/path/to/target/release/plancraft-mcp /abs/path/to/project.plancraft

# Several documents at once (cross-project work)
claude mcp add plancraft -- plancraft-mcp ~/plans/platform.plancraft ~/plans/app.plancraft

# No document: the agent can call new_project / open_project
claude mcp add plancraft -- plancraft-mcp
```

Use absolute paths: Claude Code may start the server from a different working directory.
Changes are kept in memory until the agent calls `save_project`.

### Live connection to the desktop app

When the server is started from the app (Project ▸ AI Agents ▸ Start server), the app serves MCP at
`http://127.0.0.1:7878/mcp` and shares its open documents with the agent: every agent edit appears immediately, is
labelled as an agent change in the undo history and can be undone with Ctrl+Z like any other edit.

Each time the server starts it creates a new random **bearer token**; every request must carry
`Authorization: Bearer <token>`, or it is refused with `401`. Plans hold people's names and rates, so another
program on the same computer must not be able to read or change them just by finding the port.

The app also writes the URL and token to a session file that only your user account can read
(`mcp-session.json` in PlanCraft's config directory; 0600 inside a 0700 directory on macOS and Linux). The
`--attach` bridge reads it, so Claude Code never needs the token itself and keeps working after the app restarts.
The bridge never sends the token itself, and checks that it is talking to that PlanCraft: each request carries a
fresh random `X-PlanCraft-Nonce` and, in `X-PlanCraft-Auth`, an HMAC-SHA256 keyed by the token over the nonce and
the body (in place of `Authorization: Bearer`); the app takes each nonce once and answers with `X-PlanCraft-Proof`,
an HMAC over the nonce, the status and its reply. A reply without a valid proof comes from another program
listening where PlanCraft was (it crashed and left its session file): nothing of it, not even its text in an
error, reaches the agent, and that program never learns the token:

```sh
claude mcp add plancraft -- /path/to/plancraft mcp --attach
```

For clients that connect over HTTP directly, copy the command with the current token from the AI Agents panel:

```sh
claude mcp add --transport http plancraft http://127.0.0.1:7878/mcp --header "Authorization: Bearer <token>"
```

The standalone binary can serve HTTP too. It writes a new token at startup to an owner-only file in PlanCraft's
config folder (`mcp-http-<port>.token`) and prints the file's path, never the token:

```sh
plancraft-mcp project.plancraft --http 127.0.0.1:7878
```

HTTP details (MCP "Streamable HTTP", JSON responses only):

* `POST /mcp` (or `/`) with a JSON-RPC message → `200 application/json`, or `202 Accepted` when the body only
  contained notifications. The server is stateless and issues no `Mcp-Session-Id`.
* Batches are accepted only from clients on protocol revisions before 2025-06-18 (which removed them). The revision
  comes from the `MCP-Protocol-Version` header; an unsupported value gets `400`, and a request without the header
  is taken as 2025-03-26, as the specification says.
* Messages must carry `"jsonrpc": "2.0"`, and request ids must be strings or integers.
* `GET /mcp` → `405` (no server-initiated SSE stream); `DELETE /mcp` → `200`.
* Security: bind to `127.0.0.1` (the default). Requests whose `Origin` header is not a localhost origin are rejected
  with `403`, and when bound to a loopback address the `Host` header must name a loopback host: `localhost`, a
  `.localhost` name or a loopback IP address (DNS-rebinding protection). Requests without the session's bearer
  token get `401` (tokens are compared in constant time). These checks run before the body is read.
* Limits: at most 32 connections at a time (more get `503`), 64 KiB of headers, bodies up to 32 MiB (`413`
  beyond), at most 10 s between reads, 10 s for the request line and headers and 60 s for the whole request (`408`). Each connection carries one request.
  Even with a token, do not bind to a public interface: traffic is not encrypted.

### Command line

```text
plancraft-mcp [FILE...] [--http [ADDR]] [--no-file-access] [--read-only]
plancraft-mcp --attach

  FILE...             .plancraft documents to open
  --http [ADDR]       serve HTTP on ADDR (default 127.0.0.1:7878) instead of stdio;
                      writes this session's bearer token to an owner-only file
  --attach            serve stdio by relaying to the running desktop app
  --no-file-access    refuse tools that open/create/link arbitrary paths
                      (saving open documents to their own path still works)
  --read-only         offer only the read-only tools (see below)
```

`--attach` relays to the desktop app's own server, so it takes no `--read-only`: tick *Read only* in
*Project › AI Agents* instead.

## Embedding (for the desktop app)

```rust
use std::sync::Arc;
use plancraft_mcp::{McpServer, ServerOptions, serve_http, run_stdio, workspace_from_files, HttpHandle};

// Live connection: share the app's workspace and repaint on agent changes.
let server = McpServer::with_options(shared_workspace.clone(), ServerOptions::default())
    .with_change_callback(Arc::new(move || egui_ctx.request_repaint()));
let token = plancraft_mcp::session::new_token();
let handle: HttpHandle = serve_http(Arc::new(server), "127.0.0.1:7878", &token)?; // stops on drop / handle.shutdown()
println!("{}", handle.url()); // http://127.0.0.1:7878/mcp; clients send `Authorization: Bearer {token}`

// `plancraft mcp FILE...` subcommand: stdio server.
let ws = workspace_from_files(&files)?;           // Result<SharedWorkspace, String>
run_stdio(&McpServer::new(ws))?;                    // std::io::Result<()>
```

`McpServer::handle_message(serde_json::Value) -> Option<serde_json::Value>` is the transport-agnostic entry point
(single messages and batches; `None` for notifications). The workspace mutex is held only while one request is
processed. Every mutation goes through `Document::try_edit(label, ChangeSource::Agent, …)`: it is undoable,
triggers recalculation, bumps the document revision and is rolled back entirely if the tool fails.

## Hostile input

Tool arguments are treated as hostile. Counts, durations, dates, numbers and text are capped
(`plancraft_core::limits`: e.g. 50,000 tasks, durations up to 5 years, dates 1900–2300); an edit that would go
beyond them is refused with an explanation and rolled back. A bug that panics inside a tool becomes a tool error
and the document is restored to its state before the call. Messages larger than 32 MiB are refused on both
transports. `crates/plancraft-mcp/tests/garbage.rs` calls every tool with every argument set to dozens of
junk values (and random JSON) and fails if anything panics, even inside the guard.

## Conventions for agents

These are also sent to the client as `instructions` in the `initialize` result.

* **Document selection** — every tool accepts an optional `document`: handle number (from `list_documents`),
  file path, file name/stem, or project name. Default: the active document.
* **Task references** — unique `id` (number; stable for the task's lifetime, preferred), exact name, or `"#N"`
  for row N. Outputs give both `id` and `row` (current position), plus `wbs`, outline `level`, kind
  (task/summary/milestone), critical flag, slack, % complete, resource names and predecessor text.
  Resources and calendars are referenced by id or name.
* **Dates** — `"YYYY-MM-DD"` or `"YYYY-MM-DD HH:MM"`. A bare date means the start of the working day (end of
  the working day for finish-type fields such as `finish`, `deadline`, `actual_finish`). Outputs use
  `"YYYY-MM-DD HH:MM"`.
* **Durations** — `"3d"`, `"4h"`, `"2w"`, `"1mo"`, `"1.5 days"`, `"3d?"` (estimated) or a number of working
  days. **Work** — `"16h"`, `"2d"` or a number of hours. **Lags** — `"2d"`, `"-1d"` (lead), `"50%"`, `"3ed"`
  (elapsed days). **Units** — `"50%"` or `0.5` (numbers above 10 are read as percentages).
  Outputs include human strings and machine values, e.g. `"duration": "5 days", "duration_minutes": 2400`.
* **Predecessors** — preferably an array of ids/names or `{"task": 12, "type": "SS", "lag": "2d"}` objects
  (`{"external_project": "Platform", "task": 7}` for cross-document links); a string uses Microsoft Project's
  Predecessors-column syntax with **row numbers** (`"3,5SS+2d"`).
* **Bulk creation** — `create_tasks` builds a whole WBS in one call and one undo step: nest with `children`
  (or flat items with relative `level`), give items a `key` and reference keys in other items' `predecessors`
  or milestone `members`.
* **Changes on disk** — when the file of the document a call worked on (or the active one) was changed on disk by
  another program (a second PlanCraft, the headless server, git, a sync tool) or deleted since it was opened or
  saved, the result carries a `disk_notice` (also appended to text-only results). `list_documents` and
  `get_project` show `disk`: `in_sync`, `changed`, `missing` or `no_file`. `reload_project` reads the file again;
  `save_project` refuses to overwrite a changed file unless `overwrite` is true. In the desktop app, a plan without
  unsaved changes reloads by itself.
* **Open in another PlanCraft** — when the plan is also open in another PlanCraft (another window, another
  server, someone on a shared folder; its lock file `.NAME.plancraft.lock` says who), `open_project`, `list_documents` and
  `get_project` show `open_elsewhere` ("ana in PlanCraft 0.7.0 on studio-pc since 2026-11-18 09:15") and results
  carry a `disk_notice`. The server holds the lock of each plan it has open and gives it back on close or exit.
* **Errors** — tool failures are returned as results with `isError: true` and an explanation (unknown
  arguments are reported with the list of valid ones); nothing is changed when a tool fails.

Example `create_tasks` call:

```json
{
  "tasks": [
    { "name": "Design", "children": [
      { "name": "Wireframes", "key": "wf", "duration": "3d", "resources": "Ana" },
      { "name": "Visual design", "key": "vd", "duration": "2d", "predecessors": [{ "task": "wf" }] }
    ]},
    { "name": "Build", "children": [
      { "name": "Frontend", "key": "fe", "duration": "5d", "predecessors": [{ "task": "vd" }] },
      { "name": "Backend", "key": "be", "estimate": { "points": 4 }, "predecessors": [{ "task": "wf", "type": "SS", "lag": "1d" }] }
    ]},
    { "name": "Launch", "milestone": true, "members": ["fe", "be"], "deliverable": "Live site" }
  ]
}
```

## Resources and prompts

| URI | Content |
|---|---|
| `plancraft://documents` | Open documents (JSON) |
| `plancraft://document/{handle}/project.json` | Full project in the `.plancraft` JSON format |
| `plancraft://document/{handle}/summary` | Markdown status summary (dates, progress, milestones, warnings) |
| `plancraft://document/{handle}/schedule` | Gantt-like text table |

`{handle}` may be `active`. Prompts: `plan_project` (goal, start, team) and `status_report` (document).

## Tools

All tools also accept the optional `document` argument (omitted below). Mutating tools return the updated
entity; read-only tools are annotated with `readOnlyHint`.

**Read-only mode** (`--read-only`, or *Read only* in the app's *AI Agents* window, `ServerOptions::read_only`):
the server lists only the tools marked *(read-only)* below, refuses the others with an error that says
why, and tells the agent in its `initialize` instructions. Agents can look at the open plans but not
change, save or export them (exports write files); a second guard refuses any edit, so a tool marked
read-only by mistake still cannot change a plan. Resources stay available, and of the prompts only
`status_report` (`plan_project` builds a plan). An agent already connected keeps the tool list it was
given: reconnect it after changing the setting. `plancraft-mcp --read-only FILE` still holds the plans'
lock files while it runs, so PlanCraft says they are open elsewhere. Read-only mode does not stop
`mspdi_changes` reading Microsoft Project XML files to compare them with a plan; `--no-file-access`
does.

### Documents

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `list_documents` *(read-only)* | – | List the project documents currently open in this PlanCraft session, with their handle numbers, file paths, unsaved-change flag and which one is active. Use the handle as the 'document' argument of other tools. |
| `new_project` | author, company, manager, **name**, notes, overwrite, path, start | Create a new empty project document and make it the active document. Optionally give a file path to save it immediately (required before it can be linked from other documents). |
| `open_project` | **path** | Open a .plancraft project file (or activate it if it is already open) and make it the active document. A Microsoft Project XML file or a spreadsheet is imported as a new unsaved document instead ('import_notes' lists what could not be carried over). |
| `open_server_plan` | **plan**, **server** | Open a plan kept on a PlanCraft Server, as the account this PlanCraft window is signed in as there, and make it the active document (live connection to the desktop app only; needs file access). Only a server the window is already signed in to can be named — a password is never taken from a tool call. The plan opens as it would from File ▸ Open from Server: every change is saved on the server. The call answers 'opening'; call it again with the same server and plan to hear how it went, and `list_documents` shows the plan once it is open. |
| `import_spreadsheet` | columns, date_order, name, **path**, preview, sheet | Import a task list from `.csv`, `.tsv`, `.xlsx`, `.xlsm` or `.xlsb` as a new unsaved document. Columns are matched to task fields by their headings; `columns` corrects them (heading or column number → `name`, `duration`, `start`, `finish`, `predecessors`, `resources`, `percent_complete`, `outline_level`, `wbs`, `milestone`, `notes`, `id`, or null). `preview: true` shows the headings, guesses and first rows without importing. Needs file access. |
| `export_csv` | columns, overwrite, **path**, table | Save one of the plan's tables as CSV. `tasks` (default): ID, WBS, outline level, name, duration, dates, % complete, work, cost, predecessors, resources, custom fields; `import_spreadsheet` reads it back. `resources`: the resource sheet with work, actual work, cost and overallocation. `assignments`: a row per resource on a task (units, work, actual work, cost, contour, dates). `time`: logged time, a row per timesheet entry. `columns` writes only the headings named (in the table's order); a name the table lacks is refused with its headings. Needs file access; replaces an existing file only with `overwrite`. |
| `export_mspdi` | overwrite, **path** | Save the plan as a Microsoft Project XML file. The document itself is not changed; `notes` lists what the format could not carry. Replaces only another Project XML file, and only with `overwrite`. Needs file access. |
| `mspdi_changes` *(read-only)* | offset, pairs, path | List what updating from a Microsoft Project XML file would change (default: the file the plan was imported or last updated from, unless that is on a network share), without changing anything. Each change has an `index`, the item (this plan's name for it), the field, the value here and in the file, `origin` (`file`: changed only in the file; `both`: changed here and in the file, ask the user; `unknown`: the plan is not linked to this file, check with the user) and `ticked` (suggested). Returns a `token` for `update_from_mspdi`, `linked_to` when the plan is linked to another path (a file at another path holding the same plan counts as linked), and `new_in_file` / `unmatched_here` (unmatched tasks; `pairs` matches them by hand). Lists 500 changes at a time (`offset`, `next_offset`). Needs file access. |
| `update_from_mspdi` *(destructive)* | all, changes, pairs, path, suggested, token | Take in changes from a Microsoft Project XML file as one undoable step and link the plan to the file as it is now. Changes not taken in are not offered again unless the file changes them once more. Choose with `changes` (indices) plus the `token` of the `mspdi_changes` they came from (refused if the plan or the file changed since), `suggested: true`, or `all: true`; without a choice it is refused while any change is `both` or `unknown`. A value changed both here and in the file keeps this plan's unless chosen (`kept_here` lists them); ticked removals delete items. Refused for plans opened from a server. Needs file access. |
| `save_back_mspdi` *(destructive)* | overwrite, path, preview, token | Write the plan's changes into the Microsoft Project XML file it is linked to, keeping everything in the file PlanCraft does not read: only the tasks, resources, assignments and calendars the plan changed are rewritten, and only the values PlanCraft keeps; items the plan deleted are deleted from the file. Call it with `preview: true` first (lists `in_file_now` / `after_saving`, returns a `token`), show the user `target` and the changes, then call it with the `token` (refused if the plan or the file changed since). Refused when the file changed in Project since the plan was last updated from it (`update_from_mspdi` first), the plan is not linked, the plan is opened from a server, or the linked file is on a network share. Nothing is written when nothing changes. `path` writes to another file (replacing only another Project XML file, with `overwrite`). The plan is then linked to the file written: `save_project` keeps that link. Needs file access. |
| `save_project` | path, overwrite | Save the document to its file. With 'path', save as a new file (relative links to external projects are rewritten so they keep working). Fails when another program changed the file since it was opened or last saved, unless overwrite is true. A plan opened from a PlanCraft Server is saved by the server: 'path' writes a copy of it. |
| `reload_project` | discard_changes | Read the document's file again and replace the open version with it, for example after another program, PlanCraft instance or git changed the file. One undoable step; `changes` summarizes how the file differed. Refused while the user has unsaved changes in PlanCraft (they choose in the app); unsaved changes made by agents are discarded only with discard_changes: true. |
| `close_project` | discard_changes | Close a document. Fails when it has unsaved changes unless discard_changes is true. Unsaved changes the user made in the app are never discarded. |
| `set_active_document` | – | Make another open document the active one (the default target of all tools and the document shown in the app). |
| `get_project` *(read-only)* | – | Get project information (name, dates, manager, file), settings (hours per day, currency, points, scheduling options), calendars and key statistics (task counts, late/critical tasks, work, cost, % complete, warnings). |
| `update_project` | author, calendar, company, critical_slack, currency, days_per_month, default_finish_time, default_start_time, duration_unit, earned_value_baseline, hours_per_day, hours_per_point, hours_per_week, manager, minutes_per_point, name, new_tasks_auto, notes, progress_from_time, start, status_date, use_resource_calendars | Update project properties and settings. Only the given fields change. |

### Tasks

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `list_tasks` *(read-only)* | filter, include_schedule, limit, max_level, offset, parent, search | List tasks in outline order with id, row, WBS, level, kind, duration, start/finish, % complete, critical flag, slack, work, predecessors and resources. Filter by category, search text or subtree. |
| `get_task` *(read-only)* | **task** | Get every detail of one task: schedule (early/late dates, slack), constraint, deadline, progress and actuals, estimate, cost, predecessors and successors, assignments, milestone membership, parent/children, baseline and variance, notes and warnings. |
| `create_task` | active, actual_duration, actual_finish, actual_start, after, bar_color, before, board_status, calendar, constraint_date, constraint_type, custom, deadline, deliverable, duration, effort_driven, estimate, estimated, finish, fixed_cost, focused_duration, ignore_resource_calendars, index, is_milestone, manual_finish, manual_start, mode, **name**, notes, parent, percent_complete, predecessors, priority, remaining_duration, resources, resume, safe_duration, show_on_board, show_on_timeline, start, task_type | Create one task. Position it with parent/after/before/index (default: appended at the top level). New tasks default to an estimated 1-day duration; set 'duration', 'estimate', 'predecessors', 'resources' etc. in the same call. For many tasks use create_tasks. |
| `create_tasks` | after, before, index, parent, **tasks** | Create a whole work breakdown structure in one call (one undo step). Items nest via 'children' (or flat items with 'level'); each item accepts every create_task field. Use 'key' on items and reference them in other items' 'predecessors' (e.g. [{"task": "design", "type": "FS"}]) or milestone 'members'. Returns the created ids. |
| `update_task` | active, actual_duration, actual_finish, actual_start, bar_color, board_status, calendar, constraint_date, constraint_type, custom, deadline, deliverable, duration, effort_driven, estimate, estimated, finish, fixed_cost, focused_duration, ignore_resource_calendars, is_milestone, manual_finish, manual_start, mode, name, notes, percent_complete, predecessors, priority, remaining_duration, resources, resume, safe_duration, show_on_board, show_on_timeline, start, **task**, task_type | Change any editable field of a task; only the given fields change. 'start'/'finish' create SNET/FNET constraints for auto-scheduled tasks. Returns the updated task. 'start', 'finish' or 'duration' on a summary schedules it manually (top-down planning); a manual summary reports its subtasks' span as `subtasks_start`/`subtasks_finish` (`subtasks_outside` when they run past it). |
| `update_tasks` | **updates** | Apply updates to several tasks in one call (one undo step). Each item is {"task": id, ...any update_task fields}. |
| `delete_tasks` | **tasks** | Delete tasks together with their subtasks, links, assignments and time entries. |
| `move_task` | after, before, index, parent, **task** | Move a task (with its subtasks) in the outline: before/after another task (taking that task's level), as the last child of a parent, or to a row index. |
| `indent_tasks` | **tasks** | Demote tasks one outline level, making them subtasks of the task above. |
| `outdent_tasks` | **tasks** | Promote tasks one outline level. |

### Milestones

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `create_milestone` | after, before, date, deadline, deliverable, index, members, **name**, notes, parent, predecessors, show_on_timeline | Create a milestone: a zero-duration checkpoint that is reached when all of its member tasks (local or in other documents) and predecessors finish. Members do not need to be linked individually. |
| `update_milestone_members` | add, **milestone**, remove | Add and/or remove member tasks of a milestone (local tasks or tasks in external projects). |
| `milestone_status` *(read-only)* | – | Status of every milestone: date, deadline, baseline, member count and completion, work-weighted progress, late and complete flags. |

### Dependencies & cross-project links

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `link_tasks` | lag, **predecessor**, **successor**, type | Create (or update) a dependency predecessor → successor with a type (FS/SS/FF/SF) and optional lag/lead. Circular dependencies are rejected. |
| `unlink_tasks` | predecessor, successor, tasks | Remove the dependency predecessor → successor, or with 'tasks' remove all links among the given tasks (a single task: all of its links). |
| `link_chain` | lag, **tasks**, type | Link the tasks in the given order (each one a predecessor of the next), like Microsoft Project's 'Link Tasks'. A summary listed together with any of its own subtasks is left out (listed in 'left_out_summaries'), so listing whole phases links their tasks one after another. |
| `list_dependencies` *(read-only)* | task | List dependency links (all, or those of one task) with predecessor/successor ids, names, rows, type and lag. External predecessors are included. |
| `add_external_project` | **path** | Register another .plancraft document so its tasks can be used as predecessors or milestone members (cross-project dependencies). Save the current document first so a relative path can be stored. |
| `remove_external_project` | **external_project** | Remove an external project and every link/milestone membership that references its tasks. |
| `list_external_projects` *(read-only)* | – | List the external projects registered in this document, with resolved paths, whether the file exists, last sync time and the cached tasks currently referenced. |
| `list_external_tasks` *(read-only)* | **external_project**, search | Read the other document from disk and list its tasks (id, name, dates, % complete, milestone flag) so you can pick one to link. |
| `link_external_task` | **external_project**, lag, milestone, successor, **task**, type | Use a task from an external project as predecessor of a local task (successor) and/or as a member of a local milestone. |
| `refresh_external_links` | – | Re-read every external project from disk, update the cached dates of referenced tasks and recalculate. Returns warnings for missing files or tasks. |

### Resources

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `list_resources` *(read-only)* | category, group, kind, overallocated_only | List resources with kind, category, capacity (max units), rate, total/actual work, cost, assignment count and an overallocated flag. |
| `get_resource` *(read-only)* | **resource** | Full details of a resource: rates, calendar, personal exceptions (time off), availability periods, assignments, logged time and overallocated days. |
| `create_resource` | accrue, calendar, category, cost_per_use, email, group, initials, kind, material_label, max_units, **name**, notes, overtime_rate, standard_rate | Create a resource (team member, team, partner company, vendor, contractor, equipment, facility, material or cost item). accrue sets when its cost books: start, prorated (default) or end. |
| `update_resource` | accrue, calendar, category, cost_per_use, email, group, initials, kind, material_label, max_units, name, notes, overtime_rate, **resource**, standard_rate | Change resource fields; only the given fields change. accrue: start / prorated / end. |
| `delete_resources` | **resources** | Delete resources together with their assignments and logged time. |
| `add_resource_exception` | end, name, **resource**, **start**, working_times, yearly | Add a personal calendar exception to a resource: time off (vacation, sick leave) when working_times is omitted, or altered working hours (e.g. part-time days). Tasks assigned to the resource are rescheduled around it. |
| `remove_resource_exception` | index, name, **resource** | Remove a personal calendar exception of a resource by index (from get_resource) or name. |
| `set_resource_availability` | max_units, periods, **resource** | Set date-bounded capacity of a resource (e.g. 50% in March, 200% after hiring). Replaces all availability periods; [] clears them. Optionally also set the default max_units. |

### Assignments

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `assign_resource` | contour, cost, **resource**, **task**, units, work | Assign a resource to a task (or update the existing assignment). Units default to 100%. Without 'work', work follows the task duration, or the task's estimate for the first assignment of an estimated task. Effort-driven tasks redistribute work among resources. 'cost' sets the fixed amount of a cost resource's assignment. |
| `update_assignment` | actual_work, assignment, contour, cost, resource, task, units, work | Change an assignment's units, work, actual work, contour or cost. Identify it by 'assignment' id or by 'task' + 'resource'. 'cost' is the fixed amount of a cost resource's assignment; other kinds are refused (their cost is calculated). |
| `unassign_resource` | assignment, resource, task | Remove a resource from a task. Identify the assignment by id or by 'task' + 'resource'. |
| `list_assignments` *(read-only)* | resource, task | List assignments (all, or for a task or a resource) with units, work, actual and remaining work, cost and dates. |

### Calendars

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `list_calendars` *(read-only)* | – | List working-time calendars with weekly hours, number of exceptions and how many tasks/resources use them. The project calendar is flagged. |
| `get_calendar` *(read-only)* | calendar, from, to | Show a calendar's work week and exceptions (holidays, altered days). With from/to, also list the effective working times of each day in that range (max 400 days). |
| `create_calendar` | copy_from, **name**, set_as_project_calendar, week | Create a calendar, copied from another calendar or from the standard Monday–Friday 08:00–12:00/13:00–17:00 week. Optionally set its work week in the same call. |
| `set_work_week` | calendar, days, name, week, working_times | Set the regular working times of some weekdays of a calendar. Give 'days' (e.g. ["monday", "friday"], or "weekdays", "weekend", "all") with 'working_times' ([] = non-working), and/or a full 'week' object. Can also rename the calendar. |
| `add_calendar_exception` | calendar, end, name, **start**, working_times, yearly | Add an exception to a calendar: non-working days (holiday, shutdown) when working_times is omitted, or special working hours for those days. Set yearly for recurring holidays. |
| `remove_calendar_exception` | calendar, index, name | Remove a calendar exception by index (from get_calendar) or by name. |
| `delete_calendar` | **calendar** | Delete a calendar. Tasks and resources using it fall back to the project calendar. The project calendar cannot be deleted. |

### Custom fields

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `list_custom_fields` *(read-only)* | – | List the project's custom fields (id, name, type, pick-list choices and how many tasks have a value). Set values with update_task's 'custom' argument. |
| `create_custom_field` | choices, **name**, type | Define a custom task field: text (optionally limited to a pick-list), number, cost, date, duration or flag (yes/no). Names are unique, ignoring case. |
| `update_custom_field` | choices, **field**, name | Rename a custom field or replace a text field's pick-list. Values already set are kept. |
| `delete_custom_field` *(destructive)* | **field** | Delete a custom field, its value on every task and its columns in saved tables. |

Set or clear values with the `custom` argument of `create_task`/`update_task`, e.g. `{"custom": {"Status": "In progress", "Budget": 1200, "Approved": true}}`. A `null` value clears a field. Tasks show their values under `custom`.

### Printing

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `set_page_setup` | footer, header, legend, margin_mm, orientation, pages_wide, paper, print_blank_pages, repeat_columns, scale_percent | Change the plan's Page Setup (saved with the plan, undoable). Omitted settings keep their values. Returns the whole setup. |
| `export_pdf` | footer, from, header, legend, margin_mm, orientation, overwrite, pages_wide, paper, **path**, print_blank_pages, repeat_columns, scale_percent, to, view | Print the plan to a PDF: the Gantt chart (`view: "gantt"`, the default), the Tracking Gantt with Baseline (`"tracking"`), the Multiple Baselines Gantt with Baseline, Baseline1 and Baseline2 bars (`"baselines"`), the task table alone (`"table"`), the Network Diagram (`"network"`), the Task Board (`"board"`) or the Critical Chain report (`"critical_chain"`: the chain, the focused and committed finish, each buffer's status, the fever chart and the finish date odds; only while the plan has Critical Chain on), paginated with the plan's Page Setup. Page Setup arguments apply to this export only. Needs file access; never replaces an existing file unless `overwrite` is true, and only writes `.pdf` files. |

Header and footer texts take codes: `[Project]`, `[Manager]`, `[Company]`, `[View]`, `[Date]`, `[Page]`, `[Pages]`, `[Start]` and `[Finish]`. `pages_wide: 0` prints the timescale at a fixed zoom instead of fitting it to pages.

### Progress and status date

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `update_progress_through` | date, mode, tasks | Update Project's "Update work as complete through": each task's % complete becomes what its schedule says at the end of `date` (`mode: "scheduled"`, the default), or only tasks that finish by then become 100% (`"zero_or_hundred"`). Progress already entered is never lowered. `date` defaults to the status date, else today. |
| `reschedule_uncompleted_work` | date, tasks | Update Project's "Reschedule uncompleted work to start after": work not done by the end of `date` moves after it and actual dates stay. A task in progress pauses at its stop and resumes after the date (earlier pauses stay); a task not started, and not already moved past the date by its links, gets a Start No Earlier Than constraint. Manually scheduled tasks and other constraints are left alone and listed under `skipped`. |
| `mark_on_track` | **tasks** | Set the tasks' % complete to what their schedule says at the status date (today if none is set), never lowering progress. |

Set the status date with `update_project` (`status_date`, or `null` for today). Tasks also take `actual_duration`, `remaining_duration` and `resume` in `create_task`/`update_task`. Task details show `stop` (end of the work done so far), `resume` (when the rest starts) and, for a split task, `parts` (the start and finish of each working part). Setting `resume` later than `stop` pauses the task there; a date before `stop` is refused, and `null` removes a pause still ahead. Progress fills the parts in order, so work done after a pause never lands inside it.

### Task Board

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `get_board` *(read-only)* | column, limit | The Task Board: its columns in order (name, id, Set % Complete, card count) with the cards in each (task id, row, name, % complete, resources, finish, milestone), at most 'limit' per column. A task's card sits in its Board Status column (the first column when it has none); summary tasks and tasks with show_on_board false have no card. Move cards with update_task (board_status) or move_cards. |
| `move_cards` | **column**, **tasks** | Move tasks' cards to a column (sets their Board Status). A column with a Set % Complete value also sets their % complete. Summary tasks have no card and are refused. |
| `add_board_column` | **name**, percent_complete, position | Add a column to the Task Board (to the right of the last one by default). Names are unique; a board has at most 100 columns. |
| `update_board_column` | **column**, name, percent_complete, position | Rename a Task Board column, move it to another position, or change its Set % Complete value. Omitted settings keep their values. |
| `delete_board_column` *(destructive)* | **column** | Delete a Task Board column; its cards move to the first remaining column (their tasks are kept). The last column can't be deleted. |

Tasks take `board_status` (a column name or id; `null` puts the card back in the first column) and `show_on_board` in `create_task`/`update_task`, and task details show both. The card moves after the call's other changes are scheduled, and an explicit `percent_complete` in the same call wins over the column's. Columns are given as a name or "B3" text, or as a number (always an id). A plan starts with Not Started, Next up, In progress and Done (Done sets 100%).

### Split tasks and recurring tasks

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `split_task` | **resume**, **start**, **task** | Split Task: the task's work stops at 'start' and goes on at 'resume', leaving a pause. The duration (the work) is unchanged, so the finish moves later. The pause moves with the task when its dates change. Splitting inside an existing pause lengthens it; work already done can't be split. Only auto-scheduled tasks with a duration can be split. |
| `set_split` | duration, length, part, split, **task** | Change the length of a task's split (its pause), numbered 1, 2, ... in order: the parts after it move. A length of 0 rejoins the parts on both sides. With 'part' and 'duration' instead, change the work in one part (numbered from 1); the task's duration changes by the difference. |
| `remove_splits` | **task** | Remove every split planned in the task, so its work runs without pauses. Pauses in work already under way (from a later resume date or reschedule_uncompleted_work) stay. |
| `create_recurring_task` | before, calendar, day, days, duration, end, every, ignore_resource_calendars, month, **name**, nth, occurrences, **pattern**, start, weekday, workdays | Create a recurring task: a summary task with one subtask per occurrence ("name 1", "name 2", ...), each starting no earlier than its date. Patterns: daily (every N days or N working days), weekly (every N weeks on given weekdays), monthly (every N months on a day, or the first..last weekday), yearly (a day or nth weekday of a month). End after a number of occurrences or by a date. An occurrence on a non-working day moves to the next working day. Resources assigned to the recurring task go to every occurrence; leveling never delays occurrences. Duration 0 makes recurring milestones. |
| `update_recurring_task` *(destructive)* | calendar, day, days, duration, end, every, ignore_resource_calendars, month, name, nth, occurrences, pattern, start, **task**, weekday, workdays | Change a recurring task's name, pattern, range, duration or calendar; omitted settings keep their values (switching between daily, weekly and monthly keeps 'every'; between monthly and yearly, the day). Occurrences move to the new dates in order, extra ones are deleted (refused when one has progress or logged time) and new ones get the resources of the first occurrence. Occurrences with progress keep their dates. Tasks added under the recurring task by hand are left alone. |

Task details show `planned_splits` (after how much work each pause comes, and its length), `recurrence` (the pattern in the words the tools take) and, for an occurrence, `occurrence_of`. Assign resources to a recurring task with `assign_resource` on the recurring task itself. Arguments that don't apply to the chosen pattern (e.g. `days` for monthly, `every` for yearly) are refused. A recurring task created `before` an occurrence goes above that occurrence's recurring task. An end date giving more than 999 occurrences is refused.

### Time tracking

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `log_time` | date, duration, hours, note, resource, **task**, update_progress | Record time a resource spent on a task (timesheet entry). Sets the task's actual start. Give 'hours' or 'duration'. If the task has exactly one assigned resource, 'resource' may be omitted. |
| `list_time_entries` *(read-only)* | from, limit, resource, task, to | List logged time with optional task/resource/date filters, with totals per resource and per task. |
| `delete_time_entry` | **entry** | Delete a logged time entry by id. |
| `update_progress_from_time` | – | Set each task's % complete from tracked work (actual ÷ planned), capped at 99% until the task is marked finished. |

### Critical Chain

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `set_chain_estimates` | **estimates** | Set tasks' focused (aggressive, about even odds) and safe (the usual safety, about nine in ten) estimates: `[{"task": 12, "focused": "3d", "safe": "5d"}]`; one left out stays, `null` clears it; zero, or safe shorter than focused, is refused. Only automatically scheduled, unstarted tasks with a duration use them; summary tasks, milestones and buffers have none. |
| `fill_chain_estimates` | percent | Give every task that would use estimates and has no focused one `percent` (1–100, default 50) of its duration as focused, and its duration as safe unless it has a safe estimate. Returns how many it filled. |
| `enable_critical_chain` | level, method, milestone_buffers, min_buffer, percent, whole_days | Turn Critical Chain mode on, or work it out again: tasks on their focused estimates, resources leveled (unless `level: false`), the resource-aware critical chain found, and each chain's safety pooled into a project buffer, feeding buffers (only as big as the room in front of the chain), phase buffers (after a chain that ends before a task held by a date (a Start No Earlier Than or Must Start On date of its own, or its summary's Start No Earlier Than date); they move nothing) and optionally milestone buffers. `method`: `cut_and_paste` (half the safety, default), `root_square_error` or `percent`. Settings left out keep their current values. Returns the chain, the buffers and the focused and committed finish (`dangling` lists chains no buffer protects and `overlaps` phase buffers running past the next phase's start; `warning` says what to do about either). Working it out again starts the buffers' tracking history afresh. Undoable. |
| `disable_critical_chain` *(destructive)* | – | Turn it off: buffers and the links it added go; durations (with work), constraints and leveling delays come back unless changed since. Estimates stay. Undoable. |
| `get_critical_chain` *(read-only)* | history | Settings, critical chain, buffers, dangling chains, overlaps (phase buffers running into the next phase), focused and committed finish, and each buffer's status (chain complete %, buffer used, fever chart zone `green`/`yellow`/`red`); `history: true` adds each buffer's recorded points. `enabled: false` when the mode is off. |
| `update_buffer_status` | date | After entering progress: each buffer gives up what its chain has used (a chain catching up gives some back), so the dates it protects hold until it runs out, and the day's status goes into the fever chart's history. `date` defaults to the status date, else today. |
| `simulate_finish` *(read-only)* | dates, histogram, runs, seed | Finish date odds (Monte Carlo): runs the plan `runs` times (default 1000) with durations drawn from focused and safe or three-point estimates, and returns the chance of the planned, committed and focused finish (and of any `dates`), the P50/P80/P90 dates, the tasks that most often set the finish, and with `histogram: true` the runs finishing on each day. The same `seed` gives the same numbers. |

`get_task` shows `focused_duration`, `safe_duration` and, for a buffer row, `buffer` (its kind, chain and what it protects); `create_task`/`update_task` take `focused_duration` and `safe_duration`. Buffers are task rows: leave them to `enable_critical_chain` and `update_buffer_status` rather than editing them.

### Analysis

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `get_schedule` *(read-only)* | hide_completed, max_level | Compact Gantt-like table of the whole outline: row, id, WBS, indented name, duration, start, finish, % complete, predecessors (row syntax), resources and flags (summary/milestone/critical/manual/warning). Best first call to understand a project. |
| `critical_path` *(read-only)* | near_critical_slack | List the critical tasks (zero or critical-threshold total slack) in start order, plus optional near-critical tasks, with the project finish date. |
| `get_workload` *(read-only)* | from, granularity, include_assignments, resources, to | Time-phased workload per resource: planned load vs capacity (hours) and utilization per day/week/month, overallocated periods and days, total/actual work, complexity points, and estimated work of unassigned tasks. Defaults to the project span by week. |
| `get_overallocations` *(read-only)* | max_days, resource | Days on which resources have more work than capacity, with load, capacity and the tasks causing it. |
| `level_resources` | clear_existing, max_delay_days, resources | Resolve overallocations by delaying tasks (leveling delay), visiting tasks by start, priority and slack. Started, manual and must-start/finish tasks are not moved. Undoable. |
| `clear_leveling` | – | Remove all leveling delays. |
| `project_statistics` *(read-only)* | – | Project statistics: dates, duration, work, cost, % complete, task counts (complete, in progress, late, critical), overallocated resources, baseline variance, milestone status and earned value (SPI/CPI, needs a baseline). |
| `set_baseline` | baseline, roll_up_from_subtasks, roll_up_to_summaries, tasks | Save the current start, finish, duration, work and cost into a baseline (Baseline, or Baseline1-10) for all tasks or the given tasks. Variance is measured against Baseline; the numbered ones keep earlier snapshots (e.g. one per phase). Saving for selected tasks can roll the new values up into their summary tasks. Overwrites what the baseline held for those tasks. |
| `set_interim_plan` *(destructive)* | **copy**, **into**, tasks | Copy plan values between the current schedule, baselines and interim plans (Start1/Finish1 .. Start10/Finish10). Copying into an interim plan copies start and finish only; copying a baseline into another baseline copies all its values; tasks with no value in the source lose theirs in the target. Copying an interim plan into a baseline copies its start and finish; an existing baseline keeps its other values, a new one takes them from the current schedule. |
| `clear_baseline` *(destructive)* | baseline, interim_plan, tasks | Remove a baseline (default Baseline) or an interim plan from all tasks (or the given tasks). |
| `list_baselines` *(read-only)* | – | Every baseline (Baseline, Baseline1-10) and the interim plans that hold values: per slot the number of tasks with a value, when it was last saved, its start and finish, and its total work and cost. Also says which baseline variance and earned value use. |
| `get_variance` *(read-only)* | baseline, only_slipped, tasks | Compare current schedule with a baseline per task (default Baseline): start/finish variance (working time), duration, work and cost variance. |

Baselines are named `baseline` (or `0`) and `baseline1` … `baseline10` (or `1` … `10`); interim plans `interim1` … `interim10`. `get_task` adds `other_baselines` and `interim_plans` when a task has values there. `set_baseline`, `set_interim_plan` and `clear_baseline` cover the entire project when `tasks` is left out; an empty `tasks` list is refused. Copying from a baseline or interim plan that holds no values for the tasks is refused rather than erasing the target. Choose the baseline earned value uses with `update_project` (`earned_value_baseline`: 0–10 or a name); project settings show it.

### History

| Tool | Arguments (required in **bold**) | Description |
|---|---|---|
| `undo` | steps | Undo the last change(s) to the document (changes made by the user in the app or by the agent). In a plan opened from a server, a change someone else changed since is not undone: it stops there and says why. |
| `redo` | steps | Redo the last undone change(s). |
| `get_history` *(read-only)* | limit | List the undoable changes (most recent first) with who made them (user or agent), plus redo availability, revision number and unsaved-changes flag. |
