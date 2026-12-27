//! UI state that is not part of the project document.

use std::collections::{BTreeSet, HashSet};
use std::time::Instant;

use plancraft_core::dates::prelude::*;
use plancraft_core::prelude::*;
use plancraft_core::workload::Granularity;

use crate::columns::TaskTable;
use crate::widgets::grid::GridState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewKind {
    Gantt,
    TrackingGantt,
    MultipleBaselines,
    NetworkDiagram,
    Board,
    TaskUsage,
    Milestones,
    ResourceSheet,
    ResourceUsage,
    Workload,
    TeamPlanner,
    Timesheet,
    Calendar,
}

impl ViewKind {
    /// Whether the view shows the task table (where rows pasted from a spreadsheet go).
    pub fn shows_task_table(self) -> bool {
        matches!(self, ViewKind::Gantt | ViewKind::TrackingGantt | ViewKind::MultipleBaselines)
    }

    pub fn label(self) -> &'static str {
        match self {
            ViewKind::Gantt => "Gantt Chart",
            ViewKind::TrackingGantt => "Tracking Gantt",
            ViewKind::MultipleBaselines => "Multiple Baselines Gantt",
            ViewKind::NetworkDiagram => "Network Diagram",
            ViewKind::Board => "Task Board",
            ViewKind::TaskUsage => "Task Usage",
            ViewKind::Milestones => "Milestones",
            ViewKind::ResourceSheet => "Resource Sheet",
            ViewKind::ResourceUsage => "Resource Usage",
            ViewKind::Workload => "Workload",
            ViewKind::TeamPlanner => "Team Planner",
            ViewKind::Timesheet => "Timesheet",
            ViewKind::Calendar => "Calendar",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            ViewKind::Gantt => "📊",
            ViewKind::TrackingGantt => "📈",
            ViewKind::MultipleBaselines => "📚",
            ViewKind::NetworkDiagram => "🔀",
            ViewKind::Board => "📇",
            ViewKind::TaskUsage => "📝",
            ViewKind::Milestones => "♦",
            ViewKind::ResourceSheet => "👥",
            ViewKind::ResourceUsage => "📋",
            ViewKind::Workload => "📶",
            ViewKind::TeamPlanner => "👤",
            ViewKind::Timesheet => "⏱",
            ViewKind::Calendar => "📅",
        }
    }

    pub const ALL: [ViewKind; 13] = [
        ViewKind::Gantt,
        ViewKind::TrackingGantt,
        ViewKind::MultipleBaselines,
        ViewKind::NetworkDiagram,
        ViewKind::Board,
        ViewKind::TaskUsage,
        ViewKind::Milestones,
        ViewKind::Calendar,
        ViewKind::ResourceSheet,
        ViewKind::ResourceUsage,
        ViewKind::Workload,
        ViewKind::TeamPlanner,
        ViewKind::Timesheet,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuTab {
    Task,
    Resource,
    Report,
    Project,
    View,
    Format,
}

impl MenuTab {
    pub const ALL: [MenuTab; 6] = [MenuTab::Task, MenuTab::Resource, MenuTab::Project, MenuTab::Report, MenuTab::View, MenuTab::Format];
    pub fn label(self) -> &'static str {
        match self {
            MenuTab::Task => "Task",
            MenuTab::Resource => "Resource",
            MenuTab::Report => "Report",
            MenuTab::Project => "Project",
            MenuTab::View => "View",
            MenuTab::Format => "Format",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum TaskFilter {
    #[default]
    All,
    Critical,
    Incomplete,
    Completed,
    /// Started and not finished.
    InProgress,
    Milestones,
    Late,
    /// Not finished, and finishing after its baseline finish.
    Slipping,
    Unassigned,
    Summary,
    /// Tasks this resource is assigned to (asked for: Using Resource…).
    UsingResource(ResourceId),
    /// Tasks that run at any time between these two days, both included (asked for: Date
    /// Range…).
    DateRange(Date, Date),
}

impl TaskFilter {
    /// The filters picked straight from the list (the others ask first).
    pub const ALL: [TaskFilter; 10] = [
        TaskFilter::All,
        TaskFilter::Critical,
        TaskFilter::Incomplete,
        TaskFilter::Completed,
        TaskFilter::InProgress,
        TaskFilter::Late,
        TaskFilter::Slipping,
        TaskFilter::Milestones,
        TaskFilter::Summary,
        TaskFilter::Unassigned,
    ];
    pub fn label(self) -> &'static str {
        match self {
            TaskFilter::All => "All Tasks",
            TaskFilter::Critical => "Critical",
            TaskFilter::Incomplete => "Incomplete Tasks",
            TaskFilter::Completed => "Completed Tasks",
            TaskFilter::InProgress => "In Progress Tasks",
            TaskFilter::Milestones => "Milestones",
            TaskFilter::Late => "Late Tasks",
            TaskFilter::Slipping => "Slipping Tasks",
            TaskFilter::Unassigned => "Unassigned Tasks",
            TaskFilter::Summary => "Summary Tasks",
            TaskFilter::UsingResource(_) => "Using Resource",
            TaskFilter::DateRange(..) => "Date Range",
        }
    }

    /// What the filter shows, with what it was asked for (the status bar).
    pub fn describe(self, p: &Project) -> String {
        match self {
            TaskFilter::UsingResource(r) => match p.resource(r) {
                Some(r) => format!("Using {}", r.name),
                None => "Using a removed resource".into(),
            },
            TaskFilter::DateRange(from, to) => format!("Between {from} and {to}"),
            other => other.label().to_string(),
        }
    }

    /// Whether it names a resource of one plan (it does not carry over to another).
    pub fn is_for_one_plan(self) -> bool {
        matches!(self, TaskFilter::UsingResource(_))
    }
}

/// Network Diagram drag in progress.
#[derive(Clone, Debug)]
pub enum NetDrag {
    /// Moving the view (diagram point under the pointer when the drag started).
    Pan { grab: egui::Pos2 },
    /// Drawing a link from a box.
    Link { from: TaskId },
}

/// A card (or the selected cards) being dragged on the Task Board.
#[derive(Clone, Debug)]
pub struct BoardDrag {
    pub tasks: Vec<TaskId>,
}

/// The Board Column window: rename a column and set its % complete, or add one.
#[derive(Clone, Debug)]
pub struct ColumnEdit {
    /// The column changed (`None`: a new one).
    pub id: Option<plancraft_core::ids::BoardColumnId>,
    pub name: String,
    pub percent: String,
    pub error: Option<String>,
}

impl ColumnEdit {
    pub fn new_column() -> Self {
        Self { id: None, name: String::new(), percent: String::new(), error: None }
    }

    pub fn existing(c: &plancraft_core::board::BoardColumn) -> Self {
        Self { id: Some(c.id), name: c.name.clone(), percent: c.percent_complete.map(|v| v.to_string()).unwrap_or_default(), error: None }
    }
}

/// Task Board view state.
pub struct BoardState {
    pub scroll: egui::Vec2,
    pub drag: Option<BoardDrag>,
    pub edit: Option<ColumnEdit>,
    /// What the open context menu is for: a column header (`Some(id)`) or cards (`None`).
    pub menu: Option<Option<plancraft_core::ids::BoardColumnId>>,
    /// Where the cards were drawn on the last frame (columns start at its left edge).
    pub body: egui::Rect,
    /// Scroll the selected card into view on the next frame.
    pub reveal_pending: bool,
}

impl Default for BoardState {
    fn default() -> Self {
        Self { scroll: egui::Vec2::ZERO, drag: None, edit: None, menu: None, body: egui::Rect::NOTHING, reveal_pending: false }
    }
}

/// Network Diagram view: where it is scrolled to, zoom, options and the cached layout.
pub struct NetworkState {
    /// Diagram point at the top-left corner of the view.
    pub offset: egui::Pos2,
    pub zoom: f32,
    pub opts: plancraft_core::network::NetworkOptions,
    pub show_summaries: bool,
    pub link_labels: bool,
    pub progress_marks: bool,
    pub drag: Option<NetDrag>,
    /// Zoom out to show the whole diagram on the next frame.
    pub fit_pending: bool,
    /// Scroll the selected task into view on the next frame.
    pub reveal_pending: bool,
    /// Zoom to the selected tasks on the next frame.
    pub fit_selected_pending: bool,
    /// Layout of the last frame, with the key it was made for.
    pub cache: Option<(u64, std::sync::Arc<plancraft_core::network::Diagram>)>,
    /// Document the view was last shown for (another one starts at the top left).
    pub shown_for: Option<u64>,
    /// Where the view was drawn on the last frame (for zooming about its centre).
    pub view_rect: egui::Rect,
}

impl Default for NetworkState {
    fn default() -> Self {
        Self {
            offset: egui::Pos2::ZERO,
            zoom: 1.0,
            opts: Default::default(),
            show_summaries: true,
            link_labels: false,
            progress_marks: true,
            drag: None,
            fit_pending: false,
            reveal_pending: true,
            fit_selected_pending: false,
            cache: None,
            shown_for: None,
            view_rect: egui::Rect::NOTHING,
        }
    }
}

/// Gantt-chart drag in progress.
#[derive(Clone, Debug)]
pub enum BarDrag {
    Move {
        task: TaskId,
        grab_dx: f32,
        origin_start: DateTime,
    },
    Resize {
        task: TaskId,
    },
    Progress {
        task: TaskId,
    },
    Link {
        from: TaskId,
    },
    /// A later part of a split task (part `k`, from 0), moved on its own.
    Part {
        task: TaskId,
        k: usize,
        grab_dx: f32,
        origin: DateTime,
    },
    /// The right end of part `k` (not the last) of a split task.
    PartEnd {
        task: TaskId,
        k: usize,
    },
}

#[derive(Clone, Debug)]
pub struct GanttState {
    /// Time at the left edge of the chart.
    pub left: DateTime,
    pub px_per_day: f32,
    pub drag: Option<BarDrag>,
    pub show_critical: bool,
    pub show_baseline: bool,
    /// Split Task: the next click on a bar splits the task there.
    pub split_mode: bool,
    /// The baseline (0–10) the Gantt Chart and Tracking Gantt draw under each bar.
    pub baseline_slot: u8,
    /// Baselines shown in the Multiple Baselines Gantt (bit n = Baseline n).
    pub multi_baselines: u16,
    pub show_slack: bool,
    pub show_links: bool,
    pub show_resource_names: bool,
    /// Resource initials instead of their names beside the bars (issue 70.3).
    pub show_resource_initials: bool,
    pub show_progress: bool,
    pub show_project_summary: bool,
    pub initialized_for: Option<uuid::Uuid>,
}

impl Default for GanttState {
    fn default() -> Self {
        Self {
            left: plancraft_core::dates::now(),
            px_per_day: 24.0,
            drag: None,
            show_critical: false,
            show_baseline: false,
            split_mode: false,
            baseline_slot: 0,
            multi_baselines: 0b111,
            show_slack: false,
            show_links: true,
            show_resource_names: true,
            show_resource_initials: false,
            show_progress: true,
            show_project_summary: false,
            initialized_for: None,
        }
    }
}

impl GanttState {
    pub fn x_of(&self, chart_left: f32, t: DateTime) -> f32 {
        let mins = t.signed_duration_since(self.left).num_minutes() as f32;
        chart_left + mins / 1440.0 * self.px_per_day
    }

    pub fn time_at(&self, chart_left: f32, x: f32) -> DateTime {
        let days = (x - chart_left) / self.px_per_day;
        plancraft_core::dates::add_minutes(self.left, (days * 1440.0) as i64)
    }

    /// Zoom presets (px per day), from years to hours.
    pub const ZOOMS: [f32; 9] = [1.0, 2.5, 5.0, 10.0, 16.0, 24.0, 40.0, 72.0, 140.0];

    pub fn zoom(&mut self, dir: i32, anchor_x: f32, chart_left: f32) {
        let anchor_t = self.time_at(chart_left, anchor_x);
        let idx = Self::ZOOMS.iter().position(|z| *z >= self.px_per_day - 0.01).unwrap_or(5) as i32;
        let n = (idx + dir).clamp(0, Self::ZOOMS.len() as i32 - 1) as usize;
        self.px_per_day = Self::ZOOMS.get(n).copied().unwrap_or(self.px_per_day);
        // Keep the anchor time under the cursor.
        let days = (anchor_x - chart_left) / self.px_per_day;
        self.left = plancraft_core::dates::add_minutes(anchor_t, -((days * 1440.0) as i64));
    }

    /// Continuous zoom by a factor, keeping the time under `anchor_x` fixed.
    pub fn zoom_by(&mut self, factor: f32, anchor_x: f32, chart_left: f32) {
        let anchor_t = self.time_at(chart_left, anchor_x);
        self.px_per_day = (self.px_per_day * factor).clamp(0.5, 160.0);
        let days = (anchor_x - chart_left) / self.px_per_day;
        self.left = plancraft_core::dates::add_minutes(anchor_t, -((days * 1440.0) as i64));
    }

    pub fn scroll_to(&mut self, t: DateTime) {
        self.left = plancraft_core::dates::add_minutes(t, -2 * 1440);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    pub at: Instant,
}

#[derive(Default)]
pub struct Selection {
    pub tasks: BTreeSet<TaskId>,
    pub anchor: Option<TaskId>,
    pub resources: BTreeSet<ResourceId>,
    pub resource_anchor: Option<ResourceId>,
}

impl Selection {
    pub fn single_task(&self) -> Option<TaskId> {
        if self.tasks.len() == 1 { self.tasks.iter().next().copied() } else { self.anchor.filter(|a| self.tasks.contains(a)) }
    }
    pub fn select_task(&mut self, id: TaskId) {
        self.tasks.clear();
        self.tasks.insert(id);
        self.anchor = Some(id);
    }
    pub fn single_resource(&self) -> Option<ResourceId> {
        if self.resources.len() == 1 {
            self.resources.iter().next().copied()
        } else {
            self.resource_anchor.filter(|a| self.resources.contains(a))
        }
    }
    pub fn select_resource(&mut self, id: ResourceId) {
        self.resources.clear();
        self.resources.insert(id);
        self.resource_anchor = Some(id);
    }
}

/// How many fields task views sort by at most (Sort by, Then by, Then by).
pub const MAX_SORT_KEYS: usize = 3;

/// How a document's task views are sorted and grouped (kept per document).
#[derive(Clone, Debug, Default)]
pub struct ViewOrder {
    pub sort: Vec<(String, bool)>,
    pub group: Option<String>,
    pub collapsed_groups: HashSet<String>,
}

pub struct UiState {
    pub view: ViewKind,
    pub menu_tab: MenuTab,
    /// The Start Page is shown instead of the views.
    pub start_page: bool,
    pub sel: Selection,
    pub task_grid: GridState,
    pub resource_grid: GridState,
    pub task_usage_grid: GridState,
    pub resource_usage_grid: GridState,
    pub misc_grid: GridState,
    pub collapsed: HashSet<TaskId>,
    pub collapsed_resources: HashSet<ResourceId>,
    pub filter: TaskFilter,
    pub search: String,
    /// Sort of task views: field keys and descending, first key first (empty: the outline
    /// order). At most [`MAX_SORT_KEYS`].
    pub sort: Vec<(String, bool)>,
    /// Field key task views are grouped by.
    pub group: Option<String>,
    /// Collapsed group headers (by label).
    pub collapsed_groups: HashSet<String>,
    /// Sort, grouping and collapsed groups of the documents not active now (by handle): field
    /// keys like `custom:3` mean different fields in different plans.
    pub view_orders: std::collections::HashMap<u64, ViewOrder>,
    /// Column widths of task tables, by table and field key (survive column changes).
    pub column_widths: std::collections::HashMap<(TaskTable, String), f32>,
    pub table: TaskTable,
    pub gantt: GanttState,
    pub network: NetworkState,
    pub board: BoardState,
    pub table_width: f32,
    pub timeline_visible: bool,
    pub granularity: Granularity,
    pub usage_from: Option<Date>,
    pub timesheet_week: Date,
    pub timesheet_resource: Option<ResourceId>,
    pub calendar_month: Date,
    pub toasts: Vec<Toast>,
    /// A notice came since the last frame: raise the notices above any window.
    pub toast_new: bool,
    pub clipboard: Vec<Task>,
    /// In the active plan, if opened from a server: who else is on each task (names, joined).
    pub others_on: std::collections::HashMap<TaskId, String>,
}

impl Default for UiState {
    fn default() -> Self {
        let today = plancraft_core::dates::today();
        let monday = plancraft_core::dates::shift_days(today, -(today.weekday().num_days_from_monday() as i64));
        Self {
            view: ViewKind::Gantt,
            menu_tab: MenuTab::Task,
            start_page: false,
            sel: Selection::default(),
            task_grid: GridState::default(),
            resource_grid: GridState::default(),
            task_usage_grid: GridState::default(),
            resource_usage_grid: GridState::default(),
            misc_grid: GridState::default(),
            collapsed: HashSet::new(),
            collapsed_resources: HashSet::new(),
            filter: TaskFilter::All,
            search: String::new(),
            sort: Vec::new(),
            group: None,
            collapsed_groups: HashSet::new(),
            view_orders: Default::default(),
            column_widths: std::collections::HashMap::new(),
            table: TaskTable::Entry,
            gantt: GanttState::default(),
            network: NetworkState::default(),
            board: BoardState::default(),
            table_width: 720.0,
            timeline_visible: true,
            granularity: Granularity::Day,
            usage_from: None,
            timesheet_week: monday,
            timesheet_resource: None,
            calendar_month: today.with_day(1).unwrap_or(today),
            toasts: Vec::new(),
            toast_new: false,
            clipboard: Vec::new(),
            others_on: Default::default(),
        }
    }
}

impl UiState {
    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), kind, at: Instant::now() });
        self.toast_new = true;
    }
}
