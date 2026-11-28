//! Update from Microsoft Project XML: list what a changed Project XML file would change in a plan,
//! and take those changes in (see `plancraft_core::mspdi::update`).

use std::collections::BTreeSet;
use std::path::PathBuf;

use plancraft_core::model::Project;
use plancraft_core::mspdi::update::{self, Origin, Update, What};
use serde_json::{Value, json};

use super::*;
use crate::args::*;

/// The most changes listed in one reply.
const MAX_LISTED: usize = 2_000;

pub fn tools() -> Vec<Tool> {
    let pairs = json!({
        "type": "array",
        "description": "Tasks matched by hand: a task the file names differently paired with this plan's task (ids from 'new_in_file' and 'unmatched_here'). Leave 'task' out to keep the file's task a new one.",
        "items": {
            "type": "object",
            "properties": {
                "file_task": integer("The task's id in the file (from 'new_in_file')."),
                "task": integer("This plan's task id (from 'unmatched_here').")
            },
            "required": ["file_task"],
            "additionalProperties": false
        }
    });
    let path = string(
        "The Microsoft Project XML (.xml) file. Default: the file the plan is linked to (the one it was imported or last updated from). A relative path is relative to the PlanCraft process's working folder.",
    );
    vec![
        Tool::new(
            "mspdi_changes",
            "List changes in a Microsoft Project XML file",
            "Compare the plan with a Microsoft Project XML file (one edited in Microsoft Project since the plan was imported from it, typically) and list what updating from it would change, without changing anything. Each change has an 'index', the item, the field, the value here and in the file, and 'origin': \"file\" (changed only in the file), \"both\" (changed here and in the file: the person decides, so ask the user), or \"unknown\" (the plan is not linked to this file, so which side changed it is not known). 'ticked' says whether update_from_mspdi takes it in by default. Tasks are matched through the link (Microsoft Project's unique ids), or by name for a file the plan is not linked to; 'new_in_file' and 'unmatched_here' list the tasks left unmatched, for 'pairs'.",
            schema(json!({ "path": path.clone(), "pairs": pairs.clone() }), &[]),
            mspdi_changes,
        )
        .read_only(),
        Tool::new(
            "update_from_mspdi",
            "Update from a Microsoft Project XML file",
            "Take in changes from a Microsoft Project XML file as one undoable step (see mspdi_changes), and link the plan to the file as it is now, so later updates know which side changed what. By default the changes ticked by default are taken: those made only in the file (and, for a file the plan is not linked to, every difference except removing tasks). Pass 'changes' (indices from mspdi_changes, called just before with the same 'path' and 'pairs') to choose, or all: true for every change. Changes made both here and in the file ('origin' \"both\") keep this plan's value unless chosen: check with the user.",
            schema(
                json!({
                    "path": path,
                    "pairs": pairs,
                    "changes": { "type": "array", "items": { "type": "integer" }, "description": "The indices of the changes to take in (from mspdi_changes). Default: the changes ticked by default." },
                    "all": boolean("Take in every change, those made both here and in the file included (default false)."),
                }),
                &[],
            ),
            update_from_mspdi,
        ),
    ]
}

/// The file to compare with: `path`, or the one the plan is linked to.
fn file_path(ctx: &Ctx, a: &Args) -> ToolResult<PathBuf> {
    let given = a.str("path")?.map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from);
    let path = match given {
        Some(p) => p,
        None => match ctx.read(a, |doc| Ok(doc.project.project_xml.as_ref().map(|l| PathBuf::from(&l.file))))? {
            Some(p) => p,
            None => return err("the plan is not linked to a Microsoft Project XML file; pass 'path'"),
        },
    };
    let path = if path.is_absolute() { path } else { std::env::current_dir().map(|c| c.join(&path)).unwrap_or(path) };
    Ok(plancraft_core::io::canonical(&path).unwrap_or(path))
}

fn pairs(a: &Args) -> ToolResult<Vec<(u32, Option<u32>)>> {
    let mut out = Vec::new();
    for p in a.array("pairs")?.into_iter().flatten() {
        let id = |k: &str| p.get(k).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
        let Some(file_task) = id("file_task") else { return err("each of 'pairs' needs 'file_task', a task id from 'new_in_file'") };
        out.push((file_task, id("task")));
    }
    Ok(out)
}

