//! User commands issued from the menu bar, toolbar, menus, keyboard shortcuts and views.

use plancraft_core::model::ScheduleMode;

use crate::columns::TaskTable;
use crate::state::{TaskFilter, ViewKind};

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    // File
    NewProject,
    NewDemo,
    Open,
    OpenPath(std::path::PathBuf),
    /// Open a link clicked in rendered text (a notes cell, a tooltip) with the system handler.
    OpenLink(String),
    /// The Open from Server window: a plan shared from a PlanCraft Server.
    OpenFromServer,
    /// The Move to Server window: the active plan goes to a PlanCraft Server and opens from there.
    MoveToServer,
    /// The Share Folder window: share a folder of plans through a PlanCraft Server run here.
    ShareFolder,
    Save,
    SaveAs,
    Close,
    Undo,
    Redo,
    /// Save one of the plan's tables (tasks, resources, assignments, logged time) as CSV.
    ExportCsv(plancraft_core::tabular::CsvTable),
    /// Pick a CSV or spreadsheet file to import as a new plan.
    ImportSpreadsheet,
    /// The Print window (preview, page setup, print, save as PDF).
    Print,
    /// Save the current view as a PDF with the plan's page setup.
    ExportPdf,
    /// Save the plan as a Microsoft Project XML (MSPDI) file.
    ExportMspdi,
    /// Take in what changed in a Microsoft Project XML file (asked for when `None`): the window
    /// listing the changes.
    UpdateFromMspdi(Option<std::path::PathBuf>),
    /// Write the plan's changes back into the Microsoft Project XML file it is linked to: the
    /// window listing what changes in the file.
    SaveBackMspdi,
    Quit,
    StartPage,
    /// Restore a recovery copy (by its stem in the recovery folder).
    RestoreRecovered(String),
    /// Delete a recovery copy.
    DiscardRecovered(String),
    // Tasks
    InsertTask,
    InsertMilestone,
    InsertSummary,
    /// The Recurring Task window, for a new recurring task.
    RecurringTask,
    /// Split Task: the next click on a Gantt bar splits that task.
    SplitTask,
    /// Remove the splits planned in the selected tasks.
    RejoinTasks,
    DeleteSelection,
    Indent,
    Outdent,
    MoveUp,
    MoveDown,
    LinkSelected,
    UnlinkSelected,
    SetPercent(u8),
    MarkOnTrack,
    ToggleActive,
    SetMode(ScheduleMode),
    TaskInfo,
    TaskNotes,
    ToggleTimeline,
    ScrollToTask,
    Cut,
    Copy,
    /// Asks the system for the clipboard's text, which arrives as [`Command::PasteText`].
    Paste,
    /// Pastes the clipboard's text: the tasks PlanCraft copied when it is their copy, otherwise
    /// rows from a spreadsheet (or lines of text), as new tasks.
    PasteText(String),
    /// Copy the top selected cell's value into the selected cells below it (Ctrl+D).
    FillDown,
    /// The Find window (`true`: with Replace).
    Find(bool),
    /// Go To a task ID or a date (F5).
    GoTo,
    // Resources
    InsertResource,
    DeleteResources,
    ResourceInfo,
    AssignResources,
    LevelAll,
    ClearLeveling,
    // Project
    ProjectInfo,
    ChangeWorkingTime,
    UpdateProject,
    /// The Critical Chain window (turn the mode on or off, buffer settings).
    CriticalChain,
    SetBaseline,
    ClearBaseline,
    UpdateProgressFromTime,
    ExternalLinks,
    RefreshExternal,
    Statistics,
    McpPanel,
    // View
    SetView(ViewKind),
    ZoomIn,
    ZoomOut,
    ZoomEntire,
    ZoomSelected,
    Filter(TaskFilter),
    Table(TaskTable),
    /// Sort task views by one field key (`true` = descending); `None` restores the outline order.
    SortBy(Option<(String, bool)>),
    /// Sorts by these fields, the first first (the Sort window).
    SortKeys(Vec<(String, bool)>),
    /// Opens the Sort window.
    SortWindow,
    /// Asks for a filter's resource or dates, then filters.
    FilterWindow(crate::dialogs::view_options::FilterAsk),
    /// Group task views by a field key; `None` ungroups.
    GroupBy(Option<String>),
    /// Insert a column showing field `key` before column `at` of the current table.
    InsertColumn {
        at: usize,
        key: String,
    },
    HideColumn(usize),
    MoveColumn {
        at: usize,
        right: bool,
    },
    /// Back to the current table's default columns.
    ResetColumns,
    CustomFields,
    CollapseAll,
    ExpandAll,
    History,
    SetTheme(crate::theme::ThemeChoice),
    About,
}

/// Context menu shared by the task table and the Gantt chart.
pub fn task_context_menu(ui: &mut egui::Ui, emit: &mut dyn FnMut(Command)) {
    let mut item = |ui: &mut egui::Ui, label: &str, cmd: Command| {
        if ui.button(label).clicked() {
            emit(cmd);
            ui.close();
        }
    };
    item(ui, "ℹ  Task Information…", Command::TaskInfo);
    item(ui, "📝  Notes…", Command::TaskNotes);
    item(ui, "👥  Assign Resources…", Command::AssignResources);
    ui.separator();
    item(ui, "➕  Insert Task", Command::InsertTask);
    item(ui, "♦  Insert Milestone", Command::InsertMilestone);
    item(ui, "🗑  Delete Task", Command::DeleteSelection);
    ui.separator();
    item(ui, "➡  Indent", Command::Indent);
    item(ui, "⬅  Outdent", Command::Outdent);
    item(ui, "🔗  Link Tasks", Command::LinkSelected);
    item(ui, "⛓  Unlink Tasks", Command::UnlinkSelected);
    ui.separator();
    item(ui, "✔  Mark 100% Complete", Command::SetPercent(100));
    item(ui, "📅  Add to Timeline", Command::ToggleTimeline);
    item(ui, "⏸  Inactivate / Activate", Command::ToggleActive);
    item(ui, "➗  Split Task", Command::SplitTask);
    item(ui, "⟲  Rejoin Split Task", Command::RejoinTasks);
    ui.separator();
    item(ui, "✂  Cut", Command::Cut);
    item(ui, "📋  Copy", Command::Copy);
    item(ui, "📥  Paste", Command::Paste);
    item(ui, "⬇  Fill Down (Ctrl+D)", Command::FillDown);
    ui.separator();
    item(ui, "🔦  Find… (Ctrl+F)", Command::Find(false));
    item(ui, "↪  Go To… (F5)", Command::GoTo);
}
