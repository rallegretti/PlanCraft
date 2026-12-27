#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! End-to-end project workflows driven through `handle_message`.

mod common;

use std::sync::atomic::Ordering;

use common::{Client, created_id};
use serde_json::{Value, json};

fn task<'a>(list: &'a Value, name: &str) -> &'a Value {
    list["tasks"].as_array().unwrap().iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("task {name} not in {list}"))
}

#[test]
fn full_project_workflow() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("website.plancraft");
    let c = Client::new();

    // --- Document -----------------------------------------------------------
    let proj = c.call("new_project", json!({ "name": "Website", "start": "2026-10-19", "path": path.to_str().unwrap(), "manager": "Rob" }));
    assert_eq!(proj["project"]["name"], "Website");
    assert_eq!(proj["project"]["manager"], "Rob");
    assert!(path.exists());
    let docs = c.call("list_documents", json!({}));
    assert_eq!(docs["documents"].as_array().unwrap().len(), 1);
    c.call("update_project", json!({ "hours_per_point": 4, "currency": "€", "company": "ACME", "status_date": "2026-10-20" }));
    let info = c.call("get_project", json!({}));
    assert_eq!(info["settings"]["currency"], "€");
    assert_eq!(info["settings"]["hours_per_point"], 4.0);
    assert_eq!(info["project"]["status_date"], "2026-10-20");

    // --- Resources ----------------------------------------------------------
    let ana = c.call("create_resource", json!({ "name": "Ana Lima", "standard_rate": 80, "group": "Design", "email": "ana@example.com" }));
    assert_eq!(ana["initials"], "AL");
    assert_eq!(ana["max_units_text"], "100%");
    let bob = c.call("create_resource", json!({ "name": "Bob", "standard_rate": 100 }));
    let build_co = c.call("create_resource", json!({ "name": "Build Co", "category": "partner_company", "max_units": "200%" }));
    assert_eq!(build_co["category"], "partner_company");
    assert_eq!(build_co["max_units"], 2.0);
    c.call("update_resource", json!({ "resource": "Build Co", "cost_per_use": 500, "notes": "Contract #12" }));
    c.call_err("create_resource", json!({ "name": "bob" }));

    // --- Bulk WBS -----------------------------------------------------------
    let created = c.call(
        "create_tasks",
        json!({
            "tasks": [
                { "name": "Design", "children": [
                    { "name": "Wireframes", "key": "wf", "duration": "3d", "resources": "Ana Lima" },
                    { "name": "Visual design", "key": "vd", "duration": 2, "predecessors": [{ "task": "wf" }], "resources": "Ana Lima" }
                ]},
                { "name": "Build", "children": [
                    { "name": "Frontend", "key": "fe", "duration": "5d", "predecessors": [{ "task": "vd", "type": "FS" }] },
                    { "name": "Backend", "key": "be", "estimate": { "points": 4 }, "predecessors": [{ "task": "wf", "type": "SS", "lag": "1d" }] }
                ]},
                { "name": "Launch", "milestone": true, "members": ["fe", "be"], "deliverable": "Live site", "deadline": "2026-11-13" }
            ]
        }),
    );
    assert_eq!(created["created"], 7);
    let design = created_id(&created, "Design");
    let wf = created_id(&created, "Wireframes");
    let vd = created_id(&created, "Visual design");
    let fe = created_id(&created, "Frontend");
    let be = created_id(&created, "Backend");
    let launch = created_id(&created, "Launch");
    assert_eq!(task(&created, "Wireframes")["key"], "wf");
    assert_eq!(task(&created, "Wireframes")["wbs"], "1.1");
    assert_eq!(task(&created, "Backend")["wbs"], "2.2");
    assert_eq!(task(&created, "Launch")["level"], 1);

    let wf_t = c.call("get_task", json!({ "task": wf }));
    assert_eq!(wf_t["start"], "2026-10-19 08:00");
    assert_eq!(wf_t["finish"], "2026-10-21 17:00");
    assert_eq!(wf_t["duration"], "3 days");
    assert_eq!(wf_t["duration_minutes"], 1440);
    assert_eq!(wf_t["resources"], "Ana Lima");
    assert_eq!(wf_t["parent"]["id"], design);
    let vd_t = c.call("get_task", json!({ "task": "Visual design" }));
    assert_eq!(vd_t["start"], "2026-10-22 08:00");
    assert_eq!(vd_t["predecessors"], "2");
    let fe_t = c.call("get_task", json!({ "task": fe }));
    assert_eq!(fe_t["start"], "2026-10-26 08:00");
    assert_eq!(fe_t["finish"], "2026-10-30 17:00");
    assert!(fe_t["member_of_milestones"].as_array().unwrap().iter().any(|m| m["id"] == launch));
    let be_t = c.call("get_task", json!({ "task": be }));
    assert_eq!(be_t["start"], "2026-10-20 08:00");
    assert_eq!(be_t["predecessor_links"][0]["type"], "SS");
    assert_eq!(be_t["estimate"]["points"], 4.0);
    assert_eq!(be_t["estimate"]["expected_work_minutes"], 960);
    let launch_t = c.call("get_task", json!({ "task": launch }));
    assert_eq!(launch_t["kind"], "milestone");
    assert_eq!(launch_t["members"].as_array().unwrap().len(), 2);
    assert_eq!(launch_t["finish"], "2026-10-30 17:00");
    assert_eq!(launch_t["deliverable"], "Live site");
    let design_t = c.call("get_task", json!({ "task": design }));
    assert_eq!(design_t["kind"], "summary");
    assert_eq!(design_t["children"].as_array().unwrap().len(), 2);

    // --- Single task creation & links --------------------------------------
    let qa = c.call(
        "create_task",
        json!({ "name": "QA", "parent": "Build", "duration": "2d", "predecessors": [fe], "notes": "Regression suite" }),
    );
    let qa_id = qa["id"].as_u64().unwrap();
    assert_eq!(qa["wbs"], "2.3");
    assert_eq!(qa["start"], "2026-11-02 08:00");
    c.call("link_tasks", json!({ "predecessor": be, "successor": qa_id, "type": "FF", "lag": "-1d" }));
    let deps = c.call("list_dependencies", json!({ "task": qa_id }));
    assert_eq!(deps["count"], 2);
    c.call_err("link_tasks", json!({ "predecessor": qa_id, "successor": wf }));
    let e = c.call_err("link_tasks", json!({ "predecessor": qa_id, "successor": qa_id }));
    assert!(e.contains("itself"), "{e}");
    c.call("unlink_tasks", json!({ "predecessor": be, "successor": qa_id }));
    assert_eq!(c.call("list_dependencies", json!({ "task": qa_id }))["count"], 1);

    // --- Assignments --------------------------------------------------------
    let asg = c.call("assign_resource", json!({ "task": "Backend", "resource": bob["id"] }));
    assert_eq!(asg["assignment"]["work_minutes"], 960);
    assert_eq!(asg["task"]["duration_minutes"], 960);
    let asg2 = c.call("assign_resource", json!({ "task": be, "resource": "Ana Lima", "units": "100%" }));
    let ana_be = asg2["assignment"]["id"].as_u64().unwrap();
    let upd = c.call("update_assignment", json!({ "assignment": ana_be, "contour": "back_loaded" }));
    assert_eq!(upd["assignment"]["contour"], "back_loaded");
    // A back-loaded 100% assignment cannot fit an 8h day at its peak; go back to flat.
    let upd = c.call("update_assignment", json!({ "task": "Backend", "resource": "Ana Lima", "contour": "flat", "units": 1 }));
    assert_eq!(upd["assignment"]["contour"], "flat");
    let list = c.call("list_assignments", json!({ "resource": "Ana Lima" }));
    assert_eq!(list["count"], 3);
    let tmp = c.call("assign_resource", json!({ "task": "QA", "resource": "Build Co", "units": 50 }));
    assert_eq!(tmp["assignment"]["units_text"], "50%");
    c.call("unassign_resource", json!({ "task": "QA", "resource": "Build Co" }));
    c.call_err("assign_resource", json!({ "task": "Build", "resource": "Bob" }));

    // --- Workload & overallocation -----------------------------------------
    let over = c.call("get_overallocations", json!({}));
    assert_eq!(over["overallocated_resources"], 1, "{over}");
    assert_eq!(over["resources"][0]["resource"], "Ana Lima");
    let wl = c.call("get_workload", json!({ "from": "2026-10-19", "to": "2026-10-23", "granularity": "day" }));
    assert_eq!(wl["periods"].as_array().unwrap().len(), 5);
    let ana_wl = wl["resources"].as_array().unwrap().iter().find(|r| r["name"] == "Ana Lima").unwrap();
    assert_eq!(ana_wl["overallocated"], true);
    assert_eq!(ana_wl["load_hours"][0], 8.0);
    assert_eq!(ana_wl["capacity_hours"][0], 8.0);
    assert!(ana_wl["load_hours"][1].as_f64().unwrap() > 8.0);
    assert!(wl["unassigned_total_hours"].as_f64().unwrap() >= 0.0);
    let weekly = c.call("get_workload", json!({}));
    assert_eq!(weekly["granularity"], "week");

    let res_list = c.call("list_resources", json!({ "overallocated_only": true }));
    assert_eq!(res_list["count"], 1);

    let lev = c.call("level_resources", json!({}));
    assert!(!lev["delayed_tasks"].as_array().unwrap().is_empty(), "{lev}");
    assert!(lev["remaining_overallocated_resources"].as_array().unwrap().is_empty(), "{lev}");
    assert!(lev["finish_after"].as_str().unwrap() >= lev["finish_before"].as_str().unwrap());
    assert_eq!(c.call("get_overallocations", json!({}))["overallocated_resources"], 0);
    let cleared = c.call("clear_leveling", json!({}));
    assert!(cleared["cleared_tasks"].as_u64().unwrap() > 0);

    // --- Time tracking ------------------------------------------------------
    let logged = c.call("log_time", json!({ "task": wf, "date": "2026-10-19", "hours": 6, "note": "Sketches" }));
    assert_eq!(logged["entry"]["resource"], "Ana Lima");
    let entry_id = logged["entry"]["id"].as_u64().unwrap();
    c.call("log_time", json!({ "task": "Backend", "resource": "Bob", "date": "2026-10-20", "duration": "4h" }));
    c.call_err("log_time", json!({ "task": "Backend", "date": "2026-10-20", "hours": 1 }));
    let entries = c.call("list_time_entries", json!({ "from": "2026-10-19", "to": "2026-10-31" }));
    assert_eq!(entries["count"], 2);
    assert_eq!(entries["total_hours"], 10.0);
    assert_eq!(entries["hours_by_resource"]["Ana Lima"], 6.0);
    let prog = c.call("update_progress_from_time", json!({}));
    assert!(prog["updated"].as_u64().unwrap() >= 1);
    let wf_t = c.call("get_task", json!({ "task": wf }));
    assert_eq!(wf_t["percent_complete_entered"], 25);
    assert_eq!(wf_t["actual_start"], "2026-10-19 08:00");
    c.call("delete_time_entry", json!({ "entry": entry_id }));
    assert_eq!(c.call("list_time_entries", json!({}))["count"], 1);

    // --- Updates ------------------------------------------------------------
    let upd = c.call(
        "update_task",
        json!({
            "task": vd, "notes": "Use brand kit", "priority": 800, "deadline": "2026-10-23",
            "constraint_type": "snet", "constraint_date": "2026-10-22", "percent_complete": 50, "fixed_cost": 250,
            "show_on_timeline": true, "bar_color": "#3366ff"
        }),
    );
    assert_eq!(upd["priority"], 800);
    assert_eq!(upd["constraint_type"], "snet");
    assert_eq!(upd["deadline"], "2026-10-23 17:00");
    assert_eq!(upd["percent_complete_entered"], 50);
    assert_eq!(upd["bar_color"], "#3366ff");
    assert!(upd["actual_start"].is_string());
    let upd = c.call("update_task", json!({ "task": vd, "deadline": null, "constraint_type": "asap" }));
    assert!(upd["deadline"].is_null());
    let bulk = c.call("update_tasks", json!({ "updates": [{ "task": fe, "notes": "React" }, { "task": "QA", "duration": "3d" }] }));
    assert_eq!(bulk["updated"], 2);
    assert_eq!(c.call("get_task", json!({ "task": "QA" }))["duration_minutes"], 1440);
    // A duration typed on a summary schedules it manually (top-down planning): it keeps its
    // start, its subtasks' span is reported apart, and switching back rolls them up again.
    let top_down = c.call("update_task", json!({ "task": design, "duration": "4d" }));
    assert_eq!((top_down["mode"].as_str(), top_down["duration_minutes"].as_i64()), (Some("manual"), Some(1920)));
    assert_eq!(top_down["finish"], "2026-10-22 17:00");
    assert_eq!(top_down["subtasks_outside"], true, "{top_down}");
    let back = c.call("update_task", json!({ "task": design, "mode": "auto" }));
    assert_eq!(back["finish"], top_down["subtasks_finish"]);
    assert!(back.get("subtasks_finish").is_none());
    // Elapsed time runs around the clock: 3 elapsed days from Monday 08:00 end Thursday 08:00.
    let cure = c.call("create_task", json!({ "name": "Cure", "duration": "3ed", "start": "2026-10-19" }));
    assert_eq!((cure["elapsed"].as_bool(), cure["duration"].as_str()), (Some(true), Some("3 edays")), "{cure}");
    assert_eq!(cure["finish"], "2026-10-22 08:00");
    let cure = c.call("update_task", json!({ "task": cure["id"], "remaining_duration": "2ed", "percent_complete": 50 }));
    assert_eq!(cure["duration"], "3.5 edays");
    let e = c.call_err("update_task", json!({ "task": cure["id"], "remaining_duration": "2d" }));
    assert!(e.contains("elapsed"), "{e}");
    c.call("delete_tasks", json!({ "tasks": [cure["id"]] }));
    let e = c.call_err("update_tasks", json!({ "updates": [{ "task": fe, "notes": "ok" }, { "task": 4242, "notes": "bad" }] }));
    assert!(e.contains("4242"), "{e}");
    assert_eq!(c.call("get_task", json!({ "task": fe }))["notes"], "React");

    // --- Calendars ----------------------------------------------------------
    let cal = c.call("add_calendar_exception", json!({ "name": "Company day", "start": "2026-10-28" }));
    assert_eq!(cal["exception_list"].as_array().unwrap().len(), 1);
    assert_eq!(c.call("get_task", json!({ "task": fe }))["finish"], "2026-11-02 17:00");
    let day = c.call("get_calendar", json!({ "from": "2026-10-28", "to": "2026-10-29" }));
    assert_eq!(day["days"][0]["working"], false);
    assert_eq!(day["days"][1]["hours"], 8.0);
    let part = c.call("create_calendar", json!({ "name": "Part time", "copy_from": "Standard" }));
    let part = c.call("set_work_week", json!({ "calendar": part["id"], "days": ["friday"], "working_times": [] }));
    assert_eq!(part["work_week"]["friday"], json!([]));
    assert_eq!(part["weekly_hours"], 32.0);
    c.call("set_work_week", json!({ "calendar": "Part time", "days": "weekend", "working_times": ["09:00-13:00"] }));
    c.call_err("set_work_week", json!({ "calendar": "Part time", "days": "all", "working_times": [] }));
    c.call("update_resource", json!({ "resource": "Bob", "calendar": "Part time" }));
    c.call("add_resource_exception", json!({ "resource": "Bob", "name": "Vacation", "start": "2026-11-09", "end": "2026-11-13" }));
    let bob_r = c
        .call("set_resource_availability", json!({ "resource": "Bob", "periods": [{ "from": "2026-12-01", "to": null, "units": "50%" }] }));
    assert_eq!(bob_r["calendar"]["name"], "Part time");
    assert_eq!(bob_r["exceptions"][0]["name"], "Vacation");
    assert_eq!(bob_r["availability"][0]["units_text"], "50%");
    c.call("remove_resource_exception", json!({ "resource": "Bob", "name": "Vacation" }));
    assert_eq!(c.call("list_calendars", json!({}))["calendars"].as_array().unwrap().len(), 4);
    c.call_err("delete_calendar", json!({ "calendar": "Standard" }));
    c.call("remove_calendar_exception", json!({ "index": 0 }));
    assert_eq!(c.call("get_task", json!({ "task": fe }))["finish"], "2026-10-30 17:00");

    // --- Baseline, variance, statistics ---------------------------------------
    let bl = c.call("set_baseline", json!({}));
    assert_eq!(bl["tasks_with_baseline"], 8);
    c.call("update_task", json!({ "task": fe, "duration": "6d" }));
    let var = c.call("get_variance", json!({ "only_slipped": true }));
    let fe_var = var["tasks"].as_array().unwrap().iter().find(|t| t["id"] == fe).unwrap();
    assert_eq!(fe_var["finish_variance_minutes"], 480);
    assert_eq!(fe_var["finish_variance"], "1 day");
    // Baseline1 keeps the new plan; variance still measures against Baseline.
    let b1 = c.call("set_baseline", json!({ "baseline": "baseline1" }));
    assert_eq!((b1["name"].as_str(), b1["tasks"].as_u64()), (Some("Baseline1"), Some(8)));
    assert!(b1["saved"].is_string());
    let var1 = c.call("get_variance", json!({ "baseline": 1, "tasks": [fe] }));
    assert_eq!((var1["baseline"].as_str(), var1["tasks"][0]["finish_variance_minutes"].as_i64()), (Some("Baseline1"), Some(0)));
    let var0 = c.call("get_variance", json!({ "tasks": [fe] }));
    assert_eq!(var0["tasks"][0]["finish_variance_minutes"], 480);
    let fe_task = c.call("get_task", json!({ "task": fe }));
    assert!(fe_task["other_baselines"]["baseline1"]["finish"].is_string(), "{fe_task}");
    assert_eq!(fe_task["baseline"]["finish_variance_minutes"], 480);
    let interim = c.call("set_interim_plan", json!({ "copy": "baseline", "into": "interim2", "tasks": [fe] }));
    assert_eq!((interim["tasks"].as_u64(), interim["tasks_written"].as_u64()), (Some(1), Some(1)));
    assert_eq!(c.call("get_task", json!({ "task": fe }))["interim_plans"]["interim2"]["finish"], fe_var["baseline_finish"]);
    // An interim plan's dates copy into a baseline (Microsoft's pjSaveBaselineFrom lists Start1-10 as
    // sources). Cleared again so the counts below hold.
    let copied = c.call("set_interim_plan", json!({ "copy": "interim2", "into": "baseline3" }));
    assert_eq!(copied["tasks_written"], 1);
    assert_eq!(c.call("get_task", json!({ "task": fe }))["other_baselines"]["baseline3"]["finish"], fe_var["baseline_finish"]);
    assert_eq!(c.call("clear_baseline", json!({ "baseline": 3 }))["tasks_cleared"], 1);
    c.call_err("set_interim_plan", json!({ "copy": "baseline", "into": "scheduled" }));
    c.call_err("set_baseline", json!({ "baseline": 11 }));
    c.call_err("clear_baseline", json!({ "baseline": 1, "interim_plan": 2 }));
    let listed = c.call("list_baselines", json!({}));
    assert_eq!(listed["baselines"].as_array().unwrap().len(), 11);
    assert_eq!(listed["baselines"][1]["tasks"], 8);
    assert_eq!(listed["baselines"][2]["tasks"], 0);
    assert_eq!(listed["interim_plans"].as_array().unwrap().len(), 1);
    // Review fixes: an empty task list never means "everything"; copying an empty plan is
    // refused rather than erasing the target; names and null work like everywhere else.
    c.call_err("set_interim_plan", json!({ "copy": "scheduled", "into": "interim3", "tasks": [] }));
    c.call_err("clear_baseline", json!({ "tasks": [] }));
    c.call_err("set_interim_plan", json!({ "copy": "baseline7", "into": "baseline" }));
    assert_eq!(c.call("list_baselines", json!({}))["baselines"][0]["tasks"], 8, "Baseline is untouched");
    assert_eq!(c.call("clear_baseline", json!({ "baseline": null, "interim_plan": "interim2" }))["tasks_cleared"], 1);
    let ev = c.call("update_project", json!({ "earned_value_baseline": "baseline1" }));
    assert_eq!(ev["settings"]["earned_value_baseline"], "Baseline1", "{ev}");
    assert_eq!(c.call("project_statistics", json!({}))["earned_value"]["baseline"], "Baseline1");
    c.call_err("update_project", json!({ "earned_value_baseline": 11 }));
    c.call("update_project", json!({ "earned_value_baseline": 0 }));
    assert_eq!(c.call("clear_baseline", json!({ "baseline": "baseline1" }))["tasks_cleared"], 8);
    let stats = c.call("project_statistics", json!({}));
    assert_eq!(stats["milestones"], 1);
    assert_eq!(stats["summary_tasks"], 2);
    assert!(stats["earned_value"].is_object());
    assert_eq!(stats["milestones_status"][0]["members"], 2);
    let ms = c.call("milestone_status", json!({}));
    assert_eq!(ms["milestones"][0]["name"], "Launch");
    let crit = c.call("critical_path", json!({ "near_critical_slack": "5d" }));
    assert!(crit["critical_count"].as_u64().unwrap() >= 3);
    let sched = c.call_raw("get_schedule", json!({}));
    let table = sched["content"][0]["text"].as_str().unwrap();
    assert!(table.contains("Wireframes") && table.contains("milestone"), "{table}");
    assert_eq!(sched["structuredContent"]["tasks"].as_array().unwrap().len(), 8);
    let late = c.call("list_tasks", json!({ "filter": "milestones" }));
    assert_eq!(late["total"], 1);
    let found = c.call("list_tasks", json!({ "search": "end", "include_schedule": false }));
    assert_eq!(found["total"], 2); // Frontend, Backend

    // --- Milestone membership & outline editing ------------------------------
    let ms = c.call("create_milestone", json!({ "name": "Design approved", "members": [wf, vd], "after": vd }));
    assert_eq!(ms["level"], 2);
    assert_eq!(ms["parent"]["id"], design);
    let ms_id = ms["id"].as_u64().unwrap();
    let m2 = c.call("update_milestone_members", json!({ "milestone": ms_id, "remove": [wf] }));
    assert_eq!(m2["members"].as_array().unwrap().len(), 1);
    let moved = c.call("move_task", json!({ "task": "QA", "after": "Launch" }));
    assert_eq!(moved["level"], 1);
    assert!(moved["parent"].is_null());
    let moved = c.call("move_task", json!({ "task": "QA", "parent": "Build" }));
    assert_eq!(moved["level"], 2);
    c.call_err("move_task", json!({ "task": "Build", "parent": fe }));
    c.call("outdent_tasks", json!({ "tasks": ["QA"] }));
    assert_eq!(c.call("get_task", json!({ "task": "QA" }))["level"], 1);
    c.call("indent_tasks", json!({ "tasks": ["QA"] }));
    assert_eq!(c.call("get_task", json!({ "task": "QA" }))["level"], 2);
    let chain = c.call("create_tasks", json!({ "after": "Launch", "tasks": [{ "name": "Docs A", "level": 1 }, { "name": "Docs B", "level": 2 }, { "name": "Docs C", "level": 2 }] }));
    let a_id = created_id(&chain, "Docs A");
    let b_id = created_id(&chain, "Docs B");
    let c_id = created_id(&chain, "Docs C");
    c.call("link_chain", json!({ "tasks": [b_id, c_id], "lag": "1d" }));
    assert_eq!(c.call("get_task", json!({ "task": c_id }))["predecessor_links"][0]["lag"]["text"], "+1 day");
    // A summary listed with its own subtasks is left out (issue 65), and said so.
    c.call("unlink_tasks", json!({ "tasks": [b_id, c_id] }));
    let linked = c.call("link_chain", json!({ "tasks": [a_id, b_id, c_id], "lag": "1d" }));
    assert_eq!((linked["links"].as_u64(), linked["left_out_summaries"][0]["name"].as_str()), (Some(1), Some("Docs A")));
    let names: Vec<&str> = linked["tasks"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, ["Docs B", "Docs C"]);
    assert_eq!(c.call("get_task", json!({ "task": c_id }))["predecessor_links"][0]["lag"]["text"], "+1 day");
    assert!(c.call_err("link_chain", json!({ "tasks": [a_id, b_id] })).contains("fewer than two tasks"));
    let del = c.call("delete_tasks", json!({ "tasks": [a_id] }));
    assert_eq!(del["deleted"].as_array().unwrap().len(), 3);

    // --- History ------------------------------------------------------------
    let hist = c.call("get_history", json!({ "limit": 5 }));
    assert_eq!(hist["undo_stack"][0]["label"], "Delete tasks");
    assert_eq!(hist["undo_stack"][0]["source"], "agent");
    let undone = c.call("undo", json!({}));
    assert_eq!(undone["undone"][0], "Delete tasks");
    assert_eq!(c.call("get_task", json!({ "task": a_id }))["name"], "Docs A");
    c.call("redo", json!({}));
    c.call_err("get_task", json!({ "task": a_id }));
    c.call_err("redo", json!({}));

    // --- Save, close, reopen ------------------------------------------------
    let saved = c.call("save_project", json!({}));
    assert_eq!(saved["saved"], true);
    let before = c.call("list_tasks", json!({}));
    c.call("close_project", json!({}));
    assert_eq!(c.call("list_documents", json!({}))["documents"].as_array().unwrap().len(), 0);
    let reopened = c.call("open_project", json!({ "path": path.to_str().unwrap() }));
    assert_eq!(reopened["project"]["name"], "Website");
    assert_eq!(reopened["project"]["dirty"], false);
    let after = c.call("list_tasks", json!({}));
    assert_eq!(before["tasks"], after["tasks"]);
    assert_eq!(c.call("get_resource", json!({ "resource": "Bob" }))["calendar"]["name"], "Part time");
    c.call_err("undo", json!({}));

    // Save as + dirty-close protection.
    c.call("create_task", json!({ "name": "After reopen" }));
    let e = c.call_err("close_project", json!({}));
    assert!(e.contains("unsaved"), "{e}");
    let copy = dir.path().join("copy");
    let saved = c.call("save_project", json!({ "path": copy.to_str().unwrap() }));
    assert!(saved["path"].as_str().unwrap().ends_with("copy.plancraft"));
    assert!(dir.path().join("copy.plancraft").exists());

    assert!(c.changes.load(Ordering::SeqCst) > 30);
}

