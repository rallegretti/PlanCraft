//! Update from Microsoft Project XML: list what a changed Project XML file would change in a plan,
//! and take those changes in (see `plancraft_core::mspdi::update`).

use std::collections::BTreeSet;
use std::path::PathBuf;

use plancraft_core::model::Project;
use plancraft_core::mspdi::update::{self, Origin, Update, What};
use serde_json::{Value, json};

use super::*;
use crate::args::*;

/// The most changes listed in one reply (`offset` lists the next ones).
const MAX_LISTED: usize = 500;
/// The most unmatched tasks listed on each side.
const MAX_UNMATCHED: usize = 500;
/// The longest item name in a reply.
const LONGEST_LABEL: usize = 200;

pub fn tools() -> Vec<Tool> {
    let pairs = json!({
        "type": "array",
        "description": "Tasks matched by hand: a task the file names differently, paired with this plan's task (ids from 'new_in_file' and 'unmatched_here').",
        "items": {
            "type": "object",
            "properties": {
                "file_task": integer("The task's id in the file (from 'new_in_file')."),
                "task": integer("This plan's task id (from 'unmatched_here').")
            },
            "required": ["file_task", "task"],
            "additionalProperties": false
        }
    });
    let path = string(
        "The Microsoft Project XML (.xml) file. Default: the file the plan is linked to (the one it was imported or last updated from), unless that is on a network share. A relative path is relative to the PlanCraft process's working folder.",
    );
    vec![
        Tool::new(
            "mspdi_changes",
            "List changes in a Microsoft Project XML file",
            "Compare the plan with a Microsoft Project XML file (typically one edited in Microsoft Project since the plan was imported from it) and list what updating from it would change, without changing anything. Each change has an 'index', the item (this plan's name for it), the field, the value here and in the file, and 'origin': \"file\" (changed only in the file), \"both\" (changed here and in the file: ask the user which to keep), or \"unknown\" (the plan is not linked to this file, so which side changed it is not known: check with the user). 'ticked' says whether it is suggested. 'linked_to' names the file the plan is linked to when that is another path. 'new_in_file' and 'unmatched_here' list tasks left unmatched, for 'pairs'. Pass 'token' and the indices to update_from_mspdi. Changes are listed 500 at a time ('offset' for the next). Needs file access, also on a read-only server.",
            schema(
                json!({
                    "path": path.clone(),
                    "pairs": pairs.clone(),
                    "offset": integer("The first change to list (default 0)."),
                }),
                &[],
            ),
            mspdi_changes,
        )
        .read_only(),
        Tool::new(
            "update_from_mspdi",
            "Update from a Microsoft Project XML file",
            "Take in changes from a Microsoft Project XML file as one undoable step (see mspdi_changes), and link the plan to the file as it is now. Changes not taken in are NOT offered again unless the file changes them once more, so choose with the user. Choose with 'changes' (indices from mspdi_changes) and 'token' (from the same mspdi_changes, with the same 'path' and 'pairs': refused if the plan or the file changed since), with suggested: true for the suggested ones, or with all: true for every one. Without a choice, it is refused while any change is \"both\" or \"unknown\". Ticked removals delete items from the plan.",
            schema(
                json!({
                    "path": path,
                    "pairs": pairs,
                    "changes": { "type": "array", "items": { "type": "integer" }, "description": "The indices of the changes to take in (from mspdi_changes, with its 'token'). The rest are left out for good." },
                    "token": string("The 'token' mspdi_changes returned with the indices."),
                    "suggested": boolean("Take in the suggested changes ('ticked'), leaving changes made both here and in the file as this plan has them. Check with the user first."),
                    "all": boolean("Take in every change, the file's value winning everywhere. Check with the user first."),
                }),
                &[],
            ),
            update_from_mspdi,
        )
        .destructive(),
        Tool::new(
            "save_back_mspdi",
            "Save back to a Microsoft Project XML file",
            "Write the plan's changes into the Microsoft Project XML file it is linked to, keeping everything in the file PlanCraft does not read: only the tasks, resources, assignments and calendars the plan changed are rewritten, and only the values PlanCraft keeps; items the plan deleted are deleted from the file. Refused when the file changed in Project since the plan was last updated from it (update_from_mspdi first), or the plan is not linked to a file. Call it with preview: true first and show the user 'target' and the changes; then call it again with the preview's 'token' (refused if the plan or the file changed since). 'path' writes the result to another file instead (the linked one stays as it is; replacing an existing file needs overwrite: true, and only another Project XML file is replaced). The plan is then linked to the file written: save it (save_project) to keep that link. Nothing is written when nothing changes.",
            schema(
                json!({
                    "path": string("Write to this .xml file instead of the linked one (relative to the PlanCraft process's working folder)."),
                    "preview": boolean("List what changes in the file without writing it (default false)."),
                    "token": string("The 'token' a preview returned: the write is refused if the plan or the file changed since."),
                    "overwrite": boolean("Replace an existing Microsoft Project XML file at 'path' (default false). Check with the user first."),
                }),
                &[],
            ),
            save_back_mspdi,
        )
        .destructive(),
    ]
}

