#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Fuzz-ish sweeps: no message and no tool argument may crash the server, leave it unable to
//! answer, or even panic inside a guard.
//!
//! The server and the core turn panics into errors (a last resort), so a panic would not show up
//! as a failure by itself. A panic hook counts panics on the test's own thread; any count above
//! zero fails the test with the tool and arguments that caused it.

use std::cell::Cell;
use std::sync::Once;

use plancraft_core::sample::demo_project;
use plancraft_core::workspace::Workspace;
use plancraft_mcp::{McpServer, ServerOptions};
use proptest::prelude::*;
use serde_json::{Map, Value, json};

thread_local! {
    static PANICS: Cell<usize> = const { Cell::new(0) };
}

/// Counts panics per thread (and keeps the default report on stderr).
fn count_panics() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            PANICS.with(|p| p.set(p.get() + 1));
            default(info);
        }));
    });
}

fn panics() -> usize {
    PANICS.with(Cell::get)
}

/// A server with the demo project open and file access off (junk must not write files).
fn server() -> McpServer {
    count_panics();
    let mut ws = Workspace::default();
    ws.add(demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap()), None);
    McpServer::with_options(ws.shared(), ServerOptions { allow_file_access: false, ..ServerOptions::default() })
}

fn still_alive(s: &McpServer) {
    let r = s.handle_text(r#"{"jsonrpc":"2.0","id":"alive","method":"ping"}"#).unwrap();
    assert_eq!(r["result"], json!({}));
}

/// Values that have broken parsers before, or plausibly could.
fn junk_values() -> Vec<Value> {
    vec![
        Value::Null,
        json!(true),
        json!(0),
        json!(-1),
        json!(1),
        json!(i64::MAX),
        json!(i64::MIN),
        json!(u64::MAX),
        json!(1e308),
        json!(-1e308),
        json!(0.5),
        json!(""),
        json!(" "),
        json!("ééé"),
        json!("#ééé"),
        json!("#aébé"),
        json!("aébé"),
        json!("#zzzzzz"),
        json!("3aé"),
        json!("1FSé"),
        json!("999999999999999999999d"),
        json!("-5d"),
        json!("1e400h"),
        json!("NaN"),
        json!("inf"),
        json!("+262143-12-31"),
        json!("-262143-01-01"),
        json!("9999-99-99 99:99"),
        json!("24:00-23:00"),
        json!("#0"),
        json!("#99999999999"),
        json!("x".repeat(20_000)),
        json!("🙂".repeat(100)),
        json!([]),
        json!([1, "2", null, [3]]),
        json!(["ééé", -1, 1e308]),
        json!({}),
        json!({ "name": "ééé", "children": [{ "name": "x", "duration": "1e9d" }] }),
    ]
}

fn call(s: &McpServer, tool: &str, args: Value) -> Value {
    let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } });
    s.handle_text(&line.to_string()).unwrap()
}

/// A valid value for a commonly required argument, so the junk under test reaches the handler.
fn plausible(name: &str) -> Option<Value> {
    Some(match name {
        "task" | "predecessor" | "milestone" => json!(3),
        "successor" => json!(6),
        "tasks" | "members" => json!([3, 4]),
        "resource" | "assignment" | "entry" | "calendar" => json!(1),
        "resources" => json!([1]),
        "name" => json!("Junk test"),
        "start" | "date" | "from" => json!("2026-10-20"),
        "to" | "finish" => json!("2026-12-20"),
        "units" => json!("50%"),
        "work" | "hours" | "minutes" | "duration" => json!("2h"),
        _ => return None,
    })
}