#[test]
fn multiple_documents_and_selection() {
    let c = Client::new();
    c.call("new_project", json!({ "name": "Alpha", "start": "2026-10-19" }));
    c.call("create_task", json!({ "name": "A1" }));
    c.call("new_project", json!({ "name": "Beta", "start": "2026-10-19" }));
    c.call("create_task", json!({ "name": "B1" }));
    c.call("create_task", json!({ "name": "B2" }));
    let docs = c.call("list_documents", json!({}));
    assert_eq!(docs["documents"].as_array().unwrap().len(), 2);
    assert_eq!(docs["active"], 2);
    assert_eq!(c.call("list_tasks", json!({ "document": "Alpha" }))["total"], 1);
    assert_eq!(c.call("list_tasks", json!({ "document": 2 }))["total"], 2);
    c.call("set_active_document", json!({ "document": "alpha" }));
    assert_eq!(c.call("list_tasks", json!({}))["total"], 1);
    let e = c.call_err("list_tasks", json!({ "document": "Gamma" }));
    assert!(e.contains("Alpha") && e.contains("Beta"), "{e}");
    c.call("close_project", json!({ "document": 1, "discard_changes": true }));
    assert_eq!(c.call("get_project", json!({}))["project"]["name"], "Beta");
}

#[test]
fn cross_document_external_links() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = dir.path().join("platform.plancraft");
    let b_path = dir.path().join("sub").join("app.plancraft");
    std::fs::create_dir_all(b_path.parent().unwrap()).unwrap();
    let c = Client::new();

    c.call("new_project", json!({ "name": "Platform", "start": "2026-10-19", "path": a_path.to_str().unwrap() }));
    let api = c.call("create_task", json!({ "name": "API ready", "duration": "10d" }));
    let api_id = api["id"].as_u64().unwrap();
    assert_eq!(api["finish"], "2026-10-30 17:00");
    c.call("save_project", json!({}));

    c.call("new_project", json!({ "name": "App", "start": "2026-10-19", "path": b_path.to_str().unwrap() }));
    c.call("create_task", json!({ "name": "Integrate", "duration": "2d" }));
    let ext = c.call("add_external_project", json!({ "path": a_path.to_str().unwrap() }));
    assert_eq!(ext["external_project"]["name"], "Platform");
    assert_eq!(ext["external_project"]["path"], "../platform.plancraft");
    let list = c.call("list_external_projects", json!({}));
    assert_eq!(list["external_projects"][0]["exists"], true);
    let tasks = c.call("list_external_tasks", json!({ "external_project": "Platform" }));
    assert_eq!(tasks["tasks"][0]["name"], "API ready");
    assert_eq!(tasks["tasks"][0]["id"], api_id);

    let linked = c.call("link_external_task", json!({ "external_project": "Platform", "task": "API ready", "successor": "Integrate" }));
    assert_eq!(linked["successor"]["start"], "2026-11-02 08:00");
    let integ = c.call("get_task", json!({ "task": "Integrate" }));
    assert_eq!(integ["predecessor_links"][0]["external"], true);
    assert_eq!(integ["predecessor_links"][0]["external_project"], "Platform");
    assert_eq!(integ["predecessors"], format!("Platform\\{api_id}"));
    let ms =
        c.call("create_milestone", json!({ "name": "Platform done", "members": [{ "external_project": "Platform", "task": api_id }] }));
    assert_eq!(ms["finish"], "2026-10-30 17:00");
    // Regression (review): members written with the `project` alias failed with a misleading
    // "try again" after the linked files moved out of the workspace lock.
    let alias =
        c.call("create_milestone", json!({ "name": "Platform done (alias)", "members": [{ "project": "Platform", "task": api_id }] }));
    assert_eq!(alias["finish"], "2026-10-30 17:00");
    c.call("delete_tasks", json!({ "tasks": ["Platform done (alias)"] }));
    // Regression (review of issue 21's fix): create_tasks took members in other projects without
    // reading them, so a missing task went unnoticed and a real one lent the milestone no date.
    for task in [json!(api_id), json!(999)] {
        let e = c.call_err(
            "create_tasks",
            json!({ "tasks": [{ "name": "Bulk", "members": [{ "external_project": "Platform", "task": task }] }] }),
        );
        assert!(e.contains("update_milestone_members"), "{e}");
    }
    assert!(c.call_err("get_task", json!({ "task": "Bulk" })).contains("Bulk"));
    c.call_err("link_external_task", json!({ "external_project": "Platform", "task": 999, "successor": "Integrate" }));
    c.call_err("link_external_task", json!({ "external_project": "Nope", "task": 1, "successor": "Integrate" }));
    c.call("save_project", json!({}));

    // The other document changes: its new dates flow in on refresh.
    c.call("update_task", json!({ "document": "Platform", "task": api_id, "duration": "12d" }));
    c.call("save_project", json!({ "document": "Platform" }));
    let r = c.call("refresh_external_links", json!({ "document": "App" }));
    assert_eq!(r["warnings"], json!([]));
    assert_eq!(c.call("get_task", json!({ "document": "App", "task": "Integrate" }))["start"], "2026-11-04 08:00");
    // Regression: the refresh skipped undo, attribution and the unsaved-changes flag. It is now an
    // agent's edit like any other, and undo brings the old dates back.
    {
        use plancraft_core::workspace::ChangeSource;
        let ws = c.server.workspace().lock().unwrap();
        let doc = ws.docs.iter().find(|d| d.project.name == "App").unwrap();
        assert!(doc.dirty);
        assert_eq!(doc.undo_label(), Some("Refresh Links"));
        assert_eq!(doc.last_change.as_ref().map(|(l, s)| (l.as_str(), *s)), Some(("Refresh Links", ChangeSource::Agent)));
    }
    c.call("undo", json!({ "document": "App" }));
    assert_eq!(c.call("get_task", json!({ "document": "App", "task": "Integrate" }))["start"], "2026-11-02 08:00");
    c.call("redo", json!({ "document": "App" }));
    // Regression (review): a refresh that finds nothing new is no edit: no undo step, and a saved
    // plan stays saved.
    c.call("save_project", json!({ "document": "App" }));
    let steps = |c: &Client| {
        let ws = c.server.workspace().lock().unwrap();
        let doc = ws.docs.iter().find(|d| d.project.name == "App").unwrap();
        (doc.history().len(), doc.dirty)
    };
    let (before, _) = steps(&c);
    c.call("refresh_external_links", json!({ "document": "App" }));
    let (after, dirty) = steps(&c);
    assert!(!dirty, "a refresh with nothing new leaves the plan saved");
    assert_eq!(after, before, "no undo step for a refresh with nothing new");

    // Reopen the dependent document from disk.
    c.call("save_project", json!({ "document": "App" }));
    c.call("close_project", json!({ "document": "App" }));
    c.call("close_project", json!({ "document": "Platform" }));
    c.call("open_project", json!({ "path": b_path.to_str().unwrap() }));
    let integ = c.call("get_task", json!({ "task": "Integrate" }));
    assert_eq!(integ["start"], "2026-11-04 08:00");
    let deps = c.call("list_dependencies", json!({}));
    assert_eq!(deps["links"][0]["external"], true);
    assert_eq!(deps["milestone_memberships"].as_array().unwrap().len(), 1);

    let removed = c.call("remove_external_project", json!({ "external_project": "Platform" }));
    assert_eq!(removed["links_removed"], 2);
    assert_eq!(c.call("get_task", json!({ "task": "Integrate" }))["start"], "2026-10-19 08:00");
}

