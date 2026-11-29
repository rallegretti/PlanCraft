//! Main views.

pub mod board;
pub mod calendar;
pub mod gantt;
pub mod gantt_chart;
pub mod milestones;
pub mod network;
pub mod resource_sheet;
pub mod resource_usage;
pub mod task_usage;
pub mod team_planner;
pub mod timeline;
pub mod timesheet;
pub mod workload;

use std::collections::{HashMap, HashSet};

use plancraft_core::prelude::*;

use crate::columns;
use crate::fields::{Field, SortKey};
use crate::state::{Selection, TaskFilter, UiState};

/// One row of a task view: a task, or the header of a group when tasks are grouped by a field.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Task(usize),
    Group(GroupRow),
}

/// A group header: the shared value and the tasks under it (task indices, in display order).
#[derive(Clone, Debug, PartialEq)]
pub struct GroupRow {
    pub label: String,
    pub tasks: Vec<usize>,
    pub collapsed: bool,
}

impl Row {
    /// The task index of a task row.
    pub fn task(&self) -> Option<usize> {
        match self {
            Row::Task(i) => Some(*i),
            Row::Group(_) => None,
        }
    }
}

/// The task shown on display row `row` (`None` for group headers and blank rows).
pub fn task_at<'a>(p: &'a Project, rows: &[Row], row: usize) -> Option<&'a Task> {
    rows.get(row).and_then(Row::task).and_then(|i| p.tasks.get(i))
}

/// The display row of the task at index `idx`, if it is shown.
pub fn row_of_task(rows: &[Row], idx: usize) -> Option<usize> {
    rows.iter().position(|r| r.task() == Some(idx))
}

/// Whether a task is finished: a summary task by its subtasks' progress (its own % complete is
/// not kept), any other by its own.
fn done(t: &Task) -> bool {
    if t.sched.is_summary { t.sched.percent_complete >= 100.0 } else { t.is_complete() }
}

/// The last day a task works: one ending at midnight (an end of day on a round-the-clock
/// calendar) ends the day before.
fn last_day(t: &Task) -> Option<plancraft_core::dates::Date> {
    let f = t.sched.finish?;
    let at_midnight = f == plancraft_core::dates::midnight(f.date()) && t.sched.start.is_some_and(|s| s < f);
    Some(if at_midnight { plancraft_core::dates::add_days(f.date(), -1).unwrap_or(f.date()) } else { f.date() })
}

fn matches_filter(p: &Project, t: &Task, f: TaskFilter) -> bool {
    match f {
        TaskFilter::All => true,
        TaskFilter::Critical => t.sched.critical,
        TaskFilter::Incomplete => !done(t),
        TaskFilter::Completed => done(t),
        TaskFilter::Milestones => t.is_milestone(),
        TaskFilter::Late => columns::is_late(p, t),
        TaskFilter::Summary => t.sched.is_summary,
        TaskFilter::Unassigned => {
            !t.sched.is_summary && !t.is_milestone() && t.buffer.is_none() && p.assignments_for_task(t.id).next().is_none()
        }
        // Inactive tasks are left out, as Late leaves them out: nothing to act on.
        TaskFilter::InProgress => {
            t.active && !done(t) && (t.actual_start.is_some() || t.percent_complete > 0 || t.sched.percent_complete > 0.0)
        }
        TaskFilter::Slipping => t.active && !done(t) && t.baseline.as_ref().zip(t.sched.finish).is_some_and(|(b, f)| f > b.finish),
        TaskFilter::UsingResource(r) => p.assignments_for_task(t.id).any(|a| a.resource == r),
        TaskFilter::DateRange(from, to) => t.sched.start.is_some_and(|s| s.date() <= to) && last_day(t).is_some_and(|d| d >= from),
    }
}