/// `open_server_plan` with junk, on a server with file access on (the sweep above runs with it
/// off, so junk never reached the tool) and a window signed in to a server: every value in each
/// argument, beside a plausible one in the other. It never writes a file; it may only refuse or
/// queue a request, and the queue stays bounded.
#[test]
fn open_server_plan_with_junk() {
    count_panics();
    let mut ws = Workspace::default();
    ws.add(demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap()), None);
    ws.set_signed_in([("office-pc:47340".to_string(), "ana".to_string())]);
    let shared = ws.shared();
    let s = McpServer::with_options(std::sync::Arc::clone(&shared), ServerOptions::default());
    let mut junk = junk_values();
    junk.extend([
        json!("office-pc"),
        json!("OFFICE-PC:47340"),
        json!("Plan.plancraft"),
        json!("../Plan.plancraft"),
        json!(".plancraft"),
        json!("a/b.plancraft"),
        json!("C:\\x.plancraft"),
        json!("x".repeat(400) + ".plancraft"),
        json!("office-pc\u{0}"),
        json!("\u{202e}Plan.plancraft"),
    ]);
    for v in &junk {
        for args in [
            json!({ "server": v, "plan": "Plan.plancraft" }),
            json!({ "server": "office-pc", "plan": v }),
            json!({ "server": v, "plan": v }),
        ] {
            let before = panics();
            let r = call(&s, "open_server_plan", args.clone());
            assert_eq!(panics(), before, "open_server_plan panicked on {args}");
            assert!(r.get("result").is_some() || r.get("error").is_some(), "{r}");
        }
    }
    // Whatever was queued stays within the bound, and every request is a valid one.
    let queued = shared.lock().unwrap().take_agent_opens();
    assert!(queued.len() <= 16, "{} requests queued", queued.len());
    for q in &queued {
        assert!(q.plan.to_ascii_lowercase().ends_with(".plancraft") && !q.plan.contains(['/', '\\', ':']), "{q:?}");
        assert!(q.server.eq_ignore_ascii_case("office-pc") || q.server.eq_ignore_ascii_case("office-pc:47340"), "{q:?}");
    }
    still_alive(&s);
}

