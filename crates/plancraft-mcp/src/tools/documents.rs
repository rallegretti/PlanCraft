//! Document-level tools: open, create, save, close, select and project settings.

use plancraft_core::dates::prelude::*;
use std::path::PathBuf;

use plancraft_core::duration::DurationUnit;
use plancraft_core::limits::MAX_MINUTES;
use plancraft_core::model::{FILE_EXTENSION, Project};
use plancraft_core::report;
use plancraft_core::workspace::{ChangeSource, Document, OpenStatus};
use serde_json::{Value, json};

use super::*;
use crate::args::*;
use crate::server::{doc_at, doc_at_mut};
use crate::views;

pub fn tools() -> Vec<Tool> {
    vec![
        Tool::new(
            "list_documents",
            "List open documents",
            "List the project documents currently open in this PlanCraft session, with their handle numbers, file paths, unsaved-change flag and which one is active. Use the handle as the 'document' argument of other tools.",
            json!({ "type": "object", "properties": {}, "additionalProperties": false }),
            list_documents,
        )
        .read_only(),
        Tool::new(
            "new_project",
            "Create a new project",
            "Create a new empty project document and make it the active document. Optionally give a file path to save it immediately (required before it can be linked from other documents).",
            json!({
                "type": "object",
                "properties": {
                    "name": string("Project name."),
                    "start": date("Project start date (defaults to today)."),
                    "path": string("Optional .plancraft file path to save the new project to."),
                    "overwrite": boolean("Allow overwriting an existing file at 'path' (default false)."),
                    "manager": string("Project manager."),
                    "company": string("Company."),
                    "author": string("Author."),
                    "notes": string("Project notes."),
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            new_project,
        ),
        Tool::new(
            "open_project",
            "Open a project file",
            "Open a .plancraft project file (or activate it if it is already open) and make it the active document. A Microsoft Project XML file (.xml, MSPDI) or a spreadsheet (.csv, .xlsx, .xlsm, .xlsb; columns guessed from their headings, see import_spreadsheet to choose them) is imported as a new unsaved document instead (opening it again while that import is unsaved activates it): 'import_notes' then lists what could not be carried over, and save_project with a .plancraft 'path' keeps it as a plan.",
            json!({
                "type": "object",
                "properties": { "path": string("Path of the .plancraft file to open, or of a Microsoft Project .xml file or spreadsheet to import.") },
                "required": ["path"],
                "additionalProperties": false
            }),
            open_project,
        ),
        Tool::new(
            "open_server_plan",
            "Open a plan shared on a PlanCraft Server",
            "Open a plan kept on a PlanCraft Server, as the account this PlanCraft window is signed in as there, and make it the active document. \
             Only a server the window is already signed in to (a plan from it is open) can be named: PlanCraft connects with that sign-in, \
             never with a password from a tool call. The plan opens in the window as it would from File > Open from Server, and every change \
             is saved on the server. Opening takes a moment: the result says 'opening', and calling open_server_plan again with the same server \
             and plan says how it went (list_documents shows it once it is open). Nothing else is needed from the person, who sees the plan open.",
            json!({
                "type": "object",
                "properties": {
                    "server": string("The server's address, host or host:port (e.g. office-pc or office-pc:47340)."),
                    "plan": string("The plan's name on the server, e.g. \"Plan.plancraft\"."),
                },
                "required": ["server", "plan"],
                "additionalProperties": false
            }),
            open_server_plan,
        ),
        Tool::new(
            "save_project",
            "Save a project",
            "Save the document to its file. With 'path', save as a new file (relative links to external projects are rewritten so they keep working). Fails when another program changed the file since it was opened or last saved, or when 'path' names another existing file, unless overwrite is true. A plan opened from a PlanCraft Server is saved by the server: 'path' writes a copy of it.",
            schema(
                json!({
                    "path": string("Optional new file path (Save As)."),
                    "overwrite": boolean("Replace the file even if another program changed it since it was opened or last saved, or replace the existing file at 'path' (default false). Check with the user first."),
                }),
                &[],
            ),
            save_project,
        ),
        Tool::new(
            "export_mspdi",
            "Export Microsoft Project XML",
            "Save the plan as a Microsoft Project XML (MSPDI) file that Microsoft Project and other planning tools can open. The document itself is not changed. 'notes' lists what the format could not carry (for example three-point estimates or Task Board columns). A relative path is relative to the PlanCraft process's working folder.",
            schema(
                json!({
                    "path": string("File path ending in .xml (added when missing)."),
                    "overwrite": boolean("Replace an existing Microsoft Project XML file at 'path' (default false). Other .xml files are never replaced. Check with the user first."),
                }),
                &["path"],
            ),
            export_mspdi,
        ),
        Tool::new(
            "close_project",
            "Close a project",
            "Close a document. Fails when it has unsaved changes unless discard_changes is true. Unsaved changes the user made in the app are never discarded: ask the user to save or close the document.",
            schema(json!({ "discard_changes": boolean("Close even if there are unsaved changes made by agents (default false). Never discards the user's own unsaved changes.") }), &[]),
            close_project,
        )
        .destructive(),
        Tool::new(
            "reload_project",
            "Reload a project from disk",
            "Read the document's file again and replace the open version with it, for example after another program, PlanCraft instance or git changed the file (results then carry a 'disk_notice', and 'disk' in list_documents is \"changed\"). The reload is one undoable step. Refused while the user has unsaved changes in PlanCraft: they choose in the app (Reload or Keep Mine), or save. Unsaved changes made by agents are discarded only with discard_changes: true. 'changes' summarizes how the file differed from the open version.",
            schema(
                json!({ "discard_changes": boolean("Discard unsaved changes made by agents (default false). Never discards the user's own unsaved changes.") }),
                &[],
            ),
            reload_project,
        )
        .destructive(),
        Tool::new(
            "set_active_document",
            "Switch active document",
            "Make another open document the active one (the default target of all tools and the document shown in the app).",
            json!({
                "type": "object",
                "properties": { "document": document_prop() },
                "required": ["document"],
                "additionalProperties": false
            }),
            set_active_document,
        ),
        Tool::new(
            "get_project",
            "Get project information",
            "Get project information (name, dates, manager, file), settings (hours per day, currency, points, scheduling options), calendars and key statistics (task counts, late/critical tasks, work, cost, % complete, warnings).",
            schema(json!({}), &[]),
            get_project,
        )
        .read_only(),
        Tool::new(
            "update_project",
            "Update project settings",
            "Update project properties and settings. Only the given fields change.",
            schema(
                json!({
                    "name": string("Project name."),
                    "start": date("Project start date (tasks without predecessors or constraints start here)."),
                    "manager": string("Project manager."),
                    "company": string("Company."),
                    "author": string("Author."),
                    "notes": string("Project notes."),
                    "status_date": date_or_null("Status date used for progress/late calculations (null = today)."),
                    "currency": string("Currency symbol, e.g. \"$\" or \"€\"."),
                    "hours_per_day": number("Working hours in one 'day' of duration (default 8)."),
                    "hours_per_week": number("Working hours in one 'week' of duration (default 40)."),
                    "days_per_month": integer("Working days in one 'month' of duration (default 20)."),
                    "default_start_time": string("Default task start time \"HH:MM\"."),
                    "default_finish_time": string("Default task finish time \"HH:MM\"."),
                    "duration_unit": string_enum("Unit used to display durations and to read bare numbers.", &["minutes", "hours", "days", "weeks", "months"]),
                    "hours_per_point": number("Work represented by one complexity point, in hours."),
                    "minutes_per_point": integer("Work represented by one complexity point, in minutes."),
                    "calendar": calendar_ref("Project base calendar."),
                    "new_tasks_auto": boolean("New tasks are auto-scheduled (true) or manual (false)."),
                    "use_resource_calendars": boolean("Assigned tasks follow resource calendars and personal time off."),
                    "progress_from_time": boolean("Compute task % complete from tracked time automatically."),
                    "earned_value_baseline": { "type": ["integer", "string"], "description": "Baseline earned value is measured against: 0-10 or \"baseline\"..\"baseline10\" (default Baseline)." },
                    "critical_slack": duration("Tasks with total slack at or below this are critical (default 0)."),
                }),
                &[],
            ),
            update_project,
        ),
    ]
}

fn list_documents(ctx: &Ctx, _a: &Args) -> ToolResult {
    ctx.with_workspace(|ws| {
        let docs: Vec<Value> = ws.docs.iter().enumerate().map(|(i, d)| views::document_brief(d, ws.active == Some(i))).collect();
        Ok(json!({
            "documents": docs,
            "active": ws.active_doc().map(|d| d.handle),
            "hint": if ws.docs.is_empty() { "No document is open: call new_project or open_project." } else { "" },
        }))
    })
}

fn today() -> Date {
    plancraft_core::dates::today()
}

/// Adds the `.plancraft` extension when missing and makes the path absolute.
fn with_extension(path: &str) -> PathBuf {
    let p = PathBuf::from(path);
    let p = if p.extension().is_none() { p.with_extension(FILE_EXTENSION) } else { p };
    if p.is_absolute() { p } else { std::env::current_dir().map(|c| c.join(&p)).unwrap_or(p) }
}

fn new_project(ctx: &Ctx, a: &Args) -> ToolResult {
    let name = a.req_str("name")?.trim().to_string();
    if name.is_empty() {
        return err("'name' must not be empty");
    }
    let start = match a.get("start") {
        Some(v) => parse_date(v, "start")?,
        None => today(),
    };
    let path = match a.str("path")? {
        Some(p) if !p.trim().is_empty() => {
            ctx.require_file_access("Saving to a file path")?;
            let p = with_extension(p.trim());
            if p.exists() && !a.bool("overwrite")?.unwrap_or(false) {
                return err(format!("{} already exists; use open_project to open it, or pass overwrite: true", p.display()));
            }
            Some(p)
        }
        _ => None,
    };
    let mut project = Project::new(name, start);
    for (key, field) in [
        ("manager", &mut project.manager),
        ("company", &mut project.company),
        ("author", &mut project.author),
        ("notes", &mut project.notes),
    ] {
        if let Some(v) = a.str(key)? {
            *field = v.to_string();
        }
    }
    let out = ctx.with_workspace(|ws| {
        let handle = ws.add(project, None);
        let i = ws.index_of(handle).ok_or_else(|| missing("just added"))?;
        if let Some(p) = path
            && let Err(e) = doc_at_mut(ws, i)?.save_as(&p)
        {
            ws.close(handle);
            return Err(e.into());
        }
        Ok(project_overview(doc_at(ws, i)?))
    })?;
    ctx.mark_changed();
    Ok(out)
}

fn open_project(ctx: &Ctx, a: &Args) -> ToolResult {
    ctx.require_file_access("Opening files")?;
    let path = a.req_str("path")?.trim().to_string();
    let p = PathBuf::from(&path);
    let p = if p.exists() { p } else { with_extension(&path) };
    let out = ctx.with_workspace(|ws| {
        let before = ws.docs.len();
        let handle = ws.open(&p)?;
        let i = ws.index_of(handle).ok_or_else(|| missing("opened"))?;
        let created = ws.docs.len() > before;
        let doc = doc_at_mut(ws, i)?;
        if created && doc.imported {
            // An agent's import is the agent's unsaved work (it may save or close it).
            doc.user_changes = false;
        }
        let mut out = project_overview(doc);
        if doc.imported && doc.path.is_none() {
            set(&mut out, "import_notes", json!(doc.load_notes));
        }
        Ok(out)
    })?;
    ctx.mark_changed();
    Ok(out)
}

/// `open_server_plan`: queued for the app, which holds the sign-ins; see
/// [`plancraft_core::workspace::Workspace::request_agent_open`]. Called again for the same plan,
/// it says how the opening went.
fn open_server_plan(ctx: &Ctx, a: &Args) -> ToolResult {
    ctx.require_file_access("Opening plans")?;
    let server = a.req_str("server")?;
    let plan = a.req_str("plan")?;
    let out = ctx.with_workspace(|ws| {
        // How an earlier request stood, if it is finished (reading it ends it); else ask now.
        let open = match ws.agent_open(server, plan).filter(|o| o.status.done()) {
            Some(o) => o,
            None => ws.request_agent_open(server, plan).map_err(ToolError)?,
        };
        let mut out = json!({ "server": open.server, "plan": open.plan });
        match &open.status {
            OpenStatus::Opened(h) => {
                set(&mut out, "status", json!("open"));
                set(&mut out, "document", json!(h));
                set(&mut out, "hint", json!("The plan is open in PlanCraft (already, or just now)."));
            }
            OpenStatus::Refused(why) => {
                set(&mut out, "status", json!("refused"));
                set(&mut out, "why", json!(why));
                set(&mut out, "hint", json!("Not opened: {why}"));
            }
            OpenStatus::Pending | OpenStatus::Opening => {
                set(&mut out, "status", json!("opening"));
                set(
                    &mut out,
                    "hint",
                    json!("Call open_server_plan again with the same server and plan to hear how it went; list_documents shows the plan once it is open."),
                );
                let known: Vec<Value> = ws.signed_in_servers().map(|(s, u)| json!({ "server": s, "account": u })).collect();
                if !known.is_empty() {
                    set(&mut out, "signed_in", json!(known));
                }
            }
        }
        Ok(out)
    })?;
    ctx.mark_changed();
    Ok(out)
}

fn save_project(ctx: &Ctx, a: &Args) -> ToolResult {
    let overwrite = a.bool("overwrite")?.unwrap_or(false);
    let new_path = match a.str("path")? {
        Some(p) if !p.trim().is_empty() => Some(with_extension(p.trim())),
        _ => None,
    };
    let out = ctx.with_doc(a, |doc| {
        if doc.shared.is_some() {
            // The server saves a shared plan; a path saves a copy of it, as Save As does in the app.
            let Some(p) = &new_path else {
                return err("this plan is opened from a server, which saves every change; pass 'path' to save a copy of your own");
            };
            ctx.require_file_access("Saving a copy")?;
            if p.exists() && !overwrite {
                return err(format!("{} already exists; pass overwrite: true to replace it (check with the user first)", p.display()));
            }
            doc.save_copy(p)?;
            return Ok(json!({ "saved": true, "copy": true, "document": doc.handle, "path": p.display().to_string() }));
        }
        match &new_path {
            Some(p) => {
                let same =
                    doc.path.as_ref().is_some_and(|cur| std::fs::canonicalize(cur).ok() == std::fs::canonicalize(p).ok() && p.exists());
                if same {
                    // Saving to its own file is a plain Save, with the same check for changes
                    // made by another program.
                    if overwrite { doc.save_overwriting()? } else { doc.save()? }
                } else {
                    ctx.require_file_access("Saving to a new path")?;
                    if p.exists() && !overwrite {
                        return err(format!(
                            "{} already exists; pass overwrite: true to replace it (check with the user first)",
                            p.display()
                        ));
                    }
                    doc.save_as(p)?
                }
            }
            None => {
                if doc.path.is_none() {
                    return err("the document has never been saved; pass 'path' to choose a file");
                }
                if overwrite { doc.save_overwriting()? } else { doc.save()? }
            }
        }
        Ok(json!({
            "saved": true,
            "document": doc.handle,
            "path": doc.path.as_ref().map(|p| p.display().to_string()),
        }))
    })?;
    ctx.with_workspace(|ws| {
        ws.keep_locks();
        Ok(())
    })?;
    ctx.mark_changed();
    Ok(out)
}

fn export_mspdi(ctx: &Ctx, a: &Args) -> ToolResult {
    ctx.require_file_access("Exporting files")?;
    let overwrite = a.bool("overwrite")?.unwrap_or(false);
    let raw = a.req_str("path")?.trim();
    if raw.is_empty() {
        return err("'path' is empty");
    }
    let ext = plancraft_core::mspdi::EXTENSION;
    let path = PathBuf::from(raw);
    let path = match path.extension() {
        None => path.with_extension(ext),
        Some(e) if e.eq_ignore_ascii_case(ext) => path,
        Some(_) => return err("'path' must end in .xml"),
    };
    let path = if path.is_absolute() { path } else { std::env::current_dir().map(|c| c.join(&path)).unwrap_or(path) };
    if path.exists() {
        if !overwrite {
            return err(format!("{} already exists; pass overwrite: true to replace it (check with the user first)", path.display()));
        }
        // .xml files are everywhere (build files, settings): only another Project file is replaced.
        if !plancraft_core::mspdi::is_mspdi_file(&path) {
            return err(format!("{} is not a Microsoft Project XML file, so it is not replaced; choose another path", path.display()));
        }
    }
    // Copy the plan, then write without holding the workspace.
    let project = ctx.read(a, |doc| Ok(doc.project.clone()))?;
    let notes = plancraft_core::mspdi::save(&project, &path)?;
    Ok(json!({ "path": path.display().to_string(), "tasks": project.tasks.len(), "notes": notes }))
}

fn close_project(ctx: &Ctx, a: &Args) -> ToolResult {
    let discard = a.bool("discard_changes")?.unwrap_or(false);
    let out = ctx.with_workspace(|ws| {
        let i = Ctx::doc_index(ws, a)?;
        let doc = doc_at(ws, i)?;
        if doc.user_changes {
            // The user's unsaved work is theirs to keep or throw away, not an agent's.
            return err(format!(
                "'{}' has unsaved changes made by the user in PlanCraft; ask the user to save or close it (save_project saves it)",
                doc.title()
            ));
        }
        if doc.dirty && !discard {
            return err(format!("'{}' has unsaved changes; call save_project first or pass discard_changes: true", doc.title()));
        }
        let handle = doc.handle;
        let name = doc.project.name.clone();
        ws.close(handle);
        Ok(json!({
            "closed": handle,
            "name": name,
            "active": ws.active_doc().map(|d| d.handle),
            "remaining": ws.docs.len(),
        }))
    })?;
    ctx.mark_changed();
    Ok(out)
}

/// Whether an agent may replace the document's open version (see `reload_project`).
fn may_reload(doc: &Document, discard: bool) -> ToolResult<()> {
    if doc.user_changes {
        // The user's unsaved work is theirs to keep or throw away, not an agent's.
        return err(format!(
            "'{}' has unsaved changes made by the user in PlanCraft, and reloading would discard them; ask the user to choose in PlanCraft (Reload or Keep Mine) or to save the plan",
            doc.title()
        ));
    }
    if doc.dirty && !discard {
        return err(format!(
            "'{}' has unsaved changes made by agents; pass discard_changes: true to discard them, or call save_project first",
            doc.title()
        ));
    }
    Ok(())
}

fn reload_project(ctx: &Ctx, a: &Args) -> ToolResult {
    let discard = a.bool("discard_changes")?.unwrap_or(false);
    let (handle, path) = ctx.read(a, |doc| {
        if doc.shared.is_some() {
            return err("this plan is opened from a server: other people's changes arrive by themselves, and there is no file to reload");
        }
        let Some(path) = doc.path.clone() else {
            return err("the document has never been saved, so it has no file to reload");
        };
        may_reload(doc, discard)?;
        Ok((doc.handle, path))
    })?;
    // Read without holding the workspace, so a slow disk never stalls the app.
    let (project, notes, stamp) = plancraft_core::workspace::read_for_reload(&path)?;
    let out = ctx.with_workspace(|ws| {
        let i = ws.index_of(handle).ok_or_else(|| ToolError("the document was closed while its file was being read".into()))?;
        let doc = doc_at_mut(ws, i)?;
        // The user may have edited or saved it meanwhile.
        may_reload(doc, discard)?;
        if doc.path.as_ref() != Some(&path) {
            return err("the document was saved under another name while its file was being read; call reload_project again");
        }
        if !doc.dirty && stamp.is_some() && doc.disk_stamp() == stamp {
            let mut out = project_overview(doc);
            set(&mut out, "reloaded", json!(false));
            set(&mut out, "message", json!("the document already matches its file"));
            return Ok(out);
        }
        let changes = plancraft_core::watch::compare(&doc.project, &project);
        doc.reload_from(project, notes.clone(), stamp, ChangeSource::Agent)?;
        let mut out = project_overview(doc);
        set(&mut out, "reloaded", json!(true));
        set(&mut out, "changes", json!(changes));
        if !notes.is_empty() {
            set(&mut out, "load_notes", json!(notes));
        }
        Ok(out)
    })?;
    ctx.mark_changed();
    Ok(out)
}

fn set_active_document(ctx: &Ctx, a: &Args) -> ToolResult {
    let out = ctx.with_workspace(|ws| {
        let i = Ctx::doc_index(ws, a)?;
        ws.active = Some(i);
        Ok(views::document_brief(doc_at(ws, i)?, true))
    })?;
    ctx.mark_changed();
    Ok(out)
}

/// Project info + settings + calendars + statistics.
pub fn project_overview(doc: &Document) -> Value {
    let p = &doc.project;
    let st = report::project_stats(p);
    json!({
        "document": doc.handle,
        "project": views::project_info(doc),
        "settings": views::settings_json(p),
        "calendars": p.calendars.iter().map(|c| views::calendar_brief(p, c)).collect::<Vec<_>>(),
        "statistics": views::stats_json(p, &st),
        "external_projects": p.external_projects.iter().map(|e| json!({ "name": e.name, "path": e.path })).collect::<Vec<_>>(),
    })
}

fn get_project(ctx: &Ctx, a: &Args) -> ToolResult {
    ctx.read(a, |doc| Ok(project_overview(doc)))
}

fn update_project(ctx: &Ctx, a: &Args) -> ToolResult {
    ctx.edit(
        a,
        "Update project settings",
        |p, _| {
            for (key, field) in [
                ("name", &mut p.name),
                ("manager", &mut p.manager),
                ("company", &mut p.company),
                ("author", &mut p.author),
                ("notes", &mut p.notes),
            ] {
                if let Some(v) = a.str(key)? {
                    *field = v.to_string();
                }
            }
            if let Some(c) = a.str("currency")? {
                p.settings.currency = c.to_string();
            }
            if let Some(h) = a.f64("hours_per_day")? {
                if !(0.5..=24.0).contains(&h) {
                    return err("'hours_per_day' must be between 0.5 and 24");
                }
                p.settings.time.minutes_per_day = (h * 60.0).round() as i64;
            }
            if let Some(h) = a.f64("hours_per_week")? {
                if !(1.0..=168.0).contains(&h) {
                    return err("'hours_per_week' must be between 1 and 168");
                }
                p.settings.time.minutes_per_week = (h * 60.0).round() as i64;
            }
            if let Some(d) = a.u64("days_per_month")? {
                if !(1..=31).contains(&d) {
                    return err("'days_per_month' must be between 1 and 31");
                }
                p.settings.time.days_per_month = d as i64;
            }
            if let Some(t) = a.str("default_start_time")? {
                p.settings.time.default_start_time = parse_hhmm(t, "default_start_time")?;
            }
            if let Some(t) = a.str("default_finish_time")? {
                p.settings.time.default_finish_time = parse_hhmm(t, "default_finish_time")?;
            }
            if let Some(v) = a.get("duration_unit") {
                p.settings.duration_unit =
                    parse_enum::<DurationUnit>(v, "duration_unit", &["minutes", "hours", "days", "weeks", "months"])?;
            }
            if let Some(h) = a.f64("hours_per_point")? {
                // NaN fails every comparison, so test for the valid range, not the invalid one.
                let minutes = h * 60.0;
                if !(minutes.is_finite() && minutes >= 0.5 && minutes <= MAX_MINUTES as f64) {
                    return err("'hours_per_point' must be at least one minute (0.0167 hours) and at most 5 years");
                }
                p.settings.minutes_per_point = minutes.round() as i64;
            }
            if let Some(m) = a.u64("minutes_per_point")? {
                match i64::try_from(m) {
                    Ok(m) if (1..=MAX_MINUTES).contains(&m) => p.settings.minutes_per_point = m,
                    _ => return err("'minutes_per_point' must be from 1 to 5 years of minutes"),
                }
            }
            if let Some(v) = a.get("calendar") {
                p.calendar = resolve_calendar(p, v)?;
            }
            if let Some(b) = a.bool("new_tasks_auto")? {
                p.settings.new_tasks_auto = b;
            }
            if let Some(b) = a.bool("use_resource_calendars")? {
                p.settings.use_resource_calendars = b;
            }
            if let Some(b) = a.bool("progress_from_time")? {
                p.settings.progress_from_time = b;
            }
            if let Some(n) = super::analysis::baseline_number(a, "earned_value_baseline")? {
                p.set_earned_value_baseline(n)?;
            }
            if let Some(v) = a.get("critical_slack") {
                p.settings.critical_slack = parse_duration_value(p, v, "critical_slack")?.0;
            }
            if a.is_clear("status_date") {
                p.status_date = None;
            } else if let Some(v) = a.get("status_date") {
                p.status_date = Some(parse_date(v, "status_date")?);
            }
            if let Some(v) = a.get("start") {
                p.start = parse_dt(p, v, false, "start")?;
            }
            Ok(())
        },
        |doc, _| Ok(project_overview(doc)),
    )
}