/// Whether a task passes the view's filter and search text.
pub fn task_matches(p: &Project, st: &UiState, t: &Task) -> bool {
    let search = st.search.trim().to_lowercase();
    matches_filter(p, t, st.filter) && (search.is_empty() || t.name.to_lowercase().contains(&search))
}

/// Orders task indices by the sort fields, the first one first, then the next for ties (ties
/// left keep outline order; empty values stay last in either direction).
fn sort_indices(p: &Project, items: &mut [usize], sort: &[(Field, bool)]) {
    let keys: HashMap<usize, Vec<SortKey>> = items.iter().map(|&i| (i, sort.iter().map(|(f, _)| f.sort_key(p, i)).collect())).collect();
    let none = Vec::new();
    items.sort_by(|a, b| {
        let (ka, kb) = (keys.get(a).unwrap_or(&none), keys.get(b).unwrap_or(&none));
        let by_field = sort.iter().enumerate().map(|(n, (_, descending))| {
            let (ka, kb) = (ka.get(n).unwrap_or(&SortKey::Missing), kb.get(n).unwrap_or(&SortKey::Missing));
            match (matches!(ka, SortKey::Missing), matches!(kb, SortKey::Missing)) {
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                _ if *descending => kb.cmp(ka),
                _ => ka.cmp(kb),
            }
        });
        by_field.fold(std::cmp::Ordering::Equal, std::cmp::Ordering::then).then(a.cmp(b))
    });
}

/// The view's sort fields (keys of fields no longer there are skipped).
fn sort_fields(p: &Project, st: &UiState) -> Vec<(Field, bool)> {
    st.sort.iter().filter_map(|(k, desc)| Field::from_key(p, k).map(|f| (f, *desc))).collect()
}

/// Rows shown in task views, honoring the filter and search text, the sort (within the outline:
/// subtasks stay under their summary), grouping (subtasks under group headers) and collapsed
/// summaries and groups.
pub fn visible_rows(p: &Project, st: &UiState) -> Vec<Row> {
    let search = st.search.trim().to_lowercase();
    let filtering = st.filter != TaskFilter::All || !search.is_empty();
    let matches = |t: &Task| matches_filter(p, t, st.filter) && (search.is_empty() || t.name.to_lowercase().contains(&search));
    let sort = sort_fields(p, st);

    if let Some(group) = st.group.as_ref().and_then(|k| Field::from_key(p, k)) {
        // Grouped: subtasks only, under one header per value.
        let mut tasks: Vec<usize> =
            p.tasks.iter().enumerate().filter(|(_, t)| !t.sched.is_summary && (!filtering || matches(t))).map(|(i, _)| i).collect();
        if !sort.is_empty() {
            sort_indices(p, &mut tasks, &sort);
        }
        let mut groups: Vec<(SortKey, GroupRow)> = Vec::new();
        let mut by_label: HashMap<String, usize> = HashMap::new();
        for i in tasks {
            let label = group.group_label(p, i);
            let key = group.sort_key(p, i);
            let slot = *by_label.entry(label.clone()).or_insert_with(|| {
                groups.push((
                    key.clone(),
                    GroupRow { label: label.clone(), tasks: Vec::new(), collapsed: st.collapsed_groups.contains(&label) },
                ));
                groups.len().saturating_sub(1)
            });
            if let Some((k, g)) = groups.get_mut(slot) {
                if key.cmp(k) == std::cmp::Ordering::Less {
                    *k = key;
                }
                g.tasks.push(i);
            }
        }
        groups.sort_by(|(ka, a), (kb, b)| ka.cmp(kb).then_with(|| a.label.cmp(&b.label)));
        let mut rows = Vec::new();
        for (_, g) in groups {
            let shown = if g.collapsed { Vec::new() } else { g.tasks.clone() };
            rows.push(Row::Group(g));
            rows.extend(shown.into_iter().map(Row::Task));
        }
        return rows;
    }

    outline_rows(p, st)
}