fn save_back_mspdi(ctx: &Ctx, a: &Args) -> ToolResult {
    use plancraft_core::mspdi::save_back;
    ctx.require_file_access("Reading and writing files")?;
    let preview = a.bool("preview")?.unwrap_or(false);
    let overwrite = a.bool("overwrite")?.unwrap_or(false);
    let token = a.str("token")?.map(str::to_string);
    let (handle, shared, project) = ctx.read(a, |doc| Ok((doc.handle, doc.shared.is_some(), doc.project.clone())))?;
    if shared {
        return err(
            "a plan opened from a server can't be saved back to a Project XML file; save a copy (save_project with 'path') and use that",
        );
    }
    if project.project_xml.is_none() {
        return err(
            "the plan is not linked to a Microsoft Project XML file: open the .xml file (open_project) or update this plan from it (update_from_mspdi) first",
        );
    }
    let source = save_back::linked_file(&project).map_err(|e| ToolError(e.message))?;
    let source_text = source.to_string_lossy().into_owned();
    if plancraft_core::io::is_network_path(&source_text) {
        return err(format!(
            "the plan is linked to {source_text}, on a network share; copy the file to this computer and update from it there"
        ));
    }
    let ext = plancraft_core::mspdi::EXTENSION;
    let target = match a.str("path")?.map(str::trim).filter(|p| !p.is_empty()) {
        None => source.clone(),
        Some(raw) => {
            let path = PathBuf::from(raw);
            let path = match path.extension() {
                None => path.with_extension(ext),
                Some(e) if e.eq_ignore_ascii_case(ext) => path,
                Some(_) => return err("'path' must end in .xml"),
            };
            let path = if path.is_absolute() { path } else { std::env::current_dir().map(|c| c.join(&path)).unwrap_or(path) };
            let same = plancraft_core::io::canonical(&path).ok() == plancraft_core::io::canonical(&source).ok();
            if path.exists() && !same {
                if !overwrite {
                    return err(format!(
                        "{} already exists; pass overwrite: true to replace it (check with the user first)",
                        path.display()
                    ));
                }
                if !plancraft_core::mspdi::is_mspdi_file(&path) {
                    return err(format!(
                        "{} is not a Microsoft Project XML file, so it is not replaced; choose another path",
                        path.display()
                    ));
                }
            }
            path
        }
    };
    // Read and worked out without holding the workspace.
    let sb = save_back::prepare_file(&project)
        .map_err(|e| if e.update_first { ToolError(format!("{e} (update_from_mspdi)")) } else { ToolError(e.message) })?;
    let changes: Vec<Value> = sb
        .changes()
        .iter()
        .take(MAX_LISTED)
        .map(|c| {
            let mut v = json!({ "kind": c.kind, "item": cut(&c.label) });
            match &c.what {
                What::Field { field } => {
                    set(&mut v, "field", json!(c.field_title(&sb.diff, sb.file_now())));
                    set(&mut v, "in_file_now", json!(update::shown(field, c.here.as_ref(), sb.file_now())));
                    set(&mut v, "after_saving", json!(update::shown(field, c.file.as_ref(), sb.file_after())));
                }
                What::Added => set(&mut v, "change", json!("added to the file")),
                What::Removed => set(&mut v, "change", json!("deleted from the file")),
                What::Outline { moved } => {
                    set(&mut v, "change", json!("task order and outline"));
                    set(&mut v, "moved", json!(moved));
                }
            }
            v
        })
        .collect();
    let target_text = plancraft_core::io::canonical(&target).unwrap_or_else(|_| target.clone()).to_string_lossy().into_owned();
    let mut out = json!({
        "document": handle,
        "linked_file": source_text,
        "target": target_text,
        "token": sb.token(),
        "total": sb.changes().len(),
        "changes": changes,
        "notes": sb.notes,
        "written": false,
    });
    if sb.changes().len() > MAX_LISTED {
        set(&mut out, "more_changes", json!(sb.changes().len() - MAX_LISTED));
    }
    if !sb.read_back.is_empty() {
        return err(format!(
            "PlanCraft can't save this back safely: the file would not hold what the plan does ({}); nothing was written (export_mspdi writes a new file)",
            sb.read_back.join("; ")
        ));
    }
    if preview {
        return Ok(out);
    }
    if token.as_deref().is_some_and(|t| t != sb.token()) {
        return err("the plan or the file changed since the preview: preview again and check the changes with the user");
    }
    let same_target = plancraft_core::io::canonical(&target).ok() == plancraft_core::io::canonical(&source).ok();
    if sb.changes().is_empty() && same_target {
        set(&mut out, "summary", json!("nothing to save back: the file already holds what the plan holds"));
        return Ok(out);
    }
    // The plan as worked out for; then the file written (outside the workspace), then linked.
    let unchanged =
        ctx.with_workspace(|ws| Ok(ws.index_of(handle).and_then(|i| ws.docs.get(i)).is_some_and(|d| sb.worked_out_for(&d.project))))?;
    if !unchanged {
        return err("the plan changed while Save Back was worked out: call save_back_mspdi again");
    }
    save_back::write(&sb, &target).map_err(|e| ToolError(e.message))?;
    let linked = ctx.edit_doc(
        a,
        Some(handle),
        "Save Back to Project XML",
        |p, _| Ok(p.link_saved_back(&sb, &target_text)?),
        |_, ()| Ok(Value::Null),
    );
    if let Err(e) = linked {
        return err(format!(
            "{target_text} was written, but the plan could not be linked to it ({}): call update_from_mspdi with that path before saving back again",
            e.0
        ));
    }
    set(&mut out, "written", json!(true));
    set(
        &mut out,
        "summary",
        json!(format!("saved back to {target_text}; save the plan (save_project) to keep it linked to the file as written")),
    );
    Ok(out)
}