/// Every tool, every argument, every junk value; the other required arguments get plausible
/// values (one pass) or junk too (a second pass).
#[test]
fn every_tool_argument_with_junk() {
    let tools = plancraft_mcp::tools::all_tools();
    assert!(tools.len() > 60);
    let junk = junk_values();
    let mut calls = 0;
    for tool in &tools {
        // A fresh server per tool keeps one destructive tool from starving the next of data.
        let s = server();
        let props: Vec<String> =
            tool.input_schema.get("properties").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        let required: Vec<String> = tool
            .input_schema
            .get("required")
            .and_then(Value::as_array)
            .map(|r| r.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        for prop in &props {
            for (k, value) in junk.iter().enumerate().flat_map(|kv| [(kv, true), (kv, false)]).map(|((k, v), good)| ((k, good), v)) {
                let (k, good) = k;
                let mut args = Map::new();
                for r in &required {
                    let fill = if good { plausible(r) } else { None };
                    args.insert(r.clone(), fill.unwrap_or_else(|| junk[(k + 7) % junk.len()].clone()));
                }
                args.insert(prop.clone(), value.clone());
                let before = panics();
                let r = call(&s, tool.name, Value::Object(args.clone()));
                assert!(
                    panics() == before,
                    "tool '{}' panicked on {}: {}",
                    tool.name,
                    Value::Object(args),
                    r["result"]["content"][0]["text"]
                );
                assert!(r.get("result").is_some() || r.get("error").is_some(), "{r}");
                calls += 1;
            }
        }
        still_alive(&s);
    }
    assert!(calls > 1000, "only {calls} calls");
}

/// `export_pdf` of the Network Diagram, the Task Board and the Critical Chain report (their own
/// layout code; the plan has Critical Chain on): junk in every other argument (Page Setup values,
/// page counts, headers), with a real path in a temporary folder.
#[test]
fn drawing_pdf_export_with_junk() {
    count_panics();
    let dir = tempfile::tempdir().unwrap();
    let tool = plancraft_mcp::tools::all_tools().into_iter().find(|t| t.name == "export_pdf").unwrap();
    let props: Vec<String> =
        tool.input_schema.get("properties").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
    assert!(props.iter().any(|p| p == "view"));
    let mut calls = 0;
    let mut chain = demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    chain.fill_chain_estimates(50);
    chain.enable_critical_chain(Default::default()).unwrap();
    for view in ["network", "board", "critical_chain"] {
        for prop in props.iter().filter(|p| *p != "view" && *p != "path") {
            for (k, value) in junk_values().iter().enumerate() {
                let mut ws = Workspace::default();
                ws.add(chain.clone(), None);
                let s = McpServer::with_options(ws.shared(), ServerOptions { allow_file_access: true, ..ServerOptions::default() });
                let mut args = Map::new();
                args.insert("path".into(), json!(dir.path().join(format!("{view}-{k}.pdf")).to_string_lossy()));
                args.insert("view".into(), json!(view));
                args.insert(prop.clone(), value.clone());
                let before = panics();
                let r = call(&s, "export_pdf", Value::Object(args.clone()));
                assert!(panics() == before, "export_pdf panicked on {}: {}", Value::Object(args), r["result"]["content"][0]["text"]);
                assert!(r.get("result").is_some() || r.get("error").is_some(), "{r}");
                still_alive(&s);
                calls += 1;
            }
        }
    }
    assert!(calls > 100, "only {calls} calls");
}

/// The tools that read or write files, with file access on and every path inside a temporary
/// folder: junk in any argument (a junk path is turned into a file name in that folder).
#[test]
fn file_tools_with_junk_in_a_temporary_folder() {
    count_panics();
    let dir = tempfile::tempdir().unwrap();
    let plan = dir.path().join("plan.plancraft");
    let xml = dir.path().join("plan.xml");
    plancraft_core::io::save(&demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap()), &plan).unwrap();
    plancraft_core::mspdi::save(&demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap()), &xml).unwrap();
    std::fs::write(dir.path().join("build.xml"), "<project name=\"other\"/>").unwrap();
    let csv = dir.path().join("plan.csv");
    let mut demo = demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    plancraft_core::schedule::recalculate(&mut demo);
    std::fs::write(&csv, plancraft_core::tabular::to_csv(&demo)).unwrap();
    let in_dir = |v: &Value| match v.as_str() {
        Some(s) => {
            let name: String = s.chars().take(60).map(|c| if matches!(c, '/' | '\\' | ':' | '\0') { '_' } else { c }).collect();
            json!(dir.path().join(if name.trim().is_empty() { "blank".to_string() } else { name }).to_string_lossy())
        }
        None => v.clone(),
    };
    let paths = [
        plan.clone(),
        xml.clone(),
        dir.path().join("build.xml"),
        dir.path().join("new.xml"),
        dir.path().join("new"),
        csv.clone(),
        dir.path().join("new.csv"),
    ];
    let tools = plancraft_mcp::tools::all_tools();
    let mut calls = 0;
    for name in [
        "open_project",
        "save_project",
        "new_project",
        "export_pdf",
        "export_mspdi",
        "import_spreadsheet",
        "export_csv",
        "mspdi_changes",
        "update_from_mspdi",
        "save_back_mspdi",
    ] {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        let props: Vec<String> =
            tool.input_schema.get("properties").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        for prop in &props {
            for (k, value) in junk_values().iter().enumerate() {
                // The Project XML tools with a plan imported from the file (linked to it, and
                // changed, so Save Back has something to write) and with one that is not.
                let linked_runs: &[bool] = if name.contains("mspdi") { &[true, false] } else { &[false] };
                for linked in linked_runs {
                    let mut ws = Workspace::default();
                    if *linked {
                        if ws.open(&xml).is_err() {
                            continue;
                        }
                        if let Some(doc) = ws.active_doc_mut()
                            && let Some(t) = doc.project.tasks.first().map(|t| t.id)
                        {
                            let _ = doc.edit("Junk", |p| p.set_duration(t, 4 * 480, false));
                        }
                    } else {
                        ws.add(demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap()), None);
                    }
                    let s = McpServer::with_options(ws.shared(), ServerOptions { allow_file_access: true, ..ServerOptions::default() });
                    let mut args = Map::new();
                    args.insert("path".into(), json!(paths[k % paths.len()].to_string_lossy()));
                    if name == "new_project" {
                        args.insert("name".into(), json!("Junk"));
                    }
                    args.insert(prop.clone(), if prop == "path" { in_dir(value) } else { value.clone() });
                    let before = panics();
                    let r = call(&s, name, Value::Object(args.clone()));
                    assert!(panics() == before, "tool '{name}' panicked on {}: {}", Value::Object(args), r["result"]["content"][0]["text"]);
                    assert!(r.get("result").is_some() || r.get("error").is_some(), "{r}");
                    still_alive(&s);
                    calls += 1;
                }
            }
        }
    }
    assert!(calls > 100, "only {calls} calls");
    // Nothing escaped the folder, and the other program's .xml file was never replaced.
    assert_eq!(std::fs::read_to_string(dir.path().join("build.xml")).unwrap(), "<project name=\"other\"/>");
}