/// Rows of the outline (no grouping), honoring the filter and search text, the sort within the
/// outline and collapsed summaries.
pub fn outline_rows(p: &Project, st: &UiState) -> Vec<Row> {
    let search = st.search.trim().to_lowercase();
    let filtering = st.filter != TaskFilter::All || !search.is_empty();
    let matches = |t: &Task| matches_filter(p, t, st.filter) && (search.is_empty() || t.name.to_lowercase().contains(&search));
    let sort = sort_fields(p, st);
    let mut keep: Vec<bool> = vec![!filtering; p.tasks.len()];
    if filtering {
        for (i, t) in p.tasks.iter().enumerate() {
            if !matches(t) {
                continue;
            }
            // Keep summary rows above matches as context, like "show related summary rows".
            let mut a = Some(i);
            while let Some(ai) = a {
                if let Some(k) = keep.get_mut(ai) {
                    *k = true;
                }
                a = p.parent_index(ai);
            }
        }
    }
    // Children of each row (and the top level), from one pass over outline levels.
    let mut roots: Vec<usize> = Vec::new();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); p.tasks.len()];
    let mut stack: Vec<(usize, u16)> = Vec::new();
    for (i, t) in p.tasks.iter().enumerate() {
        while stack.last().is_some_and(|&(_, lvl)| lvl >= t.outline_level) {
            stack.pop();
        }
        match stack.last().and_then(|&(pi, _)| children.get_mut(pi)) {
            Some(list) => list.push(i),
            None => roots.push(i),
        }
        stack.push((i, t.outline_level));
    }
    if !sort.is_empty() {
        sort_indices(p, &mut roots, &sort);
        for list in &mut children {
            sort_indices(p, list, &sort);
        }
    }
    let mut rows = Vec::with_capacity(p.tasks.len());
    let mut todo: Vec<usize> = roots.into_iter().rev().collect();
    while let Some(i) = todo.pop() {
        if !keep.get(i).copied().unwrap_or(false) {
            continue;
        }
        rows.push(Row::Task(i));
        let collapsed = p.tasks.get(i).is_some_and(|t| st.collapsed.contains(&t.id));
        if !collapsed && let Some(kids) = children.get(i) {
            todo.extend(kids.iter().rev());
        }
    }
    rows
}

/// Applies a click on `row` to the task selection. A group header selects the tasks under it.
pub fn select_row(sel: &mut Selection, p: &Project, rows: &[Row], row: usize, shift: bool, ctrl: bool) {
    if let Some(Row::Group(g)) = rows.get(row) {
        if !ctrl {
            sel.tasks.clear();
        }
        sel.tasks.extend(g.tasks.iter().filter_map(|&i| p.tasks.get(i)).map(|t| t.id));
        return;
    }
    let Some(id) = task_at(p, rows, row).map(|t| t.id) else { return };
    if shift && let Some(anchor) = sel.anchor {
        let a = rows.iter().position(|r| task_at(p, std::slice::from_ref(r), 0).is_some_and(|t| t.id == anchor)).unwrap_or(row);
        let (lo, hi) = if a <= row { (a, row) } else { (row, a) };
        if !ctrl {
            sel.tasks.clear();
        }
        for r in rows.iter().take(hi + 1).skip(lo) {
            if let Some(t) = r.task().and_then(|i| p.tasks.get(i)) {
                sel.tasks.insert(t.id);
            }
        }
    } else if ctrl {
        if !sel.tasks.remove(&id) {
            sel.tasks.insert(id);
        }
        sel.anchor = Some(id);
    } else {
        sel.select_task(id);
    }
}

/// Selected task ids in outline order.
pub fn selected_in_order(p: &Project, sel: &Selection) -> Vec<TaskId> {
    p.tasks.iter().filter(|t| sel.tasks.contains(&t.id)).map(|t| t.id).collect()
}