/// Reads the file (without holding the workspace).
fn read_file(ctx: &Ctx, a: &Args) -> ToolResult<(PathBuf, Project, Vec<String>)> {
    ctx.require_file_access("Reading files")?;
    let path = file_path(ctx, a)?;
    let (file, notes) = plancraft_core::mspdi::load(&path)?;
    Ok((path, file, notes))
}

fn listed(u: &Update, p: &Project) -> Value {
    let changes: Vec<Value> = u
        .changes
        .iter()
        .take(MAX_LISTED)
        .map(|c| {
            let mut v = json!({
                "index": c.index,
                "kind": c.kind,
                "item": c.label,
                "origin": match c.origin { Origin::File => "file", Origin::Both => "both", Origin::Unknown => "unknown" },
                "ticked": c.default,
            });
            if c.id != 0 {
                set(&mut v, "id", json!(c.id));
            }
            match &c.what {
                What::Field { field } => {
                    set(&mut v, "change", json!("value"));
                    set(&mut v, "field", json!(c.field_title(u, p)));
                    set(&mut v, "here", json!(update::shown(field, c.here.as_ref(), p)));
                    set(&mut v, "file", json!(update::shown(field, c.file.as_ref(), u.file_plan())));
                }
                What::Added => set(&mut v, "change", json!("added in the file")),
                What::Removed => set(&mut v, "change", json!("not in the file")),
                What::Outline { moved } => {
                    set(&mut v, "change", json!("task order and outline"));
                    set(&mut v, "moved", json!(moved));
                }
            }
            v
        })
        .collect();
    let mut out = json!({
        "file": u.file,
        "linked": u.linked,
        "changes": changes,
        "new_in_file": u.new_in_file,
        "unmatched_here": u.unmatched_here,
        "notes": u.notes,
    });
    if u.changes.len() > MAX_LISTED {
        set(&mut out, "more_changes", json!(u.changes.len().saturating_sub(MAX_LISTED)));
    }
    out
}

fn mspdi_changes(ctx: &Ctx, a: &Args) -> ToolResult {
    let pairs = pairs(a)?;
    let (path, file, notes) = read_file(ctx, a)?;
    ctx.read(a, |doc| {
        let u = update::prepare(&doc.project, file, &path.to_string_lossy(), notes, &pairs)?;
        Ok(listed(&u, &doc.project))
    })
}

fn update_from_mspdi(ctx: &Ctx, a: &Args) -> ToolResult {
    let pairs = pairs(a)?;
    let all = a.bool("all")?.unwrap_or(false);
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
    let (path, file, notes) = read_file(ctx, a)?;
    let path = path.to_string_lossy().into_owned();
    ctx.edit(
        a,
        "Update from Project XML",
        |p, _| {
            let u = update::prepare(p, file, &path, notes, &pairs)?;
            let chosen = match (&picked, all) {
                (_, true) => u.changes.iter().map(|c| c.index).collect(),
                (Some(set), false) => {
                    if let Some(bad) = set.iter().find(|i| **i >= u.changes.len()) {
                        return err(format!("there is no change {bad}: the file lists {} (call mspdi_changes again)", u.changes.len()));
                    }
                    set.clone()
                }
                (None, false) => u.defaults(),
            };
            let left: Vec<usize> =
                u.changes.iter().filter(|c| c.origin == Origin::Both && !chosen.contains(&c.index)).map(|c| c.index).collect();
            let done = p.apply_xml_update(&u, &chosen)?;
            Ok((done, chosen.len(), left, u.file.clone()))
        },
        |doc, (done, taken, left, file)| {
            let mut out = json!({
                "document": doc.handle,
                "file": file,
                "taken": taken,
                "summary": done.summary(),
                "changed": done.changed,
                "added": done.added,
                "removed": done.removed,
                "outline": done.outline,
            });
            if !left.is_empty() {
                set(&mut out, "kept_here", json!(left));
            }
            Ok(out)
        },
    )
}
