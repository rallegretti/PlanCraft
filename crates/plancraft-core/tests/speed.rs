#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Speed gate: the scheduler must stay fast enough to recalculate on every keystroke.
//!
//! A 200-task project (summaries, a web of links of every type, lags, constraints, assignments
//! with resource calendars) must recalculate in under 10 ms.
//!
//! These tests time themselves, so they only run in release builds (`cargo xtask ci` runs
//! `cargo test --release --test speed`), one at a time. In a debug build they are ignored: there
//! they measured the debug code generation and the build machine (leveling took 11 s here and
//! 29 s on an older Windows PC against a 30 s bound), not the code. Their debug bounds are kept
//! for running them by hand with `--ignored`.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use plancraft_core::dates::prelude::*;
use plancraft_core::prelude::*;

/// The tests here time themselves, so they run one at a time: run side by side (the test
/// runner's default) they measure how many cores the machine has, not the code. Leveling 1,000
/// tasks took 1.2 s alone on a Mac with two performance cores and 2.2 s next to the others.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn timed() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

fn project(tasks: usize) -> Project {
    let mut p = Project::new("Speed", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let people: Vec<ResourceId> = (0..12).map(|i| p.add_resource(format!("Person {i}"))).collect();
    let mut ids = Vec::new();
    for i in 0..tasks {
        if i % 20 == 0 {
            let s = p.add_task(format!("Phase {}", i / 20), None);
            p.task_mut(s).unwrap().outline_level = 1;
            continue;
        }
        let id = p.add_task(format!("Task {i}"), None);
        p.task_mut(id).unwrap().outline_level = 2;
        p.set_duration(id, ((i % 7) as i64 + 1) * 240, false).unwrap();
        p.assign(id, people[i % people.len()], Some(if i % 3 == 0 { 0.5 } else { 1.0 }), None).unwrap();
        ids.push(id);
    }
    // Links: a chain plus cross links of every type with lags and leads.
    for (k, w) in ids.windows(2).enumerate() {
        let kind = LinkType::ALL[k % 4];
        let lag = match k % 5 {
            0 => Lag::Working(120),
            1 => Lag::Working(-60),
            2 => Lag::Percent(25),
            _ => Lag::None,
        };
        let _ = p.link(w[0].into(), w[1], kind, lag);
        if k >= 7 && k % 3 == 0 {
            let _ = p.link(ids[k - 7].into(), w[1], LinkType::FS, Lag::None);
        }
    }
    p
}

#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn recalculating_200_tasks_takes_under_10ms() {
    let _serial = timed();
    let mut p = project(200);
    assert_eq!(p.tasks.len(), 200);
    recalculate(&mut p);
    assert!(p.sched.warnings.iter().all(|w| !w.contains("Circular")), "{:?}", p.sched.warnings);
    let best = (0..7)
        .map(|_| {
            let t = Instant::now();
            recalculate(&mut p);
            t.elapsed()
        })
        .min()
        .unwrap();
    let limit = if cfg!(debug_assertions) { Duration::from_millis(30) } else { Duration::from_millis(10) };
    eprintln!("recalculate(200 tasks): best of 7 = {best:?} (limit {limit:?})");
    assert!(best < limit, "recalculating 200 tasks took {best:?}; the limit is {limit:?}");
}

/// Best of `runs` timings of `f`.
fn best_of(runs: usize, mut f: impl FnMut()) -> Duration {
    (0..runs)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .min()
        .unwrap()
}

fn flat_tasks(p: &mut Project, n: usize) -> Vec<TaskId> {
    (0..n)
        .map(|i| {
            let id = p.add_task(format!("Task {i}"), None);
            p.set_duration(id, 480, false).unwrap();
            id
        })
        .collect()
}

/// Regression: the cycle check behind every new link rescanned all tasks for every task it
/// visited, so linking 2,000 tasks into a chain (in reverse order) took about 28 s.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn linking_a_2000_task_chain_is_fast() {
    let _serial = timed();
    let mut p = Project::new("Chain", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 2000);
    let t = Instant::now();
    for w in ids.windows(2).rev() {
        p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
    }
    let took = t.elapsed();
    // A cycle is still refused.
    assert!(matches!(p.link(ids[1999].into(), ids[0], LinkType::FS, Lag::None), Err(PlanError::CircularDependency)));
    let limit = if cfg!(debug_assertions) { Duration::from_secs(20) } else { Duration::from_secs(1) };
    eprintln!("linking 2,000 tasks: {took:?} (limit {limit:?})");
    assert!(took < limit, "linking 2,000 tasks took {took:?}; the limit is {limit:?}");
}