#[test]
fn file_access_can_be_disabled() {
    use plancraft_core::workspace::Workspace;
    use plancraft_mcp::{McpServer, ServerOptions};
    let server = McpServer::with_options(Workspace::default().shared(), ServerOptions { allow_file_access: false, ..Default::default() });
    let r = server.call_tool("open_project", &json!({ "path": "/etc/passwd" }));
    assert_eq!(r["isError"], true);
    let r = server.call_tool("new_project", &json!({ "name": "X", "path": "/tmp/x.plancraft" }));
    assert_eq!(r["isError"], true);
    let r = server.call_tool("new_project", &json!({ "name": "X" }));
    assert_eq!(r["isError"], false);
}

/// Read-only: only the tools that read are offered, the others are refused, and none of the
/// offered ones changes a plan (whatever it is given).
#[test]
fn a_read_only_server_offers_only_tools_that_read() {
    use plancraft_core::workspace::Workspace;
    use plancraft_mcp::{McpServer, ServerOptions};
    // The plan is linked to a Project XML file, so mspdi_changes runs too (reading it).
    let dir = tempfile::tempdir().unwrap();
    let xml = dir.path().join("plan.xml");
    let demo = plancraft_core::sample::demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    plancraft_core::mspdi::save(&demo, &xml).unwrap();
    let mut ws = Workspace::default();
    ws.open(&xml).unwrap();
    let shared = ws.shared();
    let server = McpServer::with_options(shared.clone(), ServerOptions { read_only: true, allow_file_access: true, ..Default::default() });
    let init = server
        .handle_message(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } } }))
        .unwrap();
    assert!(init["result"]["instructions"].as_str().unwrap().contains("read-only"));
    let list = server.handle_message(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
    let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"get_project") && names.contains(&"list_tasks"), "{names:?}");
    assert!(!names.contains(&"update_task") && !names.contains(&"save_project") && !names.contains(&"export_csv"), "{names:?}");
    assert!(names.contains(&"mspdi_changes") && !names.contains(&"update_from_mspdi") && !names.contains(&"save_back_mspdi"), "{names:?}");
    assert_eq!(server.call_tool("save_back_mspdi", &json!({}))["isError"], true, "refused on a read-only server");
    assert_eq!(server.call_tool("update_from_mspdi", &json!({ "all": true }))["isError"], true);
    assert!(list["result"]["tools"].as_array().unwrap().iter().all(|t| t["annotations"]["readOnlyHint"] == true));
    assert!(names.len() < McpServer::new(Workspace::default().shared()).tools().len());

    // The whole workspace: which plans are open, which is active, and each one's state.
    let snapshot = || {
        let w = shared.lock().unwrap();
        let docs: Vec<(u64, u64, bool, usize)> = w.docs.iter().map(|d| (d.handle, d.revision, d.dirty, d.project.tasks.len())).collect();
        (w.active, docs)
    };
    let before = snapshot();
    let r = server.call_tool("update_task", &json!({ "task": 1, "name": "Renamed" }));
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("read-only"), "{r}");
    assert_eq!(server.call_tool("get_project", &json!({}))["isError"], false);
    // Every offered tool, with each argument it requires given a value from the demo plan (so
    // its handler runs), and with nothing: the workspace stays as it was.
    let value = |name: &str| match name {
        "task" => json!(2),
        "resource" => json!(1),
        "calendar" => json!(1),
        "external_project" => json!("Platform"),
        _ => json!("x"),
    };
    let tools = list["result"]["tools"].as_array().unwrap();
    let mut ran = 0;
    for t in tools {
        let name = t["name"].as_str().unwrap();
        let required: Vec<&str> =
            t["inputSchema"]["required"].as_array().map(|r| r.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
        let args: serde_json::Map<String, Value> = required.iter().map(|r| (r.to_string(), value(r))).collect();
        let r = server.call_tool(name, &Value::Object(args));
        if r["isError"] == false {
            ran += 1;
        }
        server.call_tool(name, &json!({}));
    }
    assert!(ran + 2 >= tools.len(), "only {ran} of {} tools ran: the sweep does not reach their code", tools.len());
    assert_eq!(snapshot(), before, "a tool offered as read-only changed the workspace");
    // The planning prompt is not offered either.
    let prompts = server.handle_message(json!({ "jsonrpc": "2.0", "id": 3, "method": "prompts/list" })).unwrap();
    let names: Vec<&str> = prompts["result"]["prompts"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["status_report"]);
}

#[test]
fn workspace_from_files_handles_new_and_existing() {
    let dir = tempfile::tempdir().unwrap();
    let fresh = dir.path().join("fresh");
    let ws = plancraft_mcp::workspace_from_files(std::slice::from_ref(&fresh)).unwrap();
    {
        let w = ws.lock().unwrap();
        assert_eq!(w.docs.len(), 1);
        assert_eq!(w.docs[0].project.name, "fresh");
        assert!(w.docs[0].path.as_ref().unwrap().ends_with("fresh.plancraft"));
    }
    assert!(!dir.path().join("fresh.plancraft").exists());
    let server = plancraft_mcp::McpServer::new(ws);
    assert_eq!(server.call_tool("save_project", &json!({}))["isError"], false);
    assert!(dir.path().join("fresh.plancraft").exists());
    let ws2 = plancraft_mcp::workspace_from_files(&[dir.path().join("fresh.plancraft")]).unwrap();
    assert!(!ws2.lock().unwrap().docs[0].dirty);
    assert!(plancraft_mcp::workspace_from_files(&[dir.path().join("missing-dir/x.plancraft")]).is_err());
    assert!(plancraft_mcp::workspace_from_files::<&str>(&[]).unwrap().lock().unwrap().docs.is_empty());
}

/// Regression: `close_project` with `discard_changes` closed a document holding the user's
/// unsaved edits from the app, and the app then pruned its recovery copy, so the work was gone.
#[test]
fn agents_cannot_discard_the_users_unsaved_work() {
    use plancraft_core::workspace::ChangeSource;
    let c = Client::new();
    c.call("new_project", json!({ "name": "Shared", "start": "2026-10-19" }));
    c.call("create_task", json!({ "name": "Agent task" }));
    // The user edits the same document in the app.
    {
        let mut ws = c.server.workspace().lock().unwrap();
        let doc = ws.active_doc_mut().unwrap();
        doc.edit_as("Add task", ChangeSource::User, |p| p.add_task("User task", None)).unwrap();
    }
    let e = c.call_err("close_project", json!({ "discard_changes": true }));
    assert!(e.contains("made by the user"), "{e}");
    assert_eq!(c.call("list_tasks", json!({}))["total"], 2, "the document is still open");

    // Undo through MCP is the agent's change, not the user's.
    c.call("new_project", json!({ "name": "Agent only", "start": "2026-10-19" }));
    c.call("create_task", json!({ "name": "Draft" }));
    c.call("undo", json!({}));
    {
        let ws = c.server.workspace().lock().unwrap();
        let doc = ws.active_doc().unwrap();
        assert_eq!(doc.last_change.as_ref().map(|(_, s)| *s), Some(ChangeSource::Agent));
        assert!(!doc.user_changes);
    }
    // An agent may still throw away its own unsaved work.
    c.call("close_project", json!({ "discard_changes": true }));
    assert_eq!(c.call("get_project", json!({}))["project"]["name"], "Shared");
}