/// The document chosen and the file to compare it with: `path`, or the one the plan is linked to.
fn target(ctx: &Ctx, a: &Args) -> ToolResult<(u64, PathBuf)> {
    ctx.require_file_access("Reading files")?;
    let given = a.str("path")?.map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from);
    let (handle, shared, linked) =
        ctx.read(a, |doc| Ok((doc.handle, doc.shared.is_some(), doc.project.project_xml.as_ref().map(|l| l.file.clone()))))?;
    if shared {
        return err(
            "a plan opened from a server can't be updated from a Project XML file; save a copy (save_project with 'path') and update that",
        );
    }
    let path = match (given, linked) {
        (Some(p), _) => p,
        // The link comes from the plan file: a share it names is only read when asked for.
        (None, Some(l)) if plancraft_core::io::is_network_path(&l) => {
            return err(format!("the plan is linked to {l}, on a network share; pass it as 'path' to read it"));
        }
        (None, Some(l)) => PathBuf::from(l),
        (None, None) => return err("the plan is not linked to a Microsoft Project XML file; pass 'path'"),
    };
    let path = if path.is_absolute() { path } else { std::env::current_dir().map(|c| c.join(&path)).unwrap_or(path) };
    Ok((handle, plancraft_core::io::canonical(&path).unwrap_or(path)))
}