/// Regression (issue 65): Select All, then Link, on a long plan of phases. Each link gathered the
/// whole outline and every link again to check for a loop, so 20,000 rows took about 15 s.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn linking_every_row_of_a_long_plan_is_fast() {
    let _serial = timed();
    const N: usize = 20_000;
    let mut p = Project::new("Phases", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, N);
    // A phase every 20 rows: its first row becomes a summary of the next 19.
    for (i, id) in ids.iter().enumerate() {
        if i % 20 != 0 {
            p.task_mut(*id).unwrap().outline_level = 2;
        }
    }
    let t = Instant::now();
    let left_out = p.link_chain(&ids).unwrap();
    let took = t.elapsed();
    assert_eq!(left_out.len(), N / 20, "every phase is left out");
    let limit = if cfg!(debug_assertions) { Duration::from_secs(20) } else { Duration::from_millis(500) };
    eprintln!("linking all {N} rows: {took:?} (limit {limit:?})");
    assert!(took < limit, "linking {N} rows took {took:?}; the limit is {limit:?}");
}

/// Regression: working time between two dates was counted one day at a time, so one date far in
/// the future (a typo such as 2062, or the 2299 limit) made every recalculation take seconds.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn a_far_future_date_keeps_recalculation_fast() {
    let _serial = timed();
    let mut p = Project::new("Far", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 2000);
    let far = plancraft_core::dates::ymd(2299, 6, 1).unwrap().and_hms_opt(8, 0, 0).unwrap();
    p.task_mut(ids[0]).unwrap().constraint = Constraint { kind: ConstraintKind::Mso, date: Some(far) };
    recalculate(&mut p);
    let best = best_of(3, || {
        recalculate(&mut p);
    });
    let limit = if cfg!(debug_assertions) { Duration::from_secs(3) } else { Duration::from_millis(150) };
    eprintln!("recalculate(2,000 tasks, one in 2299): {best:?} (limit {limit:?})");
    assert!(best < limit, "took {best:?}; the limit is {limit:?}");
}