/// Tools say when the document's file changed on disk or is gone, and reload_project loads it
/// again, as an undoable step, without ever discarding the user's unsaved changes.
#[test]
fn tools_report_files_changed_on_disk_and_reload_them() {
    use plancraft_core::workspace::ChangeSource;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plan.plancraft");
    let c = Client::new();
    c.call("new_project", json!({ "name": "Plan", "start": "2026-10-19", "path": path.to_str().unwrap() }));
    let r = c.call("get_project", json!({}));
    assert!(r.get("disk_notice").is_none(), "{r}");
    assert_eq!(r["project"]["disk"], "in_sync");
    let e = c.call_err("reload_project", json!({ "document": "nope" }));
    assert!(e.contains("no open document"), "{e}");

    let mut other = plancraft_core::io::load(&path).unwrap();
    other.add_task("Written elsewhere", None);
    plancraft_core::io::save(&other, &path).unwrap();
    let r = c.call("list_tasks", json!({}));
    assert!(r["disk_notice"].as_str().unwrap().contains("changed on disk"), "{r}");
    assert_eq!(c.call("list_documents", json!({}))["documents"][0]["disk"], "changed");

    // The user's unsaved changes are never discarded, even when asked.
    {
        let mut ws = c.server.workspace().lock().unwrap();
        ws.active_doc_mut().unwrap().edit_as("Add", ChangeSource::User, |p| p.add_task("User task", None)).unwrap();
    }
    let e = c.call_err("reload_project", json!({ "discard_changes": true }));
    assert!(e.contains("made by the user"), "{e}");
    c.call("undo", json!({}));
    {
        // The user's change was undone in the app (as the user), so the rest is the agent's.
        let mut ws = c.server.workspace().lock().unwrap();
        ws.active_doc_mut().unwrap().user_changes = false;
    }
    c.call("create_task", json!({ "name": "Agent draft" }));
    let e = c.call_err("reload_project", json!({}));
    assert!(e.contains("discard_changes"), "{e}");

    let r = c.call("reload_project", json!({ "discard_changes": true }));
    assert_eq!(r["reloaded"], true);
    assert!(r["changes"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().contains("Written elsewhere")), "{r}");
    assert!(r.get("disk_notice").is_none(), "{r}");
    assert_eq!(r["project"]["dirty"], false);
    let tasks = c.call("list_tasks", json!({}));
    assert_eq!(task(&tasks, "Written elsewhere")["name"], "Written elsewhere");
    assert_eq!(c.call("reload_project", json!({}))["reloaded"], false, "nothing new on disk");
    // The reload is one undoable step: undo brings back the agent's draft.
    c.call("undo", json!({}));
    assert_eq!(task(&c.call("list_tasks", json!({})), "Agent draft")["name"], "Agent draft");

    // A file replaced by garbage fails to reload and changes nothing.
    std::fs::write(&path, "{ not a plan").unwrap();
    let e = c.call_err("reload_project", json!({ "discard_changes": true }));
    assert!(e.contains("not a valid PlanCraft document"), "{e}");
    assert_eq!(task(&c.call("list_tasks", json!({})), "Agent draft")["name"], "Agent draft");

    // A deleted file is reported; saving writes it again.
    std::fs::remove_file(&path).unwrap();
    let r = c.call_raw("get_schedule", json!({}));
    assert!(r["content"][0]["text"].as_str().unwrap().contains("deleted or moved"), "{r}");
    c.call("save_project", json!({}));
    assert!(c.call("get_project", json!({})).get("disk_notice").is_none());
}

/// A plan open in another PlanCraft (its lock file says so) opens with a warning for the agent;
/// once that PlanCraft closes it, the lock is taken and the warning goes.
#[test]
fn tools_warn_when_a_plan_is_open_in_another_plancraft() {
    use plancraft_core::lock::{self, Owner};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plan.plancraft");
    plancraft_core::io::save(&plancraft_core::model::Project::new("Plan", plancraft_core::dates::ymd(2026, 11, 18).unwrap()), &path)
        .unwrap();
    let owner = Owner {
        user: "ana".into(),
        host: "studio-pc".into(),
        pid: 7,
        instance: "another-plancraft".into(),
        opened: "2026-11-18 09:15".into(),
        app: "PlanCraft 0.6.0".into(),
    };
    let lock_file = lock::lock_path(&path).unwrap();
    std::fs::write(&lock_file, serde_json::to_vec(&owner).unwrap()).unwrap();
    let c = Client::new();
    let r = c.call("open_project", json!({ "path": path.to_str().unwrap() }));
    let notice = r["disk_notice"].as_str().unwrap();
    // The lock file's text is quoted as what it is: data another program wrote.
    assert!(
        notice.contains("also open in another PlanCraft")
            && notice.contains("says: \"ana in PlanCraft 0.6.0 on studio-pc since 2026-11-18 09:15\""),
        "{notice}"
    );
    assert_eq!(r["project"]["open_elsewhere"], "ana in PlanCraft 0.6.0 on studio-pc since 2026-11-18 09:15");
    assert!(c.call("list_documents", json!({}))["documents"][0]["open_elsewhere"].is_string());

    std::fs::remove_file(&lock_file).unwrap();
    assert!(lock::maintain(c.server.workspace()));
    let r = c.call("get_project", json!({}));
    assert!(r.get("disk_notice").is_none(), "{r}");
    assert!(r["project"]["open_elsewhere"].is_null());
    assert!(lock_file.is_file(), "the lock is now this server's");
    c.call("close_project", json!({}));
    assert!(!lock_file.exists(), "and given back on close");
}