fn pairs(a: &Args) -> ToolResult<Vec<(u32, u32)>> {
    let mut out = Vec::new();
    for p in a.array("pairs")?.into_iter().flatten() {
        let Some(o) = p.as_object() else { return err("each of 'pairs' is an object: {\"file_task\": id, \"task\": id}") };
        if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "file_task" | "task")) {
            return err(format!("'pairs' has an unknown key '{k}' (expected file_task and task)"));
        }
        let id = |k: &str| o.get(k).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
        match (id("file_task"), id("task")) {
            (Some(f), Some(t)) => out.push((f, t)),
            _ => return err("each of 'pairs' needs 'file_task' (from 'new_in_file') and 'task' (from 'unmatched_here') as task ids"),
        }
    }
    Ok(out)
}

/// Reads the file (without holding the workspace).
fn read_file(path: &std::path::Path) -> ToolResult<(Project, Vec<String>)> {
    Ok(plancraft_core::mspdi::load(path)?)
}

fn cut(s: &str) -> String {
    if s.chars().count() <= LONGEST_LABEL { s.to_string() } else { format!("{}…", s.chars().take(LONGEST_LABEL).collect::<String>()) }
}

fn listed(u: &Update, p: &Project, offset: usize) -> Value {
    let origin = |o: Origin| match o {
        Origin::File => "file",
        Origin::Both => "both",
        Origin::Unknown => "unknown",
    };
    let changes: Vec<Value> = u
        .changes
        .iter()
        .skip(offset)
        .take(MAX_LISTED)
        .map(|c| {
            let mut v = json!({ "index": c.index, "kind": c.kind, "item": cut(&c.label), "origin": origin(c.origin), "ticked": c.default });
            match &c.what {
                What::Field { field } => {
                    set(&mut v, "id", json!(c.id));
                    set(&mut v, "change", json!("value"));
                    set(&mut v, "field", json!(c.field_title(u, p)));
                    set(&mut v, "here", json!(update::shown(field, c.here.as_ref(), p)));
                    set(&mut v, "file", json!(update::shown(field, c.file.as_ref(), u.file_plan())));
                }
                // A new item's id is provisional: it gets its own when taken in.
                What::Added => set(&mut v, "change", json!("added in the file (ticked: added to this plan)")),
                What::Removed => {
                    set(&mut v, "id", json!(c.id));
                    set(&mut v, "change", json!("not in the file (ticked: deleted from this plan)"));
                }
                What::Outline { moved } => {
                    set(&mut v, "change", json!("task order and outline"));
                    set(&mut v, "moved", json!(moved));
                }
            }
            v
        })
        .collect();
    let unmatched = |list: &[update::Unmatched]| {
        list.iter().take(MAX_UNMATCHED).map(|t| json!({ "id": t.id, "name": cut(&t.name) })).collect::<Vec<_>>()
    };
    let mut out = json!({
        "file": u.file,
        "linked": u.linked,
        "token": u.token(),
        "total": u.changes.len(),
        "changes": changes,
        "new_in_file": unmatched(&u.new_in_file),
        "unmatched_here": unmatched(&u.unmatched_here),
        "notes": u.notes,
    });
    if let Some(l) = &u.linked_to {
        set(&mut out, "linked_to", json!(l));
    }
    let shown_to = offset.saturating_add(MAX_LISTED);
    if u.changes.len() > shown_to {
        set(&mut out, "next_offset", json!(shown_to));
    }
    for (key, list) in [("more_new_in_file", &u.new_in_file), ("more_unmatched_here", &u.unmatched_here)] {
        if list.len() > MAX_UNMATCHED {
            set(&mut out, key, json!(list.len() - MAX_UNMATCHED));
        }
    }
    out
}