/// reload_project when the document's file was replaced by something hostile (garbage, an
/// empty file, deep nesting, a file past the size limit, a folder, a project of another id with
/// junk values), with junk arguments too: an error or a clamped plan, never a panic.
#[test]
fn reload_project_with_hostile_files() {
    count_panics();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plan.plancraft");
    let demo = || demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let mut mutated: Value = serde_json::from_str(&plancraft_core::io::to_json(&demo()).unwrap()).unwrap();
    mutated["tasks"][0]["duration"] = json!(i64::MAX);
    mutated["tasks"][1]["start"] = json!("+262143-12-31T23:59:59");
    type Spoil = Box<dyn Fn(&std::path::Path)>;
    let hostile: Vec<Spoil> = vec![
        Box::new(|p| std::fs::write(p, b"\xff\xfe\x00garbage").unwrap()),
        Box::new(|p| std::fs::write(p, b"").unwrap()),
        Box::new(|p| std::fs::write(p, format!("{{\"format\":\"plancraft\",\"tasks\":{}", "[".repeat(100_000))).unwrap()),
        Box::new(|p| {
            let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
            f.set_len(plancraft_core::limits::MAX_FILE_BYTES + 1).unwrap();
        }),
        Box::new(|p| {
            std::fs::remove_file(p).unwrap();
            std::fs::create_dir(p).unwrap();
        }),
        Box::new(move |p| std::fs::write(p, mutated.to_string()).unwrap()),
    ];
    let mut calls = 0;
    for (k, spoil) in hostile.iter().enumerate() {
        for value in junk_values().iter().take(12).chain([&json!(true)]) {
            if path.is_dir() {
                std::fs::remove_dir(&path).unwrap();
            }
            plancraft_core::io::save(&demo(), &path).unwrap();
            let mut ws = Workspace::default();
            ws.open(&path).unwrap();
            let s = McpServer::with_options(ws.shared(), ServerOptions { allow_file_access: false, ..ServerOptions::default() });
            spoil(&path);
            let before = panics();
            let r = call(&s, "reload_project", json!({ "discard_changes": value }));
            assert!(panics() == before, "reload_project panicked on hostile file {k}: {}", r["result"]["content"][0]["text"]);
            let _ = call(&s, "list_documents", json!({}));
            still_alive(&s);
            calls += 1;
        }
    }
    assert!(calls >= 60, "only {calls} calls");
}