/// Regression: leveling re-sorted, rebuilt every load and recalculated the whole project for each
/// delayed task (1,000 tasks took about 10 s).
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn leveling_1000_tasks_is_fast() {
    let _serial = timed();
    use plancraft_core::leveling::{LevelingOptions, level_resources};
    let mut p = Project::new("Level", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let people: Vec<ResourceId> = (0..5).map(|i| p.add_resource(format!("Person {i}"))).collect();
    let ids = flat_tasks(&mut p, 1000);
    for (i, id) in ids.iter().enumerate() {
        p.assign(*id, people[i % people.len()], Some(1.0), None).unwrap();
    }
    recalculate(&mut p);
    let t = Instant::now();
    level_resources(&mut p, &LevelingOptions::default());
    let took = t.elapsed();
    assert!(plancraft_core::workload::overallocations(&p).is_empty(), "leveling still resolves every overallocation");
    let limit = if cfg!(debug_assertions) { Duration::from_secs(30) } else { Duration::from_secs(2) };
    eprintln!("leveling 1,000 tasks: {took:?} (limit {limit:?})");
    assert!(took < limit, "leveling 1,000 tasks took {took:?}; the limit is {limit:?}");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn critical_chain_on_1000_tasks_is_fast() {
    let _serial = timed();
    let mut p = project(1000);
    let ids: Vec<TaskId> = p.tasks.iter().filter(|t| t.outline_level == 2).map(|t| t.id).collect();
    for id in &ids {
        let d = p.task(*id).unwrap().duration;
        p.set_chain_estimates(*id, Some(d / 2), Some(d)).unwrap();
    }
    recalculate(&mut p);
    let t = Instant::now();
    let r = p.enable_critical_chain(plancraft_core::ccpm::CcpmSettings::default()).unwrap();
    let on = t.elapsed();
    let t = Instant::now();
    p.disable_critical_chain().unwrap();
    let off = t.elapsed();
    assert!(r.pushed.is_empty(), "buffers pushed the critical chain: {:?}", r.pushed);
    assert!(
        r.critical_chain.len() > 10 && !r.buffers.is_empty(),
        "chain {} buffers {} dangling {}",
        r.critical_chain.len(),
        r.buffers.len(),
        r.dangling.len()
    );
    let limit = if cfg!(debug_assertions) { Duration::from_secs(60) } else { Duration::from_secs(3) };
    eprintln!("Critical Chain on 1,000 tasks: {on:?}, off {off:?}, {} buffers (limit {limit:?})", r.buffers.len());
    assert!(on + off < limit, "Critical Chain on 1,000 tasks took {on:?} + {off:?}; the limit is {limit:?}");
}

/// Monte Carlo finish dates: the default 1,000 runs of a 10,000-task plan, every task with a
/// range, quickly enough to run when asked in the app.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn simulating_10000_linked_tasks_is_fast() {
    let _serial = timed();
    let mut p = Project::new("Odds", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 10_000);
    for (k, w) in ids.windows(2).enumerate() {
        p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
        if k >= 7 && k % 10 == 0 {
            p.link(ids[k - 7].into(), w[1], LinkType::SS, Lag::Working(60)).unwrap();
        }
    }
    for id in &ids {
        let d = p.task(*id).unwrap().duration;
        p.set_chain_estimates(*id, Some(d / 2), Some(d)).unwrap();
    }
    recalculate(&mut p);
    let t = Instant::now();
    let s = plancraft_core::montecarlo::simulate(&p, &Default::default()).unwrap();
    let took = t.elapsed();
    let limit = if cfg!(debug_assertions) { Duration::from_secs(60) } else { Duration::from_secs(2) };
    eprintln!("1,000 runs of 10,000 linked tasks: {took:?} (limit {limit:?})");
    assert_eq!(s.runs, plancraft_core::montecarlo::DEFAULT_RUNS);
    assert!(took < limit, "simulating 10,000 linked tasks took {took:?}; the limit is {limit:?}");
}

/// Regression: turning Critical Chain on checked every step of a long chain for loops by walking
/// the whole plan (5.7 s for 10,000 linked tasks).
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn critical_chain_on_10000_linked_tasks_is_fast() {
    let _serial = timed();
    let mut p = Project::new("Chain", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 10_000);
    let people: Vec<ResourceId> = (0..3).map(|i| p.add_resource(format!("Person {i}"))).collect();
    // One long chain, and every tenth task also waiting for one seven back.
    for (k, w) in ids.windows(2).enumerate() {
        p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
        if k >= 7 && k % 10 == 0 {
            p.link(ids[k - 7].into(), w[1], LinkType::FS, Lag::None).unwrap();
        }
    }
    for (i, id) in ids.iter().enumerate() {
        let d = p.task(*id).unwrap().duration;
        p.set_chain_estimates(*id, Some(d / 2), Some(d)).unwrap();
        if i % 4 == 0 {
            p.assign(*id, people[i % people.len()], None, None).unwrap();
        }
    }
    recalculate(&mut p);
    let t = Instant::now();
    let r = p.enable_critical_chain(plancraft_core::ccpm::CcpmSettings { level: false, ..Default::default() }).unwrap();
    p.disable_critical_chain().unwrap();
    let took = t.elapsed();
    let limit = if cfg!(debug_assertions) { Duration::from_secs(60) } else { Duration::from_secs(2) };
    eprintln!("Critical Chain on and off, 10,000 linked tasks: {took:?}, chain of {} (limit {limit:?})", r.critical_chain.len());
    assert!(r.critical_chain.len() > 9_000);
    assert!(took < limit, "Critical Chain on 10,000 linked tasks took {took:?}; the limit is {limit:?}");
}

/// Regression: printing looked tasks up by scanning the plan, and every page walked every link,
/// so a 10,000-task plan took tens of seconds to lay out (and froze the Print preview).
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn printing_10000_linked_tasks_is_fast() {
    let _serial = timed();
    use plancraft_core::print::{self, PageSetup};
    let mut p = Project::new("Big print", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 10_000);
    for w in ids.windows(2).step_by(2) {
        p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
    }
    recalculate(&mut p);
    let setup = PageSetup::default();
    let sheet = print::task_sheet(&p, true);
    let t = Instant::now();
    let doc = print::layout(&print::PrintJob {
        project: &p,
        setup: &setup,
        sheet: &sheet,
        chart: Some(print::ChartOptions::default()),
        from: None,
        to: None,
        printed: p.start,
        palette: print::layout::Palette::default(),
    });
    let took = t.elapsed();
    assert!(doc.pages.len() > 100);
    let limit = if cfg!(debug_assertions) { Duration::from_secs(30) } else { Duration::from_secs(2) };
    eprintln!("laying out 10,000 tasks on {} pages: {took:?} (limit {limit:?})", doc.pages.len());
    assert!(took < limit, "laying out 10,000 tasks took {took:?}; the limit is {limit:?}");
}

/// The Network Diagram lays out on every edit, so a 10,000-task plan (phases, chains and cross
/// links) must lay out quickly.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn laying_out_a_10000_task_network_diagram_is_fast() {
    let _serial = timed();
    use plancraft_core::network::{NetworkOptions, boxes_for, layout};
    let mut p = Project::new("Big network", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let mut leaves = Vec::new();
    for i in 0..10_000 {
        let id = p.add_task(format!("Task {i}"), None);
        if i % 25 == 0 {
            p.task_mut(id).unwrap().outline_level = 1; // a phase (new rows copy the level above)
            continue;
        }
        p.task_mut(id).unwrap().outline_level = 2;
        p.set_duration(id, 480, false).unwrap();
        leaves.push(id);
    }
    for (k, w) in leaves.windows(2).enumerate() {
        if k % 7 != 0 {
            p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
        }
        if k >= 30 && k % 11 == 0 {
            p.link(leaves[k - 30].into(), w[1], LinkType::SS, Lag::None).unwrap();
        }
    }
    recalculate(&mut p);
    let shown = vec![true; p.tasks.len()];
    let best = best_of(3, || {
        for opts in [NetworkOptions::default(), NetworkOptions { critical_first: true, ..Default::default() }] {
            let d = layout(&p, &boxes_for(&p, &shown, &Default::default()), opts);
            assert_eq!(d.nodes.len(), 10_000);
            assert_eq!(p.tasks.iter().filter(|t| t.sched.is_summary).count(), 400);
        }
    });
    let limit = if cfg!(debug_assertions) { Duration::from_secs(10) } else { Duration::from_millis(500) };
    eprintln!("laying out 10,000 tasks twice: {best:?} (limit {limit:?})");
    assert!(best < limit, "took {best:?}; the limit is {limit:?}");
}

/// The Network Diagram of a 10,000-task plan prints at actual size (thousands of pages across
/// and down, each looking only at its own boxes) and fitted to one page wide, quickly: the Print
/// preview lays it out again on every setting change.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn printing_a_10000_task_network_diagram_is_fast() {
    let _serial = timed();
    use plancraft_core::network::{NetworkOptions, boxes_for, layout};
    use plancraft_core::print::{self, PageSetup, TimescaleFit};
    let mut p = Project::new("Big network", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 10_000);
    for (k, w) in ids.windows(2).enumerate() {
        if k % 5 != 0 {
            p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
        }
    }
    recalculate(&mut p);
    let shown = vec![true; p.tasks.len()];
    let d = layout(&p, &boxes_for(&p, &shown, &Default::default()), NetworkOptions::default());
    let pal = print::layout::Palette::default();
    let t = Instant::now();
    let mut pages = 0;
    for drawing_fit in [TimescaleFit::AsShown, TimescaleFit::PagesWide(1)] {
        let setup = PageSetup { drawing_fit, print_blank_pages: false, ..Default::default() };
        let (items, width, height) = print::network::items(&p, &d, print::network::NetPrintOptions::default(), &pal);
        let doc = print::layout_canvas(&print::CanvasJob {
            project: &p,
            setup: &setup,
            title: "Network Diagram",
            width,
            height,
            items,
            printed: p.start,
        });
        pages += doc.pages.len();
    }
    let took = t.elapsed();
    assert!(pages > 100);
    let limit = if cfg!(debug_assertions) { Duration::from_secs(30) } else { Duration::from_secs(2) };
    eprintln!("printing a 10,000-task network diagram twice ({pages} pages): {took:?} (limit {limit:?})");
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// Regression: a link line went on every page inside its bounding box, not just the pages it
/// crosses. With 3,000 tasks linked into a 300-task chain (a common shape: many tasks into a few
/// late milestones) the PDF took 20 s, 1.5 GB and 2,000 pages, and blank pages were never skipped.
#[test]
fn printing_a_hub_shaped_network_diagram_is_fast() {
    let _serial = timed();
    use plancraft_core::network::{NetworkOptions, boxes_for, layout};
    use plancraft_core::print::{self, PageSetup, TimescaleFit};
    let mut p = Project::new("Hub", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let chain = flat_tasks(&mut p, 300);
    for w in chain.windows(2) {
        p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
    }
    let spokes = flat_tasks(&mut p, 3000);
    for (i, id) in spokes.iter().enumerate() {
        p.link((*id).into(), chain[299 - (i / 900) % 290], LinkType::FS, Lag::None).unwrap();
    }
    recalculate(&mut p);
    let shown = vec![true; p.tasks.len()];
    let d = layout(&p, &boxes_for(&p, &shown, &Default::default()), NetworkOptions::default());
    let pal = print::layout::Palette::default();
    let t = Instant::now();
    let setup = PageSetup { drawing_fit: TimescaleFit::AsShown, print_blank_pages: false, ..Default::default() };
    let (items, width, height) = print::network::items(&p, &d, print::network::NetPrintOptions::default(), &pal);
    let doc = print::layout_canvas(&print::CanvasJob {
        project: &p,
        setup: &setup,
        title: "Network Diagram",
        width,
        height,
        items,
        printed: p.start,
    });
    let pdf = print::pdf::write(&doc);
    let took = t.elapsed();
    let placed: usize = doc.pages.iter().map(|pg| pg.items.len()).sum();
    eprintln!("hub-shaped network diagram: {} pages, {placed} top-level items, {} KB PDF: {took:?}", doc.pages.len(), pdf.len() / 1024);
    assert!(doc.pages.len() < 1000, "blank pages are skipped: {} pages", doc.pages.len());
    let limit = if cfg!(debug_assertions) { Duration::from_secs(60) } else { Duration::from_secs(6) };
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// Regression: moving cards looked each task up from the start of the list, so moving every card
/// of a 50,000-task plan into Done took 3 s.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn moving_50000_cards_on_the_board_is_fast() {
    let _serial = timed();
    let mut p = Project::new("Board", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 50_000);
    let done = p.find_board_column("Done").unwrap();
    let t = best_of(2, || {
        let mut q = p.clone();
        q.set_board_status(&ids, done).unwrap();
        q.set_show_on_board(&ids, false).unwrap();
        assert!(q.board().iter().all(|(_, rows)| rows.is_empty()));
    });
    assert!(t < Duration::from_millis(500), "moving 50,000 cards took {t:?}");
}

/// Microsoft Project XML import and export of a 10,000-task plan (links, assignments) must not
/// keep someone waiting: the importer streams the file one record at a time.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn importing_and_exporting_10000_tasks_as_mspdi_is_fast() {
    let _serial = timed();
    let mut p = Project::new("Big exchange", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 10_000);
    for w in ids.windows(2).step_by(2) {
        p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
    }
    let people: Vec<ResourceId> = (0..20).map(|i| p.add_resource(format!("Person {i}"))).collect();
    for (i, id) in ids.iter().enumerate() {
        p.assign(*id, people[i % people.len()], None, None).unwrap();
    }
    recalculate(&mut p);
    let t = Instant::now();
    let (xml, _) = plancraft_core::mspdi::to_xml(&p);
    let (mut q, notes) = plancraft_core::mspdi::from_xml(&xml, "x").unwrap();
    recalculate(&mut q);
    let took = t.elapsed();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(q.tasks.len(), 10_000);
    assert_eq!(q.sched.finish, p.sched.finish);
    let limit = if cfg!(debug_assertions) { Duration::from_secs(30) } else { Duration::from_secs(2) };
    eprintln!("MSPDI export + import + recalculation of 10,000 tasks ({} MB): {took:?} (limit {limit:?})", xml.len() / 1_000_000);
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// Update from Project XML on a 10,000-task plan (links, assignments) whose file changed every
/// tenth task, added 500 and removed 500: working out the changes and taking them all in.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn updating_10000_tasks_from_project_xml_is_fast() {
    use plancraft_core::mspdi;
    let _serial = timed();
    let mut p = Project::new("Big exchange", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 10_000);
    for w in ids.windows(2).step_by(2) {
        p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
    }
    let people: Vec<ResourceId> = (0..20).map(|i| p.add_resource(format!("Person {i}"))).collect();
    for (i, id) in ids.iter().enumerate() {
        p.assign(*id, people[i % people.len()], None, None).unwrap();
    }
    let mut here = mspdi::from_xml(&mspdi::to_xml(&p).0, "x").unwrap().0;
    here.project_xml = Some(std::sync::Arc::new(mspdi::update::link_for_import(&here, "/plans/big.xml")));
    let mut file = here.clone();
    for id in ids.iter().step_by(10) {
        file.set_duration(*id, 960, false).unwrap();
    }
    file.delete_tasks(&ids[..500]).unwrap();
    for i in 0..500 {
        file.add_task(format!("New {i}"), Some(i * 10));
    }
    let file = mspdi::from_xml(&mspdi::to_xml(&file).0, "x").unwrap().0;
    let t = Instant::now();
    let u = mspdi::update::prepare(&here, file, "/plans/big.xml", Vec::new(), &[]).unwrap();
    let all = u.changes.iter().map(|c| c.index).collect();
    here.apply_xml_update(&u, &all).unwrap();
    let took = t.elapsed();
    assert_eq!(here.tasks.len(), 10_000);
    let limit = if cfg!(debug_assertions) { Duration::from_secs(60) } else { Duration::from_secs(4) };
    eprintln!("Update from Project XML, 10,000 tasks ({} changes): {took:?} (limit {limit:?})", u.changes.len());
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// Save Back to Project XML on a 10,000-task plan (links, assignments) that changed every
/// tenth task: working out the file to write (merging, reading it back, checking it).
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn saving_10000_tasks_back_to_project_xml_is_fast() {
    use plancraft_core::mspdi;
    let _serial = timed();
    let mut p = Project::new("Big exchange", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, 10_000);
    for w in ids.windows(2).step_by(2) {
        p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
    }
    let people: Vec<ResourceId> = (0..20).map(|i| p.add_resource(format!("Person {i}"))).collect();
    for (i, id) in ids.iter().enumerate() {
        p.assign(*id, people[i % people.len()], None, None).unwrap();
    }
    let xml = mspdi::to_xml(&p).0;
    let mut here = mspdi::from_xml(&xml, "x").unwrap().0;
    here.project_xml = Some(std::sync::Arc::new(mspdi::update::link_for_import(&here, "/plans/big.xml")));
    for id in ids.iter().step_by(10) {
        here.set_duration(*id, 960, false).unwrap();
    }
    recalculate(&mut here);
    let t = Instant::now();
    let sb = mspdi::save_back::prepare(&here, "/plans/big.xml", xml.as_bytes()).unwrap();
    let took = t.elapsed();
    assert!(sb.read_back.is_empty(), "{:?}", sb.read_back);
    let limit = if cfg!(debug_assertions) { Duration::from_secs(90) } else { Duration::from_secs(6) };
    eprintln!("Save Back, 10,000 tasks ({} changes): {took:?} (limit {limit:?})", sb.changes().len());
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// The largest spreadsheet PlanCraft imports: 50,000 rows in an outline, each linked to the one
/// before, with resources and start dates. (Regression: looking each task up by id made this
/// take 9 s; it takes about 0.4 s.)
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn importing_a_50000_row_spreadsheet_is_fast() {
    let _serial = timed();
    let mut csv = String::from("ID,Name,Outline Level,Duration,Start,Predecessors,Resource Names,% Complete\n");
    for i in 1..=50_000usize {
        let level = if i % 10 == 1 { 1 } else { 2 };
        let pred = if i > 1 && level == 2 { (i - 1).to_string() } else { String::new() };
        let start = if i % 100 == 2 { "2026-11-02" } else { "" };
        csv += &format!("{i},Task {i},{level},{}d,{start},{pred},\"Person {}, Person {}\",{}\n", 1 + i % 5, i % 97, i % 89, i % 3 * 25);
    }
    let t = Instant::now();
    let sheets = plancraft_core::tabular::read_bytes(csv.as_bytes(), "csv").unwrap();
    let (_, grid) = &sheets.sheets[0];
    let (p, notes) = plancraft_core::tabular::build(grid, &plancraft_core::tabular::ImportOptions::guess(grid, "Big")).unwrap();
    let took = t.elapsed();
    eprintln!("imported {} tasks, {} resources, {} notes: {took:?}", p.tasks.len(), p.resources.len(), notes.len());
    assert_eq!(p.tasks.len(), 50_000);
    let limit = Duration::from_secs(3);
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// The longest tasks PlanCraft allows (5 years of round-the-clock work, about 21 years on a
/// standard week): placing a task walked its calendar a day at a time, so 2,000 of them took
/// 1.7 s to schedule (and a crafted 50,000-task file 40 s); whole months and years are now
/// stepped over (about 25 ms).
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn scheduling_2000_of_the_longest_tasks_is_fast() {
    let _serial = timed();
    let mut p = Project::new("Long", plancraft_core::dates::ymd(1900, 1, 1).unwrap());
    let mut prev = None;
    for i in 0..2000 {
        let id = p.add_task(format!("T{i}"), None);
        p.set_duration(id, plancraft_core::limits::MAX_MINUTES, false).unwrap();
        // Every tenth task follows the one before, so dates run far into the future too.
        if i % 10 != 0
            && let Some(before) = prev
        {
            p.link(TaskRef::Local(before), id, LinkType::FS, Lag::None).unwrap();
        }
        prev = Some(id);
    }
    let took = best_of(3, || {
        recalculate(&mut p);
    });
    eprintln!("2000 of the longest tasks: {took:?}");
    let limit = Duration::from_millis(500);
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// Long tasks, each with two resources of its own on the Standard calendar. Each task's resources
/// used to give it a calendar (and a month-and-year cache) of its own: 20,000 such tasks took
/// 10 s and 440 MB. Resources on the same calendar without time off now share one.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn scheduling_long_tasks_with_many_resources_is_fast() {
    let _serial = timed();
    let mut p = Project::new("Crowded", plancraft_core::dates::ymd(2026, 1, 5).unwrap());
    for i in 0..5_000 {
        let id = p.add_task(format!("T{i}"), None);
        p.set_duration(id, plancraft_core::limits::MAX_MINUTES, false).unwrap();
        for k in 0..2 {
            let r = p.add_resource(format!("R{i}-{k}"));
            p.assign(id, r, Some(1.0), None).unwrap();
        }
    }
    let took = best_of(3, || {
        recalculate(&mut p);
    });
    eprintln!("5,000 long tasks with 10,000 resources: {took:?}");
    let limit = Duration::from_millis(1500);
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// Shared editing works out a diff on every local edit and the host checks and recalculates
/// every change: on a 2,000-task plan one round (edit, diff, host submit, replica receive) must
/// stay well under the time a keystroke can wait.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn a_shared_edit_on_2000_tasks_is_fast() {
    use plancraft_core::sync::{Host, Outcome, Replica};
    let _serial = timed();
    let mut p = project(2000);
    recalculate(&mut p);
    let mut host = Host::new(p);
    let ids = host.lease().unwrap();
    let mut replica = Replica::new(host.project().clone(), host.version(), ids);
    let target = host.project().tasks[1001].id;
    let mut n = 0;
    let t = best_of(5, || {
        n += 1;
        let mut local = replica.local().clone();
        local.task_mut(target).unwrap().name = format!("Renamed {n}");
        recalculate(&mut local);
        replica.edited(local).unwrap();
        let change = replica.next_change("Rename").unwrap();
        let Outcome::Applied(entry) = host.submit(&change, "Ana") else { panic!("not applied") };
        replica.receive(&entry).unwrap();
    });
    eprintln!("shared edit (2,000 tasks): best of 5 = {t:?}");
    assert!(t < Duration::from_millis(400), "a shared edit on 2,000 tasks took {t:?}");
}

/// Regression: finding the phases held by dates built a fresh calendar for every task and
/// counted the working time from each date to the task's start, so a summary dated long ago
/// over thousands of tasks took 13 s to turn Critical Chain on (and to read it back from
/// Project XML).
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn critical_chain_under_a_summary_dated_long_ago_is_fast() {
    let _serial = timed();
    let mut p = Project::new("Chain", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let top = p.add_task("Everything", None);
    let ids = flat_tasks(&mut p, 5_000);
    for id in &ids {
        p.task_mut(*id).unwrap().outline_level = 2;
        p.set_duration(*id, 120, false).unwrap();
        p.set_chain_estimates(*id, Some(60), Some(120)).unwrap();
    }
    for w in ids.windows(2) {
        p.link(w[0].into(), w[1], LinkType::FS, Lag::None).unwrap();
    }
    let long_ago = plancraft_core::dates::ymd(1900, 1, 1).unwrap().and_hms_opt(8, 0, 0).unwrap();
    p.task_mut(top).unwrap().constraint = Constraint { kind: ConstraintKind::Snet, date: Some(long_ago) };
    recalculate(&mut p);
    let t = Instant::now();
    p.enable_critical_chain(plancraft_core::ccpm::CcpmSettings { level: false, ..Default::default() }).unwrap();
    let (xml, _) = plancraft_core::mspdi::to_xml(&p);
    let (back, _) = plancraft_core::mspdi::from_xml(&xml, "Chain").unwrap();
    let took = t.elapsed();
    assert!(back.ccpm.is_some());
    let limit = if cfg!(debug_assertions) { Duration::from_secs(30) } else { Duration::from_secs(2) };
    eprintln!("Critical Chain on and read back, 5,000 tasks under a summary dated 1900: {took:?} (limit {limit:?})");
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// Regression: every chain leading nowhere was walked back in full looking for a phase after
/// it, so thousands of short chains branching off one long one took quadratic time.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn critical_chain_with_thousands_of_chains_leading_nowhere_is_fast() {
    let _serial = timed();
    const N: usize = 6_000;
    let mut p = Project::new("Chain", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    // A task held by a date at the top (so phases are looked for), then the long critical task.
    let held = p.add_task("Held", None);
    p.set_duration(held, 480, false).unwrap();
    let date = plancraft_core::dates::ymd(2026, 10, 20).unwrap().and_hms_opt(8, 0, 0).unwrap();
    p.task_mut(held).unwrap().constraint = Constraint { kind: ConstraintKind::Snet, date: Some(date) };
    let z = p.add_task("Long", None);
    p.set_duration(z, 480 * 2_000, false).unwrap();
    // A chain of N one-hour tasks, each with a one-hour task branching off it, leading nowhere.
    let spine = flat_tasks(&mut p, N);
    let leaves = flat_tasks(&mut p, N);
    for (i, (s, l)) in spine.iter().zip(&leaves).enumerate() {
        for id in [s, l] {
            p.set_duration(*id, 60, false).unwrap();
            p.set_chain_estimates(*id, Some(30), Some(60)).unwrap();
        }
        p.link((*s).into(), *l, LinkType::FS, Lag::None).unwrap();
        if let Some(next) = spine.get(i + 1) {
            p.link((*s).into(), *next, LinkType::FS, Lag::None).unwrap();
        }
    }
    recalculate(&mut p);
    let t = Instant::now();
    let r = p.enable_critical_chain(plancraft_core::ccpm::CcpmSettings { level: false, ..Default::default() }).unwrap();
    let took = t.elapsed();
    assert!(r.dangling.len() >= N, "{}", r.dangling.len());
    let limit = if cfg!(debug_assertions) { Duration::from_secs(30) } else { Duration::from_millis(1500) };
    eprintln!("Critical Chain on, {N} chains leading nowhere: {took:?} (limit {limit:?})");
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}

/// Regression: tens of thousands of unlinked tasks all held by one date each looked for a next
/// phase through every row after it (each starting with it, so none was), quadratic: 13 s at
/// the task limit.
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: `cargo xtask ci` runs it in release")]
fn critical_chain_with_thousands_of_tasks_on_one_date_is_fast() {
    let _serial = timed();
    const N: usize = 20_000;
    let mut p = Project::new("Chain", plancraft_core::dates::ymd(2026, 10, 19).unwrap());
    let ids = flat_tasks(&mut p, N);
    let date = plancraft_core::dates::ymd(2026, 10, 19).unwrap().and_hms_opt(8, 0, 0).unwrap();
    for id in &ids {
        p.set_duration(*id, 480, false).unwrap();
        p.set_chain_estimates(*id, Some(240), Some(480)).unwrap();
        p.task_mut(*id).unwrap().constraint = Constraint { kind: ConstraintKind::Snet, date: Some(date) };
    }
    recalculate(&mut p);
    let t = Instant::now();
    let r = p.enable_critical_chain(plancraft_core::ccpm::CcpmSettings { level: false, ..Default::default() }).unwrap();
    let took = t.elapsed();
    assert!(r.dangling.len() + 1 >= N, "{}", r.dangling.len());
    let limit = if cfg!(debug_assertions) { Duration::from_secs(30) } else { Duration::from_millis(1500) };
    eprintln!("Critical Chain on, {N} tasks on one date: {took:?} (limit {limit:?})");
    assert!(took < limit, "took {took:?}; the limit is {limit:?}");
}