/// Task ids that have an assignment to an overallocated resource.
pub fn overallocated_tasks(p: &Project, over: &HashSet<ResourceId>) -> HashSet<TaskId> {
    if over.is_empty() {
        return HashSet::new();
    }
    p.assignments.iter().filter(|a| over.contains(&a.resource)).map(|a| a.task).collect()
}

/// Task indices in the order the task table shows them, as if every summary and group were
/// expanded (what Find searches): filtered-out tasks are left out.
pub fn search_order(p: &Project, st: &mut UiState) -> Vec<usize> {
    let collapsed = std::mem::take(&mut st.collapsed);
    let groups = std::mem::take(&mut st.collapsed_groups);
    let rows = visible_rows(p, st);
    st.collapsed = collapsed;
    st.collapsed_groups = groups;
    rows.iter().filter_map(Row::task).collect()
}

/// Shows task `id` in the task table: expands the summaries (and the group) hiding it, selects it,
/// moves the grid cursor to it (column `col`, or the cursor's column) and scrolls the table and
/// the chart to it. Returns false when the filter or search hides it.
pub fn reveal_task(p: &Project, st: &mut UiState, id: TaskId, col: Option<usize>) -> bool {
    let Some(idx) = p.task_index(id) else { return false };
    let mut a = p.parent_index(idx);
    while let Some(ai) = a {
        if let Some(t) = p.tasks.get(ai) {
            st.collapsed.remove(&t.id);
        }
        a = p.parent_index(ai);
    }
    if let Some(group) = st.group.as_ref().and_then(|k| Field::from_key(p, k)) {
        st.collapsed_groups.remove(&group.group_label(p, idx));
    }
    let rows = visible_rows(p, st);
    let Some(row) = row_of_task(&rows, idx) else { return false };
    st.sel.select_task(id);
    let col = col.or(st.task_grid.cursor.map(|(_, c)| c)).unwrap_or(1);
    st.task_grid.cursor = Some((row, col));
    st.task_grid.whole_row = false;
    st.task_grid.scroll_to = Some(row);
    if let Some(start) = p.tasks.get(idx).and_then(|t| t.sched.start) {
        st.gantt.scroll_to(start);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::columns::{TaskCol, commit};

    fn demo() -> Project {
        plancraft_core::sample::demo_project(plancraft_core::dates::ymd(2026, 10, 19).unwrap())
    }

    #[test]
    fn collapse_and_filter_rows() {
        let p = demo();
        let mut st = UiState::default();
        assert_eq!(visible_rows(&p, &st).len(), p.tasks.len());
        let planning = p.tasks[0].id;
        st.collapsed.insert(planning);
        assert_eq!(visible_rows(&p, &st).len(), p.tasks.len() - 3);
        st.collapsed.clear();
        st.filter = TaskFilter::Milestones;
        let rows = visible_rows(&p, &st);
        // 4 milestones plus their 4 summary parents.
        assert_eq!(rows.len(), 8);
        assert!(rows.iter().filter_map(Row::task).all(|i| p.tasks[i].is_milestone() || p.tasks[i].sched.is_summary));
    }

    #[test]
    fn sorting_keeps_subtasks_under_their_summary() {
        let p = demo();
        let mut st = UiState { sort: vec![("duration".into(), true)], ..UiState::default() };
        let rows = visible_rows(&p, &st);
        assert_eq!(rows.len(), p.tasks.len(), "sorting hides nothing");
        // Each subtask still follows its own summary, and siblings run longest first.
        let order: Vec<usize> = rows.iter().filter_map(Row::task).collect();
        for (pos, &i) in order.iter().enumerate() {
            if let Some(parent) = p.parent_index(i) {
                let ppos = order.iter().position(|&x| x == parent).unwrap();
                assert!(ppos < pos, "{} shown before its summary", p.tasks[i].name);
                assert!(order[ppos..pos].iter().all(|&x| x == parent || p.parent_index(x).is_some()), "subtasks stay inside their summary");
            }
        }
        for parent in (0..p.tasks.len()).filter(|&i| p.has_children(i)) {
            let kids: Vec<usize> = order.iter().copied().filter(|&x| p.parent_index(x) == Some(parent)).collect();
            assert!(kids.windows(2).all(|w| p.tasks[w[0]].sched.duration >= p.tasks[w[1]].sched.duration), "{}", p.tasks[parent].name);
        }
        st.sort = vec![("duration".into(), false)];
        let asc: Vec<usize> = visible_rows(&p, &st).iter().filter_map(Row::task).collect();
        assert_ne!(asc, order);
    }

    /// The filters added with Sort by several fields: In Progress, Slipping, Using Resource and
    /// Date Range.
    #[test]
    fn the_newer_filters_pick_their_tasks() {
        let mut p = demo();
        let shown = |p: &Project, f: TaskFilter| -> Vec<usize> {
            let st = UiState { filter: f, ..UiState::default() };
            visible_rows(p, &st).iter().filter_map(Row::task).filter(|&i| matches_filter(p, &p.tasks[i], f)).collect()
        };
        // In progress: started, not done (the demo's research is 40 % done, its scope 100 %).
        let in_progress = shown(&p, TaskFilter::InProgress);
        assert!(!in_progress.is_empty());
        assert!(in_progress.iter().all(|&i| !p.tasks[i].is_complete()));
        assert!(
            p.tasks
                .iter()
                .filter(|t| !t.sched.is_summary && t.percent_complete == 40)
                .all(|t| in_progress.iter().any(|&i| p.tasks[i].id == t.id))
        );
        // Slipping: a baseline that finished earlier than the task does now.
        assert!(shown(&p, TaskFilter::Slipping).is_empty(), "no baseline, nothing slips");
        let all: Vec<TaskId> = p.tasks.iter().map(|t| t.id).collect();
        p.set_baseline(&all);
        assert!(shown(&p, TaskFilter::Slipping).is_empty(), "on its baseline");
        let late = p.tasks.iter().position(|t| !t.sched.is_summary && !t.is_complete()).unwrap();
        let done = p.tasks.iter().position(|t| t.is_complete()).unwrap();
        for i in [late, done] {
            let b = p.tasks[i].baseline.as_mut().unwrap();
            b.finish = plancraft_core::dates::add_days(b.finish.date(), -3).unwrap().at(17, 0, 0, 0);
        }
        assert_eq!(shown(&p, TaskFilter::Slipping), vec![late], "a finished task no longer slips");
        // Using a resource: exactly the tasks it is assigned to.
        let r = p.assignments.first().unwrap().resource;
        let using = shown(&p, TaskFilter::UsingResource(r));
        let want: Vec<usize> = (0..p.tasks.len()).filter(|&i| p.assignments_for_task(p.tasks[i].id).any(|a| a.resource == r)).collect();
        assert!(!want.is_empty());
        assert_eq!(using, want);
        // Between two days: every task running then, also one that starts before and ends after.
        let t = &p.tasks[late];
        let (s, f) = (t.sched.start.unwrap().date(), t.sched.finish.unwrap().date());
        let inside = s;
        let between = shown(&p, TaskFilter::DateRange(inside, inside));
        assert!(between.contains(&late));
        assert!(
            between.iter().all(|&i| p.tasks[i].sched.start.unwrap().date() <= inside && p.tasks[i].sched.finish.unwrap().date() >= inside)
        );
        let after = plancraft_core::dates::add_days(f, 1).unwrap();
        assert!(!shown(&p, TaskFilter::DateRange(after, plancraft_core::dates::add_days(after, 5).unwrap())).contains(&late));
    }

    /// Regression (review): a finished summary task (its subtasks all done; its own % complete is
    /// not kept) was listed as In Progress and Slipping, and inactive tasks were listed too.
    #[test]
    fn finished_summaries_and_inactive_tasks_are_not_in_progress_or_slipping() {
        let mut p = demo();
        let planning = p.tasks.iter().position(|t| t.name == "Planning").unwrap();
        let kids: Vec<TaskId> =
            p.tasks.iter().enumerate().filter(|(i, _)| p.parent_index(*i) == Some(planning)).map(|(_, t)| t.id).collect();
        for id in &kids {
            p.set_percent_complete(*id, 100).unwrap();
        }
        // One task elsewhere started.
        let started = p.tasks.iter().position(|t| !t.sched.is_summary && !t.is_milestone() && t.percent_complete == 0).unwrap();
        let started_id = p.tasks[started].id;
        p.set_percent_complete(started_id, 30).unwrap();
        let all: Vec<TaskId> = p.tasks.iter().map(|t| t.id).collect();
        p.set_baseline(&all);
        // Every task finishes later than its baseline says.
        for t in p.tasks.iter_mut() {
            if let Some(b) = t.baseline.as_mut() {
                b.finish = plancraft_core::dates::add_days(b.finish.date(), -3).unwrap().at(17, 0, 0, 0);
            }
        }
        plancraft_core::schedule::recalculate(&mut p);
        assert!(p.tasks[planning].sched.percent_complete >= 100.0);
        let rows = |p: &Project, f: TaskFilter| -> Vec<usize> {
            visible_rows(p, &UiState { filter: f, ..UiState::default() }).iter().filter_map(Row::task).collect()
        };
        for f in [TaskFilter::InProgress, TaskFilter::Slipping, TaskFilter::Incomplete] {
            assert!(!rows(&p, f).contains(&planning), "{f:?} lists the finished summary");
        }
        assert!(rows(&p, TaskFilter::Completed).contains(&planning));
        // A task started, then made inactive: not in progress, not slipping.
        assert!(rows(&p, TaskFilter::InProgress).contains(&started) && rows(&p, TaskFilter::Slipping).contains(&started));
        p.tasks[started].active = false;
        plancraft_core::schedule::recalculate(&mut p);
        assert!(!rows(&p, TaskFilter::InProgress).contains(&started) && !rows(&p, TaskFilter::Slipping).contains(&started));
    }

    /// A task ending at midnight (the end of a day on a round-the-clock calendar) does not run on
    /// the day that midnight begins.
    #[test]
    fn a_task_ending_at_midnight_is_not_in_the_next_days_range() {
        let mut p = demo();
        let i = p.tasks.iter().position(|t| !t.sched.is_summary && !t.is_milestone()).unwrap();
        let start = p.tasks[i].sched.start.unwrap().date();
        let next = plancraft_core::dates::add_days(start, 1).unwrap();
        p.tasks[i].sched.finish = Some(plancraft_core::dates::midnight(next));
        let t = &p.tasks[i];
        assert!(matches_filter(&p, t, TaskFilter::DateRange(start, start)));
        assert!(!matches_filter(&p, t, TaskFilter::DateRange(next, next)));
    }

    #[test]
    fn the_filter_window_checks_what_it_is_given() {
        use crate::dialogs::view_options::{FilterAsk, FilterWindow};
        let p = demo();
        let st = UiState::default();
        let mut w = FilterWindow::new(FilterAsk::Dates, &p, &st);
        assert!(matches!(w.filter(&p), Ok(TaskFilter::DateRange(a, b)) if a < b), "two weeks from the status date or today");
        w.to = "2026-01-01".into();
        w.from = "2026-02-01".into();
        assert!(w.filter(&p).unwrap_err().contains("after"));
        w.from = "next week".into();
        assert!(w.filter(&p).unwrap_err().contains("not a date"));
        let mut w = FilterWindow::new(FilterAsk::Resource, &p, &st);
        assert_eq!(w.filter(&p), Ok(TaskFilter::UsingResource(p.resources[0].id)));
        w.resource = Some(ResourceId(9999));
        assert!(w.filter(&p).is_err(), "a resource no longer in the plan");
        // Opened again: starts from the filter in use.
        let r = p.resources[1].id;
        let st = UiState { filter: TaskFilter::UsingResource(r), ..UiState::default() };
        assert_eq!(FilterWindow::new(FilterAsk::Resource, &p, &st).resource, Some(r));
        assert_eq!(TaskFilter::UsingResource(r).describe(&p), format!("Using {}", p.resources[1].name));
    }

    /// Sorting by several fields: the first decides, the next ones break its ties.
    #[test]
    fn a_second_sort_field_orders_the_ties_of_the_first() {
        let mut p = demo();
        // Two priorities, so the first field has ties to break.
        for (n, t) in p.tasks.iter_mut().enumerate() {
            t.priority = if n % 3 == 0 { 700 } else { 500 };
        }
        let st = UiState { sort: vec![("priority".into(), true), ("duration".into(), false)], ..UiState::default() };
        let order: Vec<usize> = visible_rows(&p, &st).iter().filter_map(Row::task).collect();
        assert_eq!(order.len(), p.tasks.len());
        let (priority, duration) = (Field::Builtin(TaskCol::Priority), Field::Builtin(TaskCol::Duration));
        let mut ties = 0;
        for parent in std::iter::once(None).chain((0..p.tasks.len()).filter(|&i| p.has_children(i)).map(Some)) {
            let kids: Vec<usize> = order.iter().copied().filter(|&x| p.parent_index(x) == parent).collect();
            for w in kids.windows(2) {
                let (a, b) = (w[0], w[1]);
                let first = priority.sort_key(&p, b).cmp(&priority.sort_key(&p, a));
                assert_ne!(first, std::cmp::Ordering::Greater, "higher priority first: {} {}", p.tasks[a].name, p.tasks[b].name);
                if first == std::cmp::Ordering::Equal {
                    ties += 1;
                    assert_ne!(duration.sort_key(&p, a).cmp(&duration.sort_key(&p, b)), std::cmp::Ordering::Greater, "then shortest first");
                }
            }
        }
        assert!(ties > 3, "the test needs ties to break");
        // A field no longer in the plan is skipped, not an error.
        let st = UiState { sort: vec![("custom:999".into(), false), ("duration".into(), false)], ..UiState::default() };
        assert_eq!(visible_rows(&p, &st).len(), p.tasks.len());
    }

    #[test]
    fn the_sort_window_skips_unused_and_repeated_fields() {
        let st = UiState { sort: vec![("name".into(), true)], ..UiState::default() };
        let mut w = crate::dialogs::view_options::SortWindow::new(&st);
        assert_eq!(w.keys(), vec![("name".to_string(), true)]);
        w.set(1, None, false);
        w.set(2, Some("duration"), true);
        assert_eq!(w.keys(), vec![("name".to_string(), true), ("duration".to_string(), true)]);
        w.set(1, Some("name"), false);
        assert_eq!(w.keys(), vec![("name".to_string(), true), ("duration".to_string(), true)], "a field sorts once");
    }

    #[test]
    fn grouping_by_a_custom_field_lists_subtasks_under_headers() {
        let p = demo();
        let status = p.find_custom_field("Status").unwrap().id;
        let mut st = UiState { group: Some(plancraft_core::custom::custom_column_key(status)), ..UiState::default() };
        let rows = visible_rows(&p, &st);
        let groups: Vec<&GroupRow> = rows.iter().filter_map(|r| if let Row::Group(g) = r { Some(g) } else { None }).collect();
        let labels: Vec<&str> = groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, ["Done", "In progress", "To do", "No value"], "groups in value order, blanks last");
        let mut seen = 0;
        for g in &groups {
            for &i in &g.tasks {
                let t = &p.tasks[i];
                assert!(!t.sched.is_summary, "summaries are not grouped");
                let v = t.custom.get(&status).map(|v| p.custom_value_text(status, v));
                assert_eq!(v.as_deref().unwrap_or("No value"), g.label);
                seen += 1;
            }
        }
        assert_eq!(seen, p.tasks.iter().filter(|t| !t.sched.is_summary).count());
        // A collapsed group shows its header only.
        st.collapsed_groups.insert("To do".into());
        let rows = visible_rows(&p, &st);
        let todo = rows.iter().position(|r| matches!(r, Row::Group(g) if g.label == "To do")).unwrap();
        assert!(matches!(rows.get(todo + 1), Some(Row::Group(_))), "no task rows under a collapsed group");
    }

    #[test]
    fn pick_list_cells_set_and_clear_values() {
        let mut p = demo();
        let risk = p.find_custom_field("Risk").unwrap().id;
        let id = p.tasks[1].id;
        let field = crate::fields::Field::Custom(risk);
        field.commit(&mut p, id, "High").unwrap();
        assert_eq!(p.task(id).unwrap().custom.get(&risk), Some(&CustomValue::Text("High".into())));
        assert!(field.commit(&mut p, id, "Severe").is_err());
        field.commit(&mut p, id, crate::fields::NO_VALUE).unwrap();
        assert!(!p.task(id).unwrap().custom.contains_key(&risk));
    }

    #[test]
    fn column_commits_follow_ms_project_rules() {
        let mut p = demo();
        let id = p.tasks[1].id;
        commit(TaskCol::Duration, &mut p, id, "4d").unwrap();
        assert_eq!(p.task(id).unwrap().duration, 4 * 480);
        // Typing a start date on an auto task sets a Start No Earlier Than constraint.
        commit(TaskCol::Start, &mut p, id, "2026-11-02").unwrap();
        assert_eq!(p.task(id).unwrap().constraint.kind, ConstraintKind::Snet);
        assert!(commit(TaskCol::Duration, &mut p, id, "abc").is_err());
        assert!(commit(TaskCol::Name, &mut p, id, "  ").is_err());
        // Row 3 already depends on this task, so linking back is rejected.
        assert!(commit(TaskCol::Predecessors, &mut p, id, "3").is_err());
        let event = p.tasks[16].id;
        commit(TaskCol::Predecessors, &mut p, event, "14FS+1d").unwrap();
        assert_eq!(p.format_predecessors(event), "14FS+1 day");
    }

    /// Regression: the Calendar and Milestones views ignored the filter and search (the status bar
    /// still said "Filter: …"), and the Calendar showed inactive tasks.
    #[test]
    fn calendar_and_milestones_follow_the_filter_and_search() {
        let mut p = demo();
        let mut st = UiState::default();
        let on_calendar = |p: &Project, st: &UiState| -> Vec<String> {
            p.tasks.iter().filter(|t| calendar::shows(p, st, t)).map(|t| t.name.clone()).collect()
        };
        let all = on_calendar(&p, &st);
        assert_eq!(all.len(), p.tasks.iter().filter(|t| !t.sched.is_summary).count());

        st.filter = TaskFilter::Milestones;
        assert_eq!(on_calendar(&p, &st).len(), 4);
        st.filter = TaskFilter::All;
        st.search = "beta".into();
        let found = on_calendar(&p, &st);
        assert!(!found.is_empty() && found.len() < all.len(), "{found:?}");
        assert!(found.iter().all(|n| n.to_lowercase().contains("beta")), "{found:?}");
        let at = plancraft_core::report::status_moment(&p);
        let (listed, total) = milestones::shown(&p, &st, at);
        assert_eq!(total, 4);
        assert_eq!(listed.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Beta ready"]);

        // An inactive task leaves the calendar.
        st.search.clear();
        let leaf = p.tasks.iter().find(|t| !t.sched.is_summary && !t.is_milestone()).unwrap().id;
        p.task_mut(leaf).unwrap().active = false;
        plancraft_core::schedule::recalculate(&mut p);
        assert_eq!(on_calendar(&p, &st).len(), all.len() - 1);
    }
}