/// import_spreadsheet with junk as a column heading, as a field, as a sheet and as a date order.
#[test]
fn spreadsheet_import_with_junk_columns() {
    count_panics();
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("plan.csv");
    std::fs::write(&csv, "Task,Duration,Start,Predecessors\nA,2d,2026-10-19,\nB,3d,,1\n").unwrap();
    let mut calls = 0;
    for value in junk_values() {
        let key = value.as_str().map_or_else(|| value.to_string(), str::to_string);
        for args in [
            json!({ "path": csv.to_string_lossy(), "columns": { "Task": value.clone() } }),
            json!({ "path": csv.to_string_lossy(), "columns": { key.clone(): "name" } }),
            json!({ "path": csv.to_string_lossy(), "columns": { "Duration": value.clone(), "Start": "name" }, "preview": true }),
            json!({ "path": csv.to_string_lossy(), "sheet": value.clone(), "date_order": value.clone(), "name": value.clone() }),
        ] {
            let s = McpServer::with_options(
                Workspace::default().shared(),
                ServerOptions { allow_file_access: true, ..ServerOptions::default() },
            );
            let before = panics();
            let r = call(&s, "import_spreadsheet", args.clone());
            assert!(panics() == before, "import_spreadsheet panicked on {args}: {}", r["result"]["content"][0]["text"]);
            assert!(r.get("result").is_some() || r.get("error").is_some(), "{r}");
            still_alive(&s);
            calls += 1;
        }
    }
    assert!(calls > 40, "only {calls} calls");
}

fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>().prop_filter("finite", |f| f.is_finite()).prop_map(Value::from),
        "[a-z#0-9 .:/{}\\-é%?]{0,12}".prop_map(Value::from),
        prop::sample::select(junk_values()),
    ];
    leaf.prop_recursive(3, 24, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(Value::Array),
            prop::collection::btree_map("[a-z_]{1,10}", inner, 0..5).prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

fn tool_names() -> Vec<&'static str> {
    plancraft_mcp::tools::all_tools().iter().map(|t| t.name).collect()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: cases(256), ..ProptestConfig::default() })]

    #[test]
    fn arbitrary_text_lines(line in "\\PC{0,200}") {
        let s = server();
        let before = panics();
        let _ = s.handle_text(&line);
        prop_assert_eq!(panics(), before);
        still_alive(&s);
    }

    #[test]
    fn arbitrary_json_messages(v in arb_json(), method in prop::sample::select(vec![
        "initialize", "tools/call", "tools/list", "resources/list", "resources/read", "resources/templates/list",
        "prompts/list", "prompts/get", "completion/complete", "logging/setLevel", "ping", "x",
    ])) {
        let s = server();
        let before = panics();
        let _ = s.handle_message(v.clone());
        let _ = s.handle_message(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": v }));
        let _ = s.handle_message(json!([{ "jsonrpc": "2.0", "id": 2, "method": method, "params": v }, v]));
        prop_assert_eq!(panics(), before);
        still_alive(&s);
    }

    /// Random argument objects built from each tool's own argument names.
    #[test]
    fn arbitrary_tool_arguments(tool in prop::sample::select(tool_names()), values in prop::collection::vec(arb_json(), 0..6)) {
        let s = server();
        let tools = plancraft_mcp::tools::all_tools();
        let def = tools.iter().find(|t| t.name == tool).unwrap();
        let props: Vec<String> =
            def.input_schema.get("properties").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        let mut args = Map::new();
        for (i, v) in values.into_iter().enumerate() {
            if let Some(name) = props.get(i * 7 % props.len().max(1)) {
                args.insert(name.clone(), v);
            }
        }
        let before = panics();
        let r = call(&s, tool, Value::Object(args.clone()));
        prop_assert_eq!(panics(), before, "{} panicked on {}", tool, Value::Object(args));
        prop_assert!(r.get("result").is_some() || r.get("error").is_some());
        if let Some(res) = r.get("result") {
            prop_assert!(res["content"].is_array());
        }
        still_alive(&s);
    }
}

#[test]
fn huge_and_deep_inputs() {
    let s = server();
    let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
    assert!(s.handle_text(&deep).is_some());
    let long = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{}"}}"#, "x".repeat(1_000_000));
    assert!(s.handle_text(&long).is_some());
    let many: Vec<Value> = (0..2_000).map(|i| json!({ "name": format!("T{i}"), "duration": "1d" })).collect();
    let r = call(&s, "create_tasks", json!({ "tasks": many }));
    assert!(r.get("result").is_some());
    still_alive(&s);
}

/// The number of random cases: `default`, or `PROPTEST_CASES` when set (to search harder locally).
fn cases(default: u32) -> u32 {
    std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}