/// Regression: saving overwrote a file another program (a second PlanCraft, a standalone MCP
/// server, a sync tool) had changed since it was opened, silently losing that program's work.
#[test]
fn saving_never_silently_overwrites_another_programs_changes() {
    let dir = std::env::temp_dir().join(format!("plancraft-conflict-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("plan.plancraft");
    let c = Client::new();
    c.call("new_project", json!({ "name": "Plan", "start": "2026-10-19" }));
    c.call("save_project", json!({ "path": path.to_str().unwrap() }));

    // Another program rewrites the file (different size, so the change is visible at once).
    let mut other = plancraft_core::io::load(&path).unwrap();
    other.add_task("Written elsewhere", None);
    plancraft_core::io::save(&other, &path).unwrap();

    c.call("create_task", json!({ "name": "Mine" }));
    let e = c.call_err("save_project", json!({}));
    assert!(e.contains("changed by another program") && e.contains("overwrite"), "{e}");
    // Regression: naming the document's own file as 'path' went through Save As, which skipped
    // the check.
    let e = c.call_err("save_project", json!({ "path": path.to_str().unwrap() }));
    assert!(e.contains("changed by another program"), "{e}");
    assert!(plancraft_core::io::load(&path).unwrap().tasks.iter().any(|t| t.name == "Written elsewhere"), "the other version is intact");
    // Save As onto another existing file needs overwrite too.
    let other_file = dir.join("other.plancraft");
    std::fs::write(&other_file, "keep me").unwrap();
    let e = c.call_err("save_project", json!({ "path": other_file.to_str().unwrap() }));
    assert!(e.contains("already exists"), "{e}");
    assert_eq!(std::fs::read_to_string(&other_file).unwrap(), "keep me");

    c.call("save_project", json!({ "overwrite": true }));
    let saved = plancraft_core::io::load(&path).unwrap();
    assert!(saved.tasks.iter().any(|t| t.name == "Mine"));
    // Once saved, ordinary saves work again.
    c.call("create_task", json!({ "name": "More" }));
    c.call("save_project", json!({}));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn custom_fields_are_defined_set_and_shown() {
    let c = Client::new();
    c.call("new_project", json!({ "name": "Custom", "start": "2026-10-19" }));
    let t = c.call("create_task", json!({ "name": "Design" }));
    let id = t["id"].as_u64().unwrap();
    c.call("create_custom_field", json!({ "name": "Status", "choices": ["To do", "Doing", "Done"] }));
    c.call("create_custom_field", json!({ "name": "Budget", "type": "cost" }));
    c.call("create_custom_field", json!({ "name": "Approved", "type": "flag" }));

    let task = c.call("update_task", json!({ "task": id, "custom": { "status": "doing", "Budget": 1250.5, "Approved": true } }));
    assert_eq!(task["custom"]["Status"], "Doing", "{task}");
    assert_eq!(task["custom"]["Budget"], "$1250.50");
    assert_eq!(task["custom"]["Approved"], "Yes");
    let e = c.call_err("update_task", json!({ "task": id, "custom": { "Status": "Blocked" } }));
    assert!(e.contains("not one of the choices"), "{e}");
    let e = c.call_err("update_task", json!({ "task": id, "custom": { "Colour": "red" } }));
    assert!(e.contains("Status") && e.contains("Budget"), "lists the fields: {e}");

    let list = c.call("list_tasks", json!({}));
    assert_eq!(list["tasks"][0]["custom"]["Status"], "Doing");
    let fields = c.call("list_custom_fields", json!({}));
    assert_eq!(fields["custom_fields"][0]["tasks_with_value"], 1);

    c.call("update_custom_field", json!({ "field": "Status", "name": "Stage", "choices": ["Doing", "Done"] }));
    c.call("update_task", json!({ "task": id, "custom": { "Stage": null } }));
    assert!(c.call("get_task", json!({ "task": id }))["custom"].get("Stage").is_none());
    let left = c.call("delete_custom_field", json!({ "field": "Budget" }));
    assert_eq!(left["custom_fields"].as_array().unwrap().len(), 2);
    // Undo restores the deleted field and its value.
    c.call("undo", json!({}));
    assert_eq!(c.call("get_task", json!({ "task": id }))["custom"]["Budget"], "$1250.50");
}

#[test]
fn agents_set_page_setup_and_export_pdfs() {
    let dir = tempfile::tempdir().unwrap();
    let c = Client::new();
    c.call("new_project", json!({ "name": "Print me", "start": "2026-10-19" }));
    let a = c.call("create_task", json!({ "name": "Design", "duration": "5d" }));
    let b = c.call("create_task", json!({ "name": "Build", "duration": "10d", "predecessors": [a["id"]] }));
    assert!(b["id"].is_u64());

    let s = c.call("set_page_setup", json!({ "paper": "a4", "orientation": "portrait", "header": ["", "[Project] plan", ""] }));
    assert_eq!(s["page_setup"]["paper"], "A4", "{s}");
    assert_eq!(s["page_setup"]["orientation"], "Portrait");
    assert_eq!(s["page_setup"]["header"][1], "[Project] plan");
    let e = c.call_err("set_page_setup", json!({ "paper": "napkin" }));
    assert!(e.contains("letter"), "{e}");
    // Page Setup is an undoable edit.
    c.call("undo", json!({}));
    let back = c.call("set_page_setup", json!({}));
    assert_eq!(back["page_setup"]["paper"], "Letter", "undo put the old setup back: {back}");
    assert!(c.call_err("set_page_setup", json!({ "scale_percent": 5 })).contains("at least"));

    let path = dir.path().join("plan");
    let out = c.call("export_pdf", json!({ "path": path.to_str().unwrap(), "pages_wide": 2 }));
    assert_eq!(out["pages"], 2, "{out}");
    let pdf = dir.path().join("plan.pdf");
    let bytes = std::fs::read(&pdf).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7"));
    // Never silently replaces a file, never writes anything but a PDF.
    let e = c.call_err("export_pdf", json!({ "path": pdf.to_str().unwrap() }));
    assert!(e.contains("overwrite"), "{e}");
    c.call("export_pdf", json!({ "path": pdf.to_str().unwrap(), "overwrite": true, "view": "table" }));
    let e = c.call_err("export_pdf", json!({ "path": dir.path().join("plan.plancraft").to_str().unwrap() }));
    assert!(e.contains(".pdf"), "{e}");
    let e = c.call_err("export_pdf", json!({ "path": pdf.to_str().unwrap(), "overwrite": true, "from": "2026-12-01", "to": "2026-11-01" }));
    assert!(e.contains("before"), "{e}");
    // Dates outside 1900-2300 are refused, like everywhere else.
    let e = c.call_err("export_pdf", json!({ "path": pdf.to_str().unwrap(), "overwrite": true, "from": "0001-01-01" }));
    assert!(e.contains("between"), "{e}");
    // The Network Diagram and the Task Board print as drawings.
    for view in ["network", "board"] {
        let out = c.call("export_pdf", json!({ "path": pdf.to_str().unwrap(), "overwrite": true, "view": view, "pages_wide": 1 }));
        assert!(out["pages"].as_u64().unwrap() >= 1, "{out}");
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF-1.7"));
    }
    let e = c.call_err("export_pdf", json!({ "path": pdf.to_str().unwrap(), "overwrite": true, "view": "calendar" }));
    assert!(e.contains("network") && e.contains("board"), "{e}");
}

#[test]
fn agents_update_progress_and_reschedule_uncompleted_work() {
    let c = Client::new();
    c.call("new_project", json!({ "name": "Track me", "start": "2026-10-19" }));
    let a = c.call("create_task", json!({ "name": "Design", "duration": "2d" }));
    let b = c.call("create_task", json!({ "name": "Build", "duration": "4d", "predecessors": [a["id"]] }));
    let free = c.call("create_task", json!({ "name": "Docs", "duration": "1d" }));

    // Progress through Wednesday, as scheduled: Design done, Build a quarter done.
    c.call("update_project", json!({ "status_date": "2026-10-21" }));
    let r = c.call("update_progress_through", json!({}));
    assert_eq!(r["through"], "2026-10-21", "{r}");
    assert_eq!(r["updated"].as_array().unwrap().len(), 3, "{r}");
    let build = c.call("get_task", json!({ "task": b["id"] }));
    assert_eq!(build["percent_complete_entered"], 25, "{build}");
    assert_eq!(build["stop"], "2026-10-21 17:00", "{build}");

    // Work not done by Monday moves after it; actual dates stay.
    let r = c.call("reschedule_uncompleted_work", json!({ "date": "2026-10-26" }));
    assert_eq!(r["split"][0]["id"], b["id"], "{r}");
    assert!(r["constrained"].as_array().unwrap().is_empty(), "Docs is already complete: {r}");
    let build = c.call("get_task", json!({ "task": b["id"] }));
    assert_eq!(build["resume"], "2026-10-27 08:00", "{build}");
    assert_eq!(build["start"], "2026-10-21 08:00", "{build}");
    assert_eq!(build["finish"], "2026-10-29 17:00", "{build}");
    assert_eq!(build["parts"], json!([["2026-10-21 08:00", "2026-10-21 17:00"], ["2026-10-27 08:00", "2026-10-29 17:00"]]), "{build}");
    // A resume date before the stop is refused.
    let e = c.call_err("update_task", json!({ "task": b["id"], "resume": "2026-10-20" }));
    assert!(e.contains("after Stop"), "{e}");

    // Progress as remaining duration, and the resume date set directly.
    let t = c.call("update_task", json!({ "task": b["id"], "remaining_duration": "1d", "resume": null }));
    assert_eq!(t["duration"], "2 days", "1 day done + 1 day left: {t}");
    assert_eq!(t["percent_complete_entered"], 50, "{t}");
    let e = c.call_err("update_task", json!({ "task": free["id"], "resume": "2026-11-02" }));
    assert!(e.contains("1-99%"), "{e}");

    // 0%-or-100% never lowers progress; Mark on Track needs tasks.
    let r = c.call("update_progress_through", json!({ "date": "2026-10-19", "mode": "zero_or_hundred" }));
    assert!(r["updated"].as_array().unwrap().is_empty(), "{r}");
    assert!(c.call_err("update_progress_through", json!({ "mode": "sometimes" })).contains("scheduled"));
    assert!(c.call_err("mark_on_track", json!({ "tasks": [] })).contains("at least one"));
    c.call("mark_on_track", json!({ "tasks": [b["id"]] }));
    // Each update is one undoable edit.
    c.call("undo", json!({}));
}

#[test]
fn agents_split_tasks_and_create_recurring_tasks() {
    let c = Client::new();
    c.call("new_project", json!({ "name": "Rhythm", "start": "2026-10-19" }));
    let a = c.call("create_task", json!({ "name": "Build", "duration": "4d" }));
    let id = a["id"].clone();

    // Split Task: stop after Tuesday, go on next Monday; the duration stays 4 days.
    let s = c.call("split_task", json!({ "task": id, "start": "2026-10-20", "resume": "2026-10-26" }));
    assert_eq!(s["parts"].as_array().unwrap().len(), 2, "{s}");
    assert_eq!(s["parts"][1]["start"], "2026-10-26 08:00");
    assert_eq!(s["finish"], "2026-10-27 17:00");
    assert_eq!(s["splits"][0]["length"], "3 days");
    assert_eq!(c.call("get_task", json!({ "task": id }))["planned_splits"][0]["after_work"], "2 days");
    let s = c.call("set_split", json!({ "task": id, "split": 1, "length": "1d" }));
    assert_eq!(s["finish"], "2026-10-23 17:00", "{s}");
    let s = c.call("set_split", json!({ "task": id, "part": 2, "duration": "3d" }));
    assert_eq!((s["duration"].as_str(), s["finish"].as_str()), (Some("5 days"), Some("2026-10-26 17:00")), "{s}");
    c.call_err("set_split", json!({ "task": id, "split": 0, "length": "1d" }));
    c.call_err("set_split", json!({ "task": id, "split": 4, "length": "1d" }));
    c.call_err("split_task", json!({ "task": id, "start": "2026-10-21", "resume": "2026-10-20" }));
    let s = c.call("remove_splits", json!({ "task": id }));
    assert_eq!((s["removed"].as_u64(), s["parts"].as_array().map(Vec::len)), (Some(1), Some(0)), "{s}");

    // A weekly stand-up on Tuesdays and Thursdays, four times.
    let r = c.call(
        "create_recurring_task",
        json!({ "name": "Stand-up", "pattern": "weekly", "days": ["tuesday", "thu"], "occurrences": 4, "duration": "1h", "start": "2026-10-19" }),
    );
    let occ = r["occurrences"].as_array().unwrap();
    assert_eq!(occ.len(), 4, "{r}");
    assert_eq!((occ[0]["name"].as_str(), occ[0]["start"].as_str()), (Some("Stand-up 1"), Some("2026-10-20 08:00")));
    assert_eq!(r["recurrence"]["days"], json!(["tuesday", "thursday"]));
    let rid = r["id"].clone();
    // Resources on the recurring task work every occurrence.
    c.call("create_resource", json!({ "name": "Ana" }));
    c.call("assign_resource", json!({ "task": rid, "resource": "Ana" }));
    let first = c.call("get_task", json!({ "task": occ[0]["id"] }));
    assert_eq!(first["occurrence_of"]["id"], rid, "{first}");
    assert!(first["resources"].as_str().unwrap().contains("Ana"), "{first}");
    // Changing the pattern: monthly on the last Friday, six times; new occurrences get Ana too.
    let u =
        c.call("update_recurring_task", json!({ "task": rid, "pattern": "monthly", "nth": "last", "weekday": "friday", "occurrences": 6 }));
    let occ = u["occurrences"].as_array().unwrap();
    assert_eq!(occ.len(), 6, "{u}");
    assert_eq!(occ[0]["start"], "2026-10-30 08:00");
    let last = c.call("get_task", json!({ "task": occ[5]["id"] }));
    assert!(last["resources"].as_str().unwrap().contains("Ana"), "{last}");
    assert_eq!(c.call("get_task", json!({ "task": rid }))["recurrence"]["nth"], "last");
    // Bad patterns are refused.
    c.call_err("create_recurring_task", json!({ "name": "X", "pattern": "hourly" }));
    c.call_err("create_recurring_task", json!({ "name": "X", "pattern": "weekly", "days": ["funday"] }));
    c.call_err("create_recurring_task", json!({ "name": "X", "pattern": "monthly", "day": 32 }));
    c.call_err("create_recurring_task", json!({ "name": "X", "pattern": "daily", "occurrences": 2, "end": "2027-01-01" }));
    c.call_err("update_recurring_task", json!({ "task": id, "pattern": "daily" }));
    // Review fixes: arguments that don't fit the pattern are refused; switching kinds keeps the
    // interval or the day; a recurring task asked to go inside another lands above it; occurrences
    // with progress are never deleted.
    c.call_err("update_recurring_task", json!({ "task": rid, "days": ["monday"] }));
    c.call_err("create_recurring_task", json!({ "name": "X", "pattern": "yearly", "every": 2 }));
    let u = c.call("update_recurring_task", json!({ "task": rid, "pattern": "monthly", "day": 15, "every": 3 }));
    let y = c.call("update_recurring_task", json!({ "task": rid, "pattern": "yearly" }));
    assert_eq!(y["recurrence"]["day"], 15, "{y}");
    let m = c.call("update_recurring_task", json!({ "task": rid, "pattern": "monthly", "nth": "first" }));
    assert_eq!(m["recurrence"]["nth"], "first", "{m}");
    assert!(u["occurrences"].as_array().unwrap().len() == 6);
    let inner = c.call(
        "create_recurring_task",
        json!({ "name": "Inner", "pattern": "daily", "occurrences": 2, "before": u["occurrences"][1]["id"] }),
    );
    let outer_row = c.call("get_task", json!({ "task": rid }))["row"].as_u64().unwrap();
    assert_eq!(inner["row"].as_u64().unwrap() + 3, outer_row, "Inner (and its 2 occurrences) sit above: {inner}");
    let occ = c.call("get_task", json!({ "task": rid }))["children"].clone();
    c.call("update_task", json!({ "task": occ[5]["id"], "percent_complete": 100 }));
    let e = c.call_err("update_recurring_task", json!({ "task": rid, "occurrences": 2 }));
    assert!(e.contains("progress"), "{e}");
    let ok = c.call("update_recurring_task", json!({ "task": rid, "occurrences": 6, "name": "Sync" }));
    assert_eq!(ok["occurrences_deleted"], 0);
    let listed = c.call("list_tasks", json!({ "search": "Sync 1" }));
    assert_eq!(listed["tasks"][0]["recurring"], true, "{listed}");
    // A split whose resume is far past 2300 is refused.
    c.call_err("split_task", json!({ "task": id, "start": "2026-10-20", "resume": "9999-01-01" }));

    // A recurring milestone, inserted above Build.
    let m = c.call(
        "create_recurring_task",
        json!({ "name": "Report", "pattern": "yearly", "month": "december", "day": 1, "occurrences": 2, "duration": 0, "before": id }),
    );
    assert_eq!(m["row"], 1, "{m}");
    assert_eq!(c.call("get_task", json!({ "task": m["occurrences"][0]["id"] }))["kind"], "milestone");
}

#[test]
fn agents_work_the_task_board() {
    let c = Client::new();
    c.call("new_project", json!({ "name": "Board", "start": "2026-10-19" }));
    let a = c.call("create_task", json!({ "name": "Write copy", "duration": "2d" }))["id"].clone();
    let b = c.call("create_task", json!({ "name": "Design banner", "duration": "1d" }))["id"].clone();
    let board = c.call("get_board", json!({}));
    let names: Vec<&str> = board["columns"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Not Started", "Next up", "In progress", "Done"]);
    assert_eq!(board["columns"][0]["count"], 2, "new tasks start in Not Started");
    assert_eq!(board["columns"][3]["percent_complete"], 100);

    // Moving a card to Done completes the task; to In progress keeps its progress.
    let moved = c.call("move_cards", json!({ "tasks": [a], "column": "done" }));
    assert_eq!(moved["columns"][0]["cards"][0]["percent_complete"], 100.0, "{moved}");
    c.call("update_task", json!({ "task": b, "board_status": "In progress", "percent_complete": 30 }));
    let t = c.call("get_task", json!({ "task": b }));
    assert_eq!((t["board_status"].as_str(), t["percent_complete_entered"].as_u64()), (Some("In progress"), Some(30)), "{t}");

    // Columns: add with a Set % Complete, rename, move, delete (cards go to the first column).
    c.call("add_board_column", json!({ "name": "Review", "position": 4, "percent_complete": 90 }));
    c.call("move_cards", json!({ "tasks": [b], "column": "Review" }));
    assert_eq!(c.call("get_task", json!({ "task": b }))["percent_complete_entered"], 90);
    let up = c.call("update_board_column", json!({ "column": "Review", "name": "QA", "position": 2, "percent_complete": null }));
    assert_eq!(up["columns"][1]["name"], "QA", "{up}");
    assert!(up["columns"][1]["percent_complete"].is_null());
    let del = c.call("delete_board_column", json!({ "column": "QA" }));
    assert_eq!(del["cards_moved_to_first_column"], 1);
    assert_eq!(c.call("get_task", json!({ "task": b }))["board_status"], "Not Started");

    // Hidden tasks have no card; errors are clear.
    c.call("update_task", json!({ "task": b, "show_on_board": false }));
    assert_eq!(c.call("get_board", json!({ "column": "Not Started" }))["columns"][0]["count"], 0);
    c.call_err("move_cards", json!({ "tasks": [a], "column": "Nowhere" }));
    c.call_err("add_board_column", json!({ "name": "done" }));
    c.call_err("add_board_column", json!({ "name": "X", "percent_complete": 101 }));
    c.call_err("update_board_column", json!({ "column": "Done", "position": 0 }));
    // Review fixes. A card moved with other changes waits for the new schedule: actual dates
    // come from it (regression: they came from the old one).
    let t = c.call("create_task", json!({ "name": "Ship", "duration": "3d", "board_status": "Done" }));
    let t = c.call("get_task", json!({ "task": t["id"] }));
    assert_eq!((t["actual_start"].as_str(), t["actual_finish"].as_str()), (Some("2026-10-19 08:00"), Some("2026-10-21 17:00")), "{t}");
    let u = c.call("create_task", json!({ "name": "Polish", "duration": "1d" }))["id"].clone();
    let u2 = c.call("update_task", json!({ "task": u, "duration": "5d", "board_status": "Done" }));
    assert_eq!(u2["finish"], "2026-10-23 17:00", "{u2}");
    // An explicit percent_complete wins over the column's.
    let w = c.call("update_task", json!({ "task": u, "board_status": "Done", "percent_complete": 30 }));
    assert_eq!(w["percent_complete_entered"], 30, "{w}");
    // A number is an id, text a name: a column named "3" doesn't hide column 3.
    c.call("add_board_column", json!({ "name": "3" }));
    let by_id = c.call("get_board", json!({ "column": 3 }));
    assert_eq!(by_id["columns"][0]["name"], "In progress", "{by_id}");
    assert_eq!(c.call("get_board", json!({ "column": "3" }))["columns"][0]["name"], "3");
    c.call_err("get_board", json!({ "column": "BB3" }));
    c.call_err("update_board_column", json!({ "column": "3" }));
    let limited = c.call("get_board", json!({ "column": "Done", "limit": 1 }));
    assert_eq!((limited["columns"][0]["count"].as_u64(), limited["columns"][0]["truncated"].as_bool()), (Some(3), Some(true)), "{limited}");
    c.call("delete_board_column", json!({ "column": "3" }));
    for col in ["Not Started", "Next up", "In progress"] {
        c.call("delete_board_column", json!({ "column": col }));
    }
    c.call_err("delete_board_column", json!({ "column": "Done" }));
}

#[test]
fn agents_export_and_import_microsoft_project_xml() {
    let dir = tempfile::tempdir().unwrap();
    let c = Client::new();
    c.call("new_project", json!({ "name": "Exchange", "start": "2026-10-19" }));
    let a = c.call("create_task", json!({ "name": "Design", "duration": "5d" }));
    c.call("create_task", json!({ "name": "Build", "duration": "10d", "predecessors": [a["id"]] }));
    c.call("update_task", json!({ "task": a["id"], "board_status": "In progress" }));

    let out = c.call("export_mspdi", json!({ "path": dir.path().join("plan").to_str().unwrap() }));
    assert_eq!(out["tasks"], 2, "{out}");
    assert!(out["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("Task Board")), "{out}");
    let xml = dir.path().join("plan.xml");
    assert!(std::fs::read_to_string(&xml).unwrap().contains("<Name>Build</Name>"));
    // Never silently replaces a file, never writes anything but .xml.
    assert!(c.call_err("export_mspdi", json!({ "path": xml.to_str().unwrap() })).contains("overwrite"));
    c.call("export_mspdi", json!({ "path": xml.to_str().unwrap(), "overwrite": true }));
    assert!(c.call_err("export_mspdi", json!({ "path": dir.path().join("plan.pdf").to_str().unwrap() })).contains(".xml"));
    assert!(c.call_err("export_mspdi", json!({ "path": " " })).contains("empty"));
    // Another program's .xml file is never replaced, even with overwrite.
    let pom = dir.path().join("pom.xml");
    std::fs::write(&pom, "<project/>").unwrap();
    let e = c.call_err("export_mspdi", json!({ "path": pom.to_str().unwrap(), "overwrite": true }));
    assert!(e.contains("not a Microsoft Project XML file"), "{e}");
    assert_eq!(std::fs::read_to_string(&pom).unwrap(), "<project/>");

    // Importing opens a new unsaved document an agent may save or close.
    let opened = c.call("open_project", json!({ "path": xml.to_str().unwrap() }));
    assert!(opened["import_notes"].is_array(), "{opened}");
    assert_eq!(opened["statistics"]["tasks"], 2, "{opened}");
    let e = c.call_err("save_project", json!({}));
    assert!(e.contains("path"), "{e}");
    // Opening it again shows the same unsaved import; saving it as .xml is refused.
    let again = c.call("open_project", json!({ "path": xml.to_str().unwrap() }));
    assert_eq!(again["document"], opened["document"]);
    let e = c.call_err("save_project", json!({ "path": xml.to_str().unwrap(), "overwrite": true }));
    assert!(e.contains(".plancraft"), "{e}");
    let saved = c.call("save_project", json!({ "path": dir.path().join("imported").to_str().unwrap() }));
    assert!(saved["path"].as_str().unwrap().ends_with("imported.plancraft"), "{saved}");
    c.call("close_project", json!({}));

    // Something that is not a Project XML file is refused with a reason.
    let bad = dir.path().join("bad.xml");
    std::fs::write(&bad, "<html/>").unwrap();
    let e = c.call_err("open_project", json!({ "path": bad.to_str().unwrap() }));
    assert!(e.contains("not a Microsoft Project XML file"), "{e}");
}

/// An agent lists what changed in the Project XML file a plan was imported from, takes it in,
/// and finds nothing left to take in afterwards; a choice needs the token of the list it was
/// made from, conflicts need a choice, and pairs are checked.
#[test]
fn agents_update_a_plan_from_its_microsoft_project_xml_file() {
    let dir = tempfile::tempdir().unwrap();
    let c = Client::new();
    c.call("new_project", json!({ "name": "Exchange", "start": "2026-10-19" }));
    let e = c.call_err("mspdi_changes", json!({}));
    assert!(e.contains("not linked"), "{e}");
    let a = c.call("create_task", json!({ "name": "Design", "duration": "5d" }));
    c.call("create_task", json!({ "name": "Build", "duration": "10d", "predecessors": [a["id"]] }));
    c.call("create_task", json!({ "name": "Test", "duration": "3d" }));
    let xml = dir.path().join("plan.xml");
    c.call("export_mspdi", json!({ "path": xml.to_str().unwrap() }));
    c.call("close_project", json!({ "discard_changes": true }));
    c.call("open_project", json!({ "path": xml.to_str().unwrap() }));

    // Changed in Project: two tasks renamed. Here: one of them renamed too.
    let text = std::fs::read_to_string(&xml)
        .unwrap()
        .replace("<Name>Build</Name>", "<Name>Build and test</Name>")
        .replace("<Name>Test</Name>", "<Name>Checks</Name>");
    std::fs::write(&xml, text).unwrap();
    let tasks = c.call("list_tasks", json!({}));
    let test_id = tasks.to_string();
    let test_id = serde_json::from_str::<Value>(&test_id).unwrap();
    let test_id = find_task_id(&test_id, "Test");
    c.call("update_task", json!({ "task": test_id, "name": "Testing" }));
    let listed = c.call("mspdi_changes", json!({}));
    assert_eq!(listed["linked"], true, "{listed}");
    let changes = listed["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2, "{listed}");
    let build = changes.iter().find(|c| c["file"] == "Build and test").unwrap();
    assert_eq!((build["origin"].as_str(), build["ticked"].as_bool()), (Some("file"), Some(true)));
    let both = changes.iter().find(|c| c["file"] == "Checks").unwrap();
    assert_eq!((both["origin"].as_str(), both["item"].as_str(), both["ticked"].as_bool()), (Some("both"), Some("Testing"), Some(false)));
    let token = listed["token"].as_str().unwrap().to_string();

    // A conflict needs a choice; a choice needs its token; junk is refused.
    let e = c.call_err("update_from_mspdi", json!({}));
    assert!(e.contains("need a choice"), "{e}");
    let e = c.call_err("update_from_mspdi", json!({ "changes": [0] }));
    assert!(e.contains("token"), "{e}");
    let e = c.call_err("update_from_mspdi", json!({ "changes": [0], "token": "0000" }));
    assert!(e.contains("changed since"), "{e}");
    let e = c.call_err("update_from_mspdi", json!({ "changes": [99], "token": token }));
    assert!(e.contains("no change 99"), "{e}");
    let e = c.call_err("update_from_mspdi", json!({ "all": true, "suggested": true }));
    assert!(e.contains("one of"), "{e}");
    for bad in [json!([{ "file_task": 2, "task": "1" }]), json!([{ "file_task": 2, "bogus": 1 }]), json!([{ "file_task": 2 }])] {
        let e = c.call_err("mspdi_changes", json!({ "pairs": bad }));
        assert!(e.contains("pairs"), "{e}");
    }

    // The file's name for Build, this plan's for Test.
    let done = c.call("update_from_mspdi", json!({ "changes": [build["index"]], "token": token }));
    assert_eq!(done["changed"], 1, "{done}");
    assert_eq!(done["kept_here"], json!([both["index"]]), "{done}");
    let tasks = c.call("list_tasks", json!({})).to_string();
    assert!(tasks.contains("Build and test") && tasks.contains("Testing") && !tasks.contains("Checks"), "{tasks}");
    let again = c.call("mspdi_changes", json!({ "path": xml.to_str().unwrap() }));
    assert!(again["changes"].as_array().unwrap().is_empty(), "{again}");
    // One undoable step.
    c.call("undo", json!({}));
    assert!(!c.call("list_tasks", json!({})).to_string().contains("Build and test"));
}

/// The id of the task named `name` in a list_tasks result (wherever the list sits in it).
fn find_task_id(v: &Value, name: &str) -> Value {
    match v {
        Value::Object(o) if o.get("name").and_then(Value::as_str) == Some(name) && o.contains_key("id") => o["id"].clone(),
        Value::Object(o) => o.values().map(|x| find_task_id(x, name)).find(|x| !x.is_null()).unwrap_or(Value::Null),
        Value::Array(a) => a.iter().map(|x| find_task_id(x, name)).find(|x| !x.is_null()).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// An agent saves a plan's changes back into the Project XML file it came from: a preview
/// first, then the file with the preview's token, keeping what PlanCraft does not read; never
/// into another program's file, not from a stale preview, not over changes made in Project
/// since, and not at all when nothing changes.
#[test]
fn agents_save_a_plan_back_to_its_microsoft_project_xml_file() {
    let dir = tempfile::tempdir().unwrap();
    let c = Client::new();
    c.call("new_project", json!({ "name": "Exchange", "start": "2026-10-19" }));
    let a = c.call("create_task", json!({ "name": "Design", "duration": "5d" }));
    c.call("create_task", json!({ "name": "Build", "duration": "10d", "predecessors": [a["id"]] }));
    let e = c.call_err("save_back_mspdi", json!({}));
    assert!(e.contains("not linked"), "{e}");
    let xml = dir.path().join("plan.xml");
    c.call("export_mspdi", json!({ "path": xml.to_str().unwrap() }));
    let text =
        std::fs::read_to_string(&xml).unwrap().replace("<IgnoreResourceCalendar>", "<Hyperlink>Spec</Hyperlink><IgnoreResourceCalendar>");
    std::fs::write(&xml, &text).unwrap();
    c.call("close_project", json!({ "discard_changes": true }));
    c.call("open_project", json!({ "path": xml.to_str().unwrap() }));
    // Nothing changed: nothing written.
    let nothing = c.call("save_back_mspdi", json!({}));
    assert_eq!((nothing["written"].as_bool(), nothing["total"].as_u64()), (Some(false), Some(0)), "{nothing}");
    assert_eq!(std::fs::read_to_string(&xml).unwrap(), text);

    let build = find_task_id(&c.call("list_tasks", json!({})), "Build");
    c.call("update_task", json!({ "task": build, "name": "Build and test" }));
    let preview = c.call("save_back_mspdi", json!({ "preview": true }));
    assert_eq!(preview["written"], false, "{preview}");
    assert!(preview["changes"].as_array().unwrap().iter().any(|ch| ch["after_saving"] == "Build and test"), "{preview}");
    assert_eq!(std::fs::read_to_string(&xml).unwrap(), text, "a preview writes nothing");
    let e = c.call_err("save_back_mspdi", json!({ "token": "0000" }));
    assert!(e.contains("since the preview"), "{e}");
    // Another program's .xml file is never replaced; an existing file only with overwrite.
    let pom = dir.path().join("pom.xml");
    std::fs::write(&pom, "<project/>").unwrap();
    let e = c.call_err("save_back_mspdi", json!({ "path": pom.to_str().unwrap(), "overwrite": true }));
    assert!(e.contains("not a Microsoft Project XML file"), "{e}");
    let e = c.call_err("save_back_mspdi", json!({ "path": pom.to_str().unwrap() }));
    assert!(e.contains("overwrite"), "{e}");

    let done = c.call("save_back_mspdi", json!({ "token": preview["token"] }));
    assert_eq!(done["written"], true, "{done}");
    let written = std::fs::read_to_string(&xml).unwrap();
    assert!(written.contains("<Name>Build and test</Name>") && written.contains("<Hyperlink>Spec</Hyperlink>"));
    let after = c.call("mspdi_changes", json!({}));
    assert!(after["changes"].as_array().unwrap().is_empty(), "{after}");

    // To another file: the plan is linked to it then; the first stays as it was.
    c.call("update_task", json!({ "task": build, "name": "Build, test" }));
    let copy = dir.path().join("copy.xml");
    let moved = c.call("save_back_mspdi", json!({ "path": copy.to_str().unwrap() }));
    assert_eq!(moved["written"], true, "{moved}");
    assert_eq!(std::fs::read_to_string(&xml).unwrap(), written);
    assert!(std::fs::read_to_string(&copy).unwrap().contains("<Name>Build, test</Name>"));
    assert!(c.call("mspdi_changes", json!({}))["file"].as_str().unwrap().ends_with("copy.xml"));

    // Changed in Project since: update first.
    std::fs::write(&copy, std::fs::read_to_string(&copy).unwrap().replace("<Name>Design</Name>", "<Name>Design work</Name>")).unwrap();
    c.call("update_task", json!({ "task": build, "name": "Build" }));
    let e = c.call_err("save_back_mspdi", json!({}));
    assert!(e.contains("update from it first"), "{e}");
}

/// The update tools read files: refused when the server may not.
#[test]
fn the_update_tools_need_file_access() {
    use plancraft_core::workspace::Workspace;
    use plancraft_mcp::{McpServer, ServerOptions};
    let mut ws = Workspace::default();
    ws.add(plancraft_core::sample::demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap()), None);
    let server = McpServer::with_options(ws.shared(), ServerOptions { allow_file_access: false, ..Default::default() });
    for (tool, args) in
        [("mspdi_changes", json!({ "path": "/plans/x.xml" })), ("update_from_mspdi", json!({ "path": "/plans/x.xml", "all": true }))]
    {
        let r = server.call_tool(tool, &args);
        assert_eq!(r["isError"], true);
        assert!(r["content"][0]["text"].as_str().unwrap().contains("disabled"), "{r}");
    }
    // Save Back, with a plan linked to a file and changed: the file stays as it is.
    let dir = tempfile::tempdir().unwrap();
    let xml = dir.path().join("plan.xml");
    plancraft_core::mspdi::save(&plancraft_core::sample::demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap()), &xml).unwrap();
    let before = std::fs::read(&xml).unwrap();
    let mut ws = Workspace::default();
    ws.open(&xml).unwrap();
    let doc = ws.active_doc_mut().unwrap();
    let t = doc.project.tasks[1].id;
    doc.edit("Rename", |p| p.tasks.iter_mut().find(|x| x.id == t).unwrap().name = "Renamed".into()).unwrap();
    let server = McpServer::with_options(ws.shared(), ServerOptions { allow_file_access: false, ..Default::default() });
    let r = server.call_tool("save_back_mspdi", &json!({}));
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("disabled"), "{r}");
    assert_eq!(std::fs::read(&xml).unwrap(), before);
}

/// An agent previews a spreadsheet, corrects a column the headings didn't give away, imports it,
/// saves it as a plan, and exports it as CSV again.
#[test]
fn spreadsheet_import_and_csv_export() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("team.csv");
    std::fs::write(&csv, "Step,Days,Begins,After,People\nDesign,3,19/10/2026,,Ana\nBuild,5,,1,\"Ana; Ben\"\nShip,0,,2,\n").unwrap();
    let c = Client::new();

    let preview = c.call("import_spreadsheet", json!({ "path": csv.to_str().unwrap(), "preview": true }));
    assert_eq!(preview["rows"], 3);
    assert_eq!(preview["date_order"], "day_first", "19/10/2026 can only be day first");
    let fields: Vec<Value> = preview["columns"].as_array().unwrap().iter().map(|c| c["field"].clone()).collect();
    assert_eq!(fields, [Value::Null, json!("duration"), json!("start"), json!("predecessors"), Value::Null]);
    assert_eq!(c.call("list_documents", json!({}))["documents"].as_array().unwrap().len(), 0, "a preview imports nothing");

    let imported = c.call(
        "import_spreadsheet",
        json!({ "path": csv.to_str().unwrap(), "columns": { "Step": "name", "5": "resources" }, "name": "Team plan" }),
    );
    assert_eq!(imported["project"]["name"], "Team plan");
    let tasks = c.call("list_tasks", json!({}));
    let build = task(&tasks, "Build");
    assert_eq!(build["start"], "2026-10-22 08:00");
    assert_eq!(build["resources"], "Ana,Ben");
    assert_eq!(task(&tasks, "Ship")["kind"], "milestone");
    assert!(imported["import_notes"].as_array().unwrap().is_empty(), "{}", imported["import_notes"]);

    let saved = dir.path().join("team.plancraft");
    c.call("save_project", json!({ "path": saved.to_str().unwrap() }));
    assert!(saved.exists());

    let out = dir.path().join("again.csv");
    let exported = c.call("export_csv", json!({ "path": out.to_str().unwrap() }));
    assert_eq!((exported["table"].as_str(), exported["rows"].as_u64()), (Some("tasks"), Some(3)));
    assert!(c.call_err("export_csv", json!({ "path": out.to_str().unwrap() })).contains("already exists"));
    // The other tables.
    let people = dir.path().join("people.csv");
    let exported = c.call("export_csv", json!({ "path": people.to_str().unwrap(), "table": "resources" }));
    assert_eq!((exported["table"].as_str(), exported["rows"].as_u64()), (Some("resources"), Some(2)));
    let text = std::fs::read_to_string(&people).unwrap();
    assert!(text.starts_with("\u{feff}ID,Unique ID,Name,Type") && text.contains("\"Ana\"") && text.contains("\"Ben\""), "{text}");
    let who = dir.path().join("who.csv");
    let exported = c.call("export_csv", json!({ "path": who.to_str().unwrap(), "table": "assignments" }));
    assert_eq!(exported["rows"], 3, "Ana on Design, Ana and Ben on Build");
    let text = std::fs::read_to_string(&who).unwrap();
    let rows: Vec<&str> = text.lines().skip(1).collect();
    assert!(rows[0].contains("\"Design\"") && rows[1..].iter().all(|l| l.contains("\"Build\"")), "in task order: {text}");
    let wrong = c.call_err("export_csv", json!({ "path": dir.path().join("x.csv").to_str().unwrap(), "table": "people" }));
    assert!(wrong.contains("unknown table"), "{wrong}");
    // Only some columns: in the table's order, whatever order they are named in.
    let names = dir.path().join("names.csv");
    let exported = c.call("export_csv", json!({ "path": names.to_str().unwrap(), "table": "resources", "columns": ["Name", "ID"] }));
    assert_eq!(exported["rows"], 2);
    let text = std::fs::read_to_string(&names).unwrap();
    assert!(text.starts_with("\u{feff}ID,Name\n") && text.contains("\"Ana\""), "{text}");
    let wrong = c.call_err("export_csv", json!({ "path": dir.path().join("y.csv").to_str().unwrap(), "columns": ["Salary"] }));
    assert!(wrong.contains("no column 'Salary'") && wrong.contains("Duration"), "{wrong}");
    assert!(!dir.path().join("y.csv").exists());
    let wrong = c.call_err("export_csv", json!({ "path": dir.path().join("z.csv").to_str().unwrap(), "columns": [3] }));
    assert!(wrong.contains("array of strings"), "{wrong}");
    let back = c.call("import_spreadsheet", json!({ "path": out.to_str().unwrap() }));
    assert_eq!(back["project"]["name"], "again");
    assert_eq!(task(&c.call("list_tasks", json!({})), "Build")["predecessors"], "1");

    let wrong = c.call_err("import_spreadsheet", json!({ "path": csv.to_str().unwrap(), "columns": { "Nope": "name" } }));
    assert!(wrong.contains("there is no column 'Nope'"), "{wrong}");
    let wrong = c.call_err("import_spreadsheet", json!({ "path": csv.to_str().unwrap(), "columns": { "Step": "title" } }));
    assert!(wrong.contains("not a field"), "{wrong}");

    // A start column the headings don't give away: once chosen, its dates tell the order.
    // Regression (review): the order was guessed before columns were changed.
    let kickoff = dir.path().join("kickoff.csv");
    std::fs::write(&kickoff, "Task,Kick-off\nA,25/10/2026\n").unwrap();
    c.call("import_spreadsheet", json!({ "path": kickoff.to_str().unwrap(), "columns": { "Kick-off": "start" } }));
    assert_eq!(task(&c.call("list_tasks", json!({})), "A")["start"], "2026-10-26 08:00", "25 October 2026 is a Sunday");
}

/// Regression: ids above 2^32 were cut to 32 bits, so entry 4294967297 deleted entry 1 (and the
/// same for assignments and external tasks).
#[test]
fn oversized_ids_are_refused_not_truncated() {
    let c = Client::new();
    c.call("new_project", json!({ "name": "Ids", "start": "2026-10-19" }));
    c.call("create_task", json!({ "name": "A", "duration": "2d" }));
    c.call("create_resource", json!({ "name": "Ana" }));
    c.call("assign_resource", json!({ "task": "A", "resource": "Ana" }));
    let logged = c.call("log_time", json!({ "task": "A", "resource": "Ana", "date": "2026-10-19", "hours": 2 }));
    let entry = logged["entry"]["id"].as_u64().or_else(|| logged["id"].as_u64()).unwrap_or(1);
    let wrapped = (1u64 << 32) + entry;
    let e = c.call_err("delete_time_entry", json!({ "entry": wrapped }));
    assert!(e.contains("too large"), "{e}");
    assert_eq!(c.call("list_time_entries", json!({}))["entries"].as_array().map(Vec::len), Some(1), "entry 1 is still there");
    let e = c.call_err("unassign_resource", json!({ "assignment": (1u64 << 32) + 1 }));
    assert!(e.contains("too large"), "{e}");
    let e = c.call_err("delete_time_entry", json!({ "entry": 1e300 }));
    assert!(e.contains("too large"), "{e}");
}

/// Regression: `hours_per_point` accepted "NaN" and values so small they stored 0 minutes.
#[test]
fn hours_per_point_must_be_a_real_amount_of_time() {
    let c = Client::new();
    c.call("new_project", json!({ "name": "Points", "start": "2026-10-19" }));
    for bad in [json!("NaN"), json!("inf"), json!(0.0001), json!(-1), json!(0), json!(1e12)] {
        let e = c.call_err("update_project", json!({ "hours_per_point": bad }));
        assert!(e.contains("hours_per_point"), "{bad}: {e}");
    }
    c.call("update_project", json!({ "hours_per_point": 2.5 }));
    let ws = c.server.workspace().lock().unwrap();
    assert_eq!(ws.active_doc().unwrap().project.settings.minutes_per_point, 150);
}

#[test]
fn a_plan_opened_from_a_server_through_the_tools() {
    use plancraft_core::workspace::Workspace;
    let ws = Workspace::default().shared();
    let mut plan = plancraft_core::model::Project::new("Shared", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let a = plan.add_task("A", None);
    plancraft_core::schedule::recalculate(&mut plan);
    ws.lock().unwrap().add_shared(plan, "Shared.plancraft");
    let c = Client::over(std::sync::Arc::clone(&ws));

    // The server saves it: Save is refused, a path writes a copy, reloading is refused.
    let e = c.call_err("save_project", json!({}));
    assert!(e.contains("server"), "{e}");
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("mine.plancraft");
    let saved = c.call("save_project", json!({ "path": copy.to_str().unwrap() }));
    assert_eq!(saved["copy"], true);
    assert!(plancraft_core::io::load(&copy).is_ok());
    assert!(c.call_err("reload_project", json!({})).contains("server"));

    // An undo someone else's change since would undo is refused, and the step leaves the list.
    c.call("update_task", json!({ "task": a.0, "name": "Mine" }));
    {
        let mut w = ws.lock().unwrap();
        let doc = &mut w.docs[0];
        let _ = doc.take_unsent();
        let mut theirs = doc.project.clone();
        theirs.tasks[0].name = "Hers".into();
        doc.apply_remote(theirs);
    }
    let before = c.changes.load(Ordering::SeqCst);
    let why = c.call_err("undo", json!({}));
    assert!(why.contains("Cannot undo") && why.contains("since"), "{why}");
    assert!(c.changes.load(Ordering::SeqCst) > before, "the app hears that the undo list changed");
    assert_eq!(c.call("get_task", json!({ "task": a.0 }))["name"], "Hers");
    assert!(c.call_err("undo", json!({})).contains("nothing to undo"));
}

#[test]
fn phases_held_by_dates_get_phase_buffers_over_mcp() {
    // Phase A, then phase B held by a date two days after A's focused finish (Mon 2026-10-26):
    // A's 2-day phase buffer, in whole days, runs past it and is reported.
    let c = Client::new();
    c.call("new_project", json!({ "name": "Phases", "start": "2026-10-19" }));
    c.call("create_task", json!({ "name": "A", "duration": "8d", "focused_duration": "4d", "safe_duration": "8d" }));
    c.call(
        "create_task",
        json!({ "name": "B", "duration": "4d", "focused_duration": "2d", "safe_duration": "4d", "constraint_type": "snet", "constraint_date": "2026-10-26" }),
    );
    let r = c.call("enable_critical_chain", json!({}));
    let phase = r["buffers"].as_array().unwrap().iter().find(|x| x["kind"] == "phase").unwrap().clone();
    assert_eq!((phase["size"].as_str(), phase["protects"]["name"].as_str()), (Some("2 days"), Some("B")), "{r}");
    assert_eq!(r["overlaps"].as_array().unwrap().len(), 1, "{r}");
    assert!(r["warning"].as_str().unwrap().contains("phase buffers"), "{r}");
    assert!(r["dangling"].as_array().unwrap().is_empty(), "{r}");
    // The phase buffer moves nothing: B stays on its date, and the buffer row says it runs late.
    let b = c.call("get_task", json!({ "task": "B" }));
    assert_eq!(b["start"], "2026-10-26 08:00", "{b}");
    let row = c.call("get_task", json!({ "task": phase["id"] }));
    assert!(row.to_string().contains("next phase starts"), "{row}");
    // Moving B's date out by a day clears the overlap at once, on the row too.
    c.call("update_task", json!({ "task": "B", "constraint_type": "snet", "constraint_date": "2026-10-27" }));
    let now = c.call("get_critical_chain", json!({}));
    assert!(now["overlaps"].as_array().unwrap().is_empty(), "{now}");
    assert_eq!(c.call("get_task", json!({ "task": "B" }))["start"], "2026-10-27 08:00");
    let row = c.call("get_task", json!({ "task": phase["id"] }));
    assert!(!row.to_string().contains("next phase starts"), "{row}");
}

#[test]
fn agents_plan_in_critical_chain_mode() {
    let c = Client::new();
    c.call("new_project", json!({ "name": "Chain", "start": "2026-10-19" }));
    let a = c.call("create_task", json!({ "name": "A", "duration": "8d" }))["id"].clone();
    let b = c.call("create_task", json!({ "name": "B", "duration": "10d", "predecessors": [a] }))["id"].clone();
    // Estimates as task fields, or in a batch.
    let cc = c.call("create_task", json!({ "name": "C", "duration": "4d", "focused_duration": "2d", "safe_duration": "4d" }));
    assert_eq!((cc["focused_duration"].as_str(), cc["safe_duration"].as_str()), (Some("2 days"), Some("4 days")), "{cc}");
    let cc = cc["id"].clone();
    let d = c.call("create_task", json!({ "name": "D", "duration": "6d", "predecessors": [b, cc] }))["id"].clone();
    let m = c.call("create_task", json!({ "name": "Finish", "duration": 0, "predecessors": [d] }))["id"].clone();
    let r = c.call(
        "set_chain_estimates",
        json!({ "estimates": [{ "task": a, "focused": "4d", "safe": "8d" }, { "task": "B", "focused": "6d", "safe": "10d" }, { "task": d, "focused": "3d", "safe": "6d" }] }),
    );
    assert_eq!(r["tasks"].as_array().unwrap().len(), 3, "{r}");
    assert_eq!(r["critical_chain_on"], false);
    let e = c.call_err("set_chain_estimates", json!({ "estimates": [{ "task": a, "safe": "1d" }] }));
    assert!(e.contains("shorter"), "{e}");
    assert_eq!(c.call("get_critical_chain", json!({}))["enabled"], false);

    // On: the worked example's project and feeding buffers and its two finish dates.
    let r = c.call("enable_critical_chain", json!({}));
    let names: Vec<&str> = r["critical_chain"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["A", "B", "D", "Finish"], "{r}");
    assert_eq!(r["buffers"].as_array().unwrap().len(), 2, "{r}");
    assert_eq!((r["focused_finish"].as_str(), r["committed_finish"].as_str()), (Some("2026-11-04 17:00"), Some("2026-11-12 17:00")), "{r}");
    let project = r["buffers"].as_array().unwrap().iter().find(|x| x["kind"] == "project").unwrap().clone();
    assert_eq!((project["size"].as_str(), project["protects"]["id"].clone()), (Some("6 days"), m.clone()), "{project}");
    let row = c.call("get_task", json!({ "task": project["id"] }));
    assert_eq!(row["buffer"]["kind"], "project", "{row}");
    let task_a = c.call("get_task", json!({ "task": a }));
    assert_eq!((task_a["duration"].as_str(), task_a["focused_duration"].as_str()), (Some("4 days"), Some("4 days")), "{task_a}");

    // Finish date odds: reproducible, and the committed finish is the likely one.
    let odds = c.call("simulate_finish", json!({ "runs": 500, "dates": ["2026-11-20"] }));
    assert_eq!(odds, c.call("simulate_finish", json!({ "runs": 500, "dates": ["2026-11-20"] })), "the same seed, the same numbers");
    assert_eq!((odds["runs"].as_u64(), odds["tasks_with_range"].as_u64()), (Some(500), Some(4)), "{odds}");
    let chance =
        |what: &str| odds["chances"].as_array().unwrap().iter().find(|x| x["what"] == what).unwrap()["chance_percent"].as_f64().unwrap();
    assert!(chance("committed_finish") > 70.0 && chance("focused_finish") < chance("committed_finish"), "{odds}");
    assert!(odds["p50"].is_string() && odds["p90"].is_string() && odds["dates"][0]["chance_percent"].is_number(), "{odds}");
    assert!(!odds["most_often_setting_the_finish"].as_array().unwrap().is_empty());
    assert!(c.call_err("simulate_finish", json!({ "runs": 0 })).contains("between"));

    // Tracking: A runs two days long; the project buffer gives them up and the date holds.
    c.call("update_task", json!({ "task": a, "actual_duration": "6d" }));
    let s = c.call("update_buffer_status", json!({ "date": "2026-10-27" }));
    let pb = s["buffers"].as_array().unwrap().iter().find(|x| x["kind"] == "project").unwrap().clone();
    assert_eq!((pb["consumed"].as_str(), pb["zone"].as_str()), (Some("2 days"), Some("green")), "{s}");
    assert_eq!(s["committed_finish"], "2026-11-12 17:00", "{s}");
    let status = c.call("get_critical_chain", json!({ "history": true }));
    assert_eq!(status["status_updates"], 1, "{status}");
    assert_eq!(status["history"].as_array().unwrap().len(), 2, "a trail per buffer: {status}");
    assert_eq!(status["buffer_status"].as_array().unwrap().len(), 2);

    // Off, and back with undo.
    let off = c.call("disable_critical_chain", json!({}));
    assert_eq!(off["was_on"], true);
    assert_eq!(c.call("get_critical_chain", json!({}))["enabled"], false);
    assert!(c.call_err("update_buffer_status", json!({})).contains("off"));
    c.call("undo", json!({}));
    assert_eq!(c.call("get_critical_chain", json!({}))["enabled"], true);
    // Settings change on a second run; filling in estimates counts what it filled.
    let r = c.call("enable_critical_chain", json!({ "method": "root_square_error", "milestone_buffers": true, "min_buffer": "2d" }));
    assert_eq!(
        (r["settings"]["method"].as_str(), r["settings"]["min_buffer"].as_str()),
        (Some("root_square_error"), Some("2 days")),
        "{r}"
    );
    assert!(c.call_err("enable_critical_chain", json!({ "method": "guess" })).contains("method"));
    assert_eq!(c.call("fill_chain_estimates", json!({}))["filled"], 0, "every task that takes estimates has them");

    // null clears an estimate (in a batch and on a task); a misspelt key is refused.
    let r = c.call("set_chain_estimates", json!({ "estimates": [{ "task": cc, "focused": null }] }));
    assert!(r["tasks"][0]["focused"].is_null() && r["tasks"][0]["safe"] == "4 days", "{r}");
    let t = c.call("update_task", json!({ "task": cc, "safe_duration": null }));
    assert!(t["safe_duration"].is_null() && t["focused_duration"].is_null(), "{t}");
    let e = c.call_err("set_chain_estimates", json!({ "estimates": [{ "task": cc, "focus": "1d" }] }));
    assert!(e.contains("focus"), "{e}");
    // A milestone has no estimates; a zero or negative one is refused.
    let e = c.call_err("set_chain_estimates", json!({ "estimates": [{ "task": m, "focused": "1d", "safe": "2d" }] }));
    assert!(e.contains("milestones"), "{e}");
    let e = c.call_err("set_chain_estimates", json!({ "estimates": [{ "task": cc, "focused": "0d" }] }));
    assert!(e.contains("longer than zero"), "{e}");

    // The Critical Chain report prints as a PDF.
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("chain.pdf");
    let out = c.call("export_pdf", json!({ "path": pdf.to_str().unwrap(), "view": "critical_chain" }));
    assert!(out["pages"].as_u64().unwrap() >= 1, "{out}");
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF-1.7"));
    // Not while the mode is off.
    c.call("disable_critical_chain", json!({}));
    let e = c.call_err("export_pdf", json!({ "path": pdf.to_str().unwrap(), "view": "critical_chain", "overwrite": true }));
    assert!(e.contains("enable_critical_chain"), "{e}");
    c.call("undo", json!({}));

    // Turning it off twice leaves one step to undo.
    c.call("disable_critical_chain", json!({}));
    let steps = c.call("get_history", json!({}))["undo_steps"].as_u64().unwrap();
    let again = c.call("disable_critical_chain", json!({}));
    assert_eq!(again["was_on"], false);
    assert_eq!(c.call("get_history", json!({}))["undo_steps"].as_u64().unwrap(), steps, "no empty step");
}

/// `open_server_plan`: an agent opens a plan from a PlanCraft Server as the account the window
/// is signed in as there. The window (the app) opens it; here the test plays the window, driving
/// the workspace the way `App::start_agent_opens` and `App::poll_agent_opens` do.
#[test]
fn an_agent_opens_a_plan_from_a_server_the_window_is_signed_in_to() {
    let ws = plancraft_core::workspace::Workspace::default().shared();
    {
        // Not signed in to the server: the tool refuses and queues nothing.
        let c = Client::over(std::sync::Arc::clone(&ws));
        let e = c.call_err("open_server_plan", json!({ "server": "office-pc:47340", "plan": "Alpha.plancraft" }));
        assert!(e.contains("not signed in"), "{e}");
        assert!(ws.lock().unwrap().agent_open("office-pc:47340", "Alpha.plancraft").is_none());
    }
    {
        // Junk arguments are refused, not queued.
        let c = Client::over(std::sync::Arc::clone(&ws));
        assert!(c.call_err("open_server_plan", json!({ "server": "office-pc", "plan": "no-extension" })).contains("'plan'"));
        assert!(c.call_err("open_server_plan", json!({ "server": "a b", "plan": "P.plancraft" })).contains("'server'"));
        assert!(c.call_err("open_server_plan", json!({ "server": "", "plan": "P.plancraft" })).contains("'server'"));
    }

    // The window signs in (a plan from that server is open) — as the app keeps the list.
    let plan = {
        let mut plan = plancraft_core::sample::demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap());
        plancraft_core::schedule::recalculate(&mut plan);
        plan
    };
    let handle = {
        let mut w = ws.lock().unwrap();
        let h = w.add_shared_from(plan, "Alpha.plancraft", "office-pc:47340");
        w.set_signed_in([("office-pc:47340".to_string(), "ana".to_string())]);
        h
    };
    let c = Client::over(std::sync::Arc::clone(&ws));

    // A plan already open is answered at once.
    let r = c.call("open_server_plan", json!({ "server": "office-pc", "plan": "Alpha.plancraft" }));
    assert_eq!((r["status"].as_str(), r["document"].as_u64()), (Some("open"), Some(handle)), "{r}");

    // Another plan on the same server is asked for: the tool queues it for the window.
    let r = c.call("open_server_plan", json!({ "server": "office-pc:47340", "plan": "Beta.plancraft" }));
    assert_eq!(r["status"], "opening", "{r}");
    assert_eq!(r["signed_in"][0]["server"], "office-pc:47340");
    {
        // The window takes the request, opens the plan (here: directly), and settles it.
        let mut w = ws.lock().unwrap();
        let taken = w.take_agent_opens();
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].plan, "Beta.plancraft");
        let plan = plancraft_core::sample::demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap());
        let h = w.add_shared_from(plan, "Beta.plancraft", "office-pc:47340");
        w.settle_agent_open("office-pc:47340", "Beta.plancraft", plancraft_core::workspace::OpenStatus::Opened(h));
    }
    // The agent hears how it went, and the plan is there.
    let r = c.call("open_server_plan", json!({ "server": "office-pc:47340", "plan": "Beta.plancraft" }));
    assert_eq!(r["status"], "open", "{r}");
    let docs = c.call("list_documents", json!({}));
    let names: Vec<&str> = docs["documents"].as_array().unwrap().iter().map(|d| d["shared"]["plan"].as_str().unwrap_or_default()).collect();
    assert!(names.contains(&"Beta.plancraft"), "{docs}");
    // list_documents says a shared plan is shared, with its server.
    let shared = docs["documents"].as_array().unwrap().iter().find(|d| d["shared"].is_object()).unwrap();
    assert_eq!(shared["shared"]["server"], "office-pc:47340", "{shared}");

    // A refusal the window writes (the plan is not there) reaches the agent once.
    {
        let mut w = ws.lock().unwrap();
        let _ = w.request_agent_open("office-pc:47340", "Gamma.plancraft").unwrap();
    }
    {
        let mut w = ws.lock().unwrap();
        let _ = w.take_agent_opens();
        w.settle_agent_open(
            "office-pc:47340",
            "Gamma.plancraft",
            plancraft_core::workspace::OpenStatus::Refused("no plan named Gamma.plancraft".into()),
        );
    }
    let r = c.call("open_server_plan", json!({ "server": "office-pc:47340", "plan": "Gamma.plancraft" }));
    assert_eq!(r["status"], "refused", "{r}");
    assert!(r["why"].as_str().unwrap().contains("Gamma"), "{r}");
}

/// Issue #84: a task and a resource carry a hyperlink (text and address), the MCP sets and
/// reports them, and an update through either field alone keeps the other.
#[test]
fn hyperlinks_set_and_reported() {
    let c = Client::new();
    c.call("new_project", json!({ "name": "Links", "start": "2026-10-19" }));
    let t = c.call("create_task", json!({ "name": "Write spec", "duration": "2d" }))["id"].as_u64().unwrap();
    let r =
        c.call("create_resource", json!({ "name": "Ana", "hyperlink": "Timesheet", "hyperlink_address": "https://times.example.net/ana" }));
    assert_eq!(r["hyperlink"].clone(), json!("Timesheet"));
    assert_eq!(r["hyperlink_address"].clone(), json!("https://times.example.net/ana"));

    c.call("update_task", json!({ "task": t, "hyperlink": "The spec", "hyperlink_address": "https://example.com/spec" }));
    let row = c.call("get_task", json!({ "task": t }));
    assert_eq!((row["hyperlink"].clone(), row["hyperlink_address"].clone()), (json!("The spec"), json!("https://example.com/spec")));
    // Either field alone keeps the other.
    c.call("update_task", json!({ "task": t, "hyperlink": "Requirements" }));
    let row = c.call("get_task", json!({ "task": t }));
    assert_eq!((row["hyperlink"].clone(), row["hyperlink_address"].clone()), (json!("Requirements"), json!("https://example.com/spec")));
    // An over-long one is refused, not cut.
    let long = "l".repeat(1_001);
    let e = c.call_err("update_task", json!({ "task": t, "hyperlink_address": long }));
    assert!(e.contains("1,000"), "{e}");
    // Undo takes it back (the op path).
    c.call("undo", json!({}));
    let row = c.call("get_task", json!({ "task": t }));
    assert_eq!(row["hyperlink"].clone(), json!("The spec"), "undo restored the hyperlink");
}