fn mspdi_changes(ctx: &Ctx, a: &Args) -> ToolResult {
    let pairs = pairs(a)?;
    let offset = a.u64("offset")?.and_then(|o| usize::try_from(o).ok()).unwrap_or(0);
    let (handle, path) = target(ctx, a)?;
    let (file, notes) = read_file(&path)?;
    ctx.with_workspace(|ws| {
        let doc = ws.index_of(handle).and_then(|i| ws.docs.get(i)).ok_or_else(|| ToolError("the document was closed meanwhile".into()))?;
        let u = update::prepare(&doc.project, file, &path.to_string_lossy(), notes, &pairs)?;
        let mut out = listed(&u, &doc.project, offset);
        set(&mut out, "document", json!(handle));
        Ok(out)
    })
}

fn update_from_mspdi(ctx: &Ctx, a: &Args) -> ToolResult {
    let pairs = pairs(a)?;
    let all = a.bool("all")?.unwrap_or(false);
    let suggested = a.bool("suggested")?.unwrap_or(false);
    let token = a.str("token")?.map(str::to_string);
    let picked: Option<BTreeSet<usize>> = match a.array("changes")? {
        Some(list) => {
            let mut set = BTreeSet::new();
            for v in list {
                match v.as_u64().and_then(|i| usize::try_from(i).ok()) {
                    Some(i) => set.insert(i),
                    None => return err("'changes' holds the indices of changes from mspdi_changes"),
                };
            }
            Some(set)
        }
        None => None,
    };
    if [picked.is_some(), all, suggested].iter().filter(|b| **b).count() > 1 {
        return err("choose with one of 'changes', 'suggested' or 'all'");
    }
    if picked.is_some() && token.is_none() {
        return err("'changes' needs the 'token' mspdi_changes returned with them");
    }
    let (handle, path) = target(ctx, a)?;
    let (file, notes) = read_file(&path)?;
    let path = path.to_string_lossy().into_owned();
    ctx.edit_doc(
        a,
        Some(handle),
        "Update from Project XML",
        |p, _| {
            let u = update::prepare(p, file, &path, notes, &pairs)?;
            let chosen = match &picked {
                Some(set) => {
                    if token.as_deref() != Some(u.token().as_str()) {
                        return err("the plan or the file changed since mspdi_changes (or 'path' or 'pairs' differ): call mspdi_changes again");
                    }
                    if let Some(bad) = set.iter().find(|i| **i >= u.changes.len()) {
                        return err(format!("there is no change {bad}: the file lists {}", u.changes.len()));
                    }
                    set.clone()
                }
                None if all => u.changes.iter().map(|c| c.index).collect(),
                None if suggested => u.defaults(),
                None => {
                    let open = u.changes.iter().filter(|c| c.origin != Origin::File).count();
                    if open > 0 {
                        return err(format!(
                            "{open} changes need a choice (changed both here and in the file, or the plan is not linked to this file): ask the user, then pass 'changes' with the token from mspdi_changes, suggested: true or all: true"
                        ));
                    }
                    u.defaults()
                }
            };
            let taken: Vec<Value> = u
                .changes
                .iter()
                .filter(|c| chosen.contains(&c.index))
                .take(MAX_LISTED)
                .map(|c| json!({ "index": c.index, "item": cut(&c.label), "change": c.field_title(&u, p) }))
                .collect();
            let kept: Vec<usize> = u.changes.iter().filter(|c| c.origin == Origin::Both && !chosen.contains(&c.index)).map(|c| c.index).collect();
            let done = p.apply_xml_update(&u, &chosen)?;
            Ok((done, taken, kept, u.file.clone()))
        },
        |doc, (done, taken, kept, file)| {
            let mut out = json!({
                "document": doc.handle,
                "file": file,
                "summary": done.summary(),
                "changed": done.changed,
                "added": done.added,
                "removed": done.removed,
                "outline": done.outline,
                "taken": taken,
            });
            if !kept.is_empty() {
                set(&mut out, "kept_here", json!(kept));
            }
            Ok(out)
        },
    )
}
