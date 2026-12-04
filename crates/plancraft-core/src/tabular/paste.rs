//! Rows pasted from a spreadsheet, and rows copied for one: the tab-separated text Excel,
//! LibreOffice Calc and Google Sheets put on the clipboard (a cell holding a tab, a line break or
//! a quote is quoted, with doubled quotes inside).

use super::{DateOrder, Field, Grid, ImportOptions, Limits, date_order_evidence, guess_columns, heading_key};
use crate::limits::MAX_TASKS;

/// Pasted text read as a worksheet, with the field each column holds.
#[derive(Clone, Debug, Default)]
pub struct Pasted {
    pub grid: Grid,
    pub options: ImportOptions,
    /// Whether the first row was a heading row (columns matched by heading, not by position).
    pub headed: bool,
    /// What reading left out or assumed (rows past the limits, cells in columns that can't be
    /// pasted, the order taken for dates that read either way).
    pub notes: Vec<String>,
}

/// Reads pasted text. When its first row is a heading row (a cell says "Name" or "Task Name",
/// or it names the task name and another field), the columns are matched by heading, as an import
/// does. Otherwise every row is data and the columns hold `positional` in order (the task table's
/// columns from Task Name on, `None` for one whose values can't be pasted; the first column holds
/// the names when `positional` names none). Dates that read either way (`03/04/2027`) follow the
/// other dates when they tell, and `fallback` (the system's order) when they don't.
pub fn read_pasted(text: &str, positional: &[Option<Field>], fallback: DateOrder) -> Result<Pasted, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut limits = Limits::default();
    let mut rows = crate::guard::catch("reading pasted cells", || super::csv::rows(text, '\t', true, &mut limits))
        .map_err(|p| format!("PlanCraft hit an internal error reading the pasted cells ({})", p.message))?;
    let mut notes: Vec<String> = limits.into_notes().into_iter().map(|n| n.replace("the file holds", "the pasted text holds")).collect();
    let Some(first) = rows.first() else { return Err("there are no cells to paste".to_string()) };
    let headed = is_heading_row(first);
    // The reader keeps a row more than a plan holds tasks, for a file's heading row.
    if !headed && rows.len() > MAX_TASKS {
        rows.truncate(MAX_TASKS);
        let cut = format!("only the first {MAX_TASKS} rows were read");
        if !notes.contains(&cut) {
            notes.push(cut);
        }
    }
    let (grid, columns) = if headed {
        let grid = Grid::from_rows(rows);
        if grid.rows.is_empty() {
            return Err("there are only headings to paste, no rows".to_string());
        }
        let columns = guess_columns(&grid.headers);
        if grid
            .rows
            .iter()
            .any(|r| r.iter().enumerate().any(|(c, v)| !v.trim().is_empty() && grid.headers.get(c).is_none_or(|h| h.is_empty())))
        {
            notes.push("cells in columns without a heading were left out".to_string());
        }
        (grid, columns)
    } else {
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut columns: Vec<Option<Field>> = positional.iter().copied().take(width).collect();
        columns.resize(width, None);
        if !columns.contains(&Some(Field::Name))
            && let Some(c) = columns.first_mut()
        {
            *c = Some(Field::Name);
        }
        let skipped = |c: usize| columns.get(c).is_none_or(Option::is_none);
        if rows.iter().any(|r| r.iter().enumerate().any(|(c, v)| skipped(c) && !v.trim().is_empty())) {
            notes.push("cells in columns a paste can't fill (such as Work or Cost) were left out".to_string());
        }
        let headers = columns.iter().map(|c| c.map_or_else(String::new, |f| f.label().to_string())).collect();
        (Grid { headers, rows }, columns)
    };
    let evidence = date_order_evidence(&grid, &columns);
    let date_order = evidence.order.unwrap_or(fallback);
    if evidence.order.is_none() && evidence.ambiguous {
        notes.push(
            match date_order {
                DateOrder::MonthFirst => "dates like 03/04/2027 were read month first (March 4)",
                DateOrder::DayFirst => "dates like 03/04/2027 were read day first (3 April)",
            }
            .to_string(),
        );
    }
    Ok(Pasted { grid, options: ImportOptions { columns, date_order, name: String::new() }, headed, notes })
}

/// Whether a first pasted row holds headings rather than a task: a cell that says "Name" or
/// "Task Name", or headings for the task name and another field ("Task" and "Duration"). A row
/// like "Summary" or "Task, 3 days" is a task.
fn is_heading_row(cells: &[String]) -> bool {
    let fields = guess_columns(cells);
    let exact = cells.iter().any(|c| matches!(heading_key(c).as_str(), "name" | "taskname"));
    exact || (fields.contains(&Some(Field::Name)) && fields.iter().flatten().count() >= 2)
}

/// Rows as tab-separated text for the clipboard, a line each. A cell holding a tab, a line break
/// or a quote is quoted; one a spreadsheet would run as a formula gets an apostrophe in front
/// (numbers, negative ones included, are left as they are), which reading pasted text takes away.
pub fn to_tsv(rows: &[Vec<String>]) -> String {
    let cell = |v: &String| -> String {
        let number = v.trim().parse::<f64>().is_ok_and(f64::is_finite);
        let v = if number { v.clone() } else { super::export::guard(v) };
        if v.contains(['\t', '\n', '\r', '"']) { format!("\"{}\"", v.replace('"', "\"\"")) } else { v }
    };
    let mut out = String::new();
    for row in rows {
        out.push_str(&row.iter().map(cell).collect::<Vec<_>>().join("\t"));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: [Option<Field>; 6] = [
        Some(Field::Name),
        Some(Field::Duration),
        Some(Field::Start),
        Some(Field::Finish),
        Some(Field::Predecessors),
        Some(Field::Resources),
    ];
    const US: DateOrder = DateOrder::MonthFirst;

    fn read(text: &str) -> Pasted {
        read_pasted(text, &ENTRY, US).unwrap()
    }

    #[test]
    fn a_list_of_names_is_a_task_per_line() {
        let p = read("\u{feff}Design\r\nBuild, test and ship\r\n\r\nLaunch\r\n");
        assert!(!p.headed);
        assert_eq!(p.grid.rows, [vec!["Design"], vec!["Build, test and ship"], vec!["Launch"]]);
        assert_eq!(p.options.columns, [Some(Field::Name)]);
        assert!(p.notes.is_empty(), "{:?}", p.notes);
    }

    #[test]
    fn headings_match_columns_by_name() {
        let p = read("Task Name\tOwner\tDays\nDesign\tAna\t3\n");
        assert!(p.headed);
        assert_eq!(p.options.columns, [Some(Field::Name), Some(Field::Resources), Some(Field::Duration)]);
        assert_eq!(p.grid.rows, [vec!["Design", "Ana", "3"]]);
    }

    /// Review: "Task Name" with columns PlanCraft doesn't know made the heading row a task.
    #[test]
    fn a_name_heading_alone_makes_a_heading_row() {
        for text in
            ["Task Name\tPriority\tStatus\nDesign\tHigh\tOpen\n", "Name\tStatus\nDesign\tOpen\n", "Task Name\tWork\nDesign\t8 hrs\n"]
        {
            let p = read(text);
            assert!(p.headed, "{text:?}");
            assert_eq!(p.grid.rows.len(), 1);
            assert_eq!(p.options.columns.first(), Some(&Some(Field::Name)));
        }
    }

    #[test]
    fn rows_without_headings_follow_the_table_columns() {
        let p = read("Design\t3 days\nBuild\t5d\tMon 11/16/26\n");
        assert!(!p.headed);
        assert_eq!(p.options.columns, [Some(Field::Name), Some(Field::Duration), Some(Field::Start)]);
        // A column the table can't paste into is left out (and said); with no name column, the
        // first holds names.
        let p = read_pasted("a\tb\tc\n", &[None, Some(Field::Notes)], US).unwrap();
        assert_eq!(p.options.columns, [Some(Field::Name), Some(Field::Notes), None]);
        assert!(p.notes.iter().any(|n| n.contains("can't fill")), "{:?}", p.notes);
        let p = read("Task Name\nDesign\t3d\n");
        assert!(p.notes.iter().any(|n| n.contains("without a heading")), "{:?}", p.notes);
    }

    #[test]
    fn a_task_named_like_a_heading_is_still_a_task() {
        for text in ["Summary\nDesign\n", "Task\t3 days\nDesign\t2 days\n", "Design\tReview\n"] {
            assert!(!read(text).headed, "{text:?}");
        }
        assert!(read("Task Name\nDesign\n").headed);
        assert!(read_pasted("Task Name\n", &ENTRY, US).is_err(), "headings alone paste nothing");
        assert!(read_pasted(" \r\n\t\n", &ENTRY, US).is_err());
        assert!(read_pasted("", &ENTRY, US).is_err());
    }

    /// Review: spreadsheets quote only cells holding a tab, a line break or a quote; a name that
    /// starts with a quote took every row after it into one cell.
    #[test]
    fn a_quote_that_doesnt_close_as_a_spreadsheet_writes_it_is_text() {
        let p = read("\"Draft\t3d\nBuild\t2d\nTest\t1d\n");
        assert_eq!(p.grid.rows, [vec!["\"Draft", "3d"], vec!["Build", "2d"], vec!["Test", "1d"]]);
        let p = read("\"Go live\" party\t2d\n\"Two\nlines\"\t1d\n\"Say \"\"hi\"\"\"\t1d\n");
        assert_eq!(p.grid.rows, [vec!["\"Go live\" party", "2d"], vec!["Two\nlines", "1d"], vec!["Say \"hi\"", "1d"]]);
    }

    /// Review: a paste without headings kept one row more than a plan holds tasks, unsaid.
    #[test]
    fn rows_past_the_task_limit_are_cut_and_said() {
        let text = "x\n".repeat(MAX_TASKS + 5);
        let p = read(&text);
        assert_eq!(p.grid.rows.len(), MAX_TASKS);
        assert!(p.notes.iter().any(|n| n.contains("only the first")), "{:?}", p.notes);
    }

    /// Review: day-first dates were read month first with nothing to tell.
    #[test]
    fn dates_follow_what_they_show_then_the_systems_order() {
        let order = |text: &str, fallback| read_pasted(text, &ENTRY, fallback).unwrap();
        // Dots: day first.
        assert_eq!(order("a\t1d\t03.11.2027\n", US).options.date_order, DateOrder::DayFirst);
        // A day above 12 tells, whatever the system says.
        assert_eq!(order("a\t1d\t03/11/2027\nb\t1d\t25/11/2027\n", US).options.date_order, DateOrder::DayFirst);
        assert_eq!(order("a\t1d\t11/25/2027\n", DateOrder::DayFirst).options.date_order, DateOrder::MonthFirst);
        // Nothing tells: the system's order, and the note says which.
        let p = order("a\t1d\t03/11/2027\n", DateOrder::DayFirst);
        assert_eq!(p.options.date_order, DateOrder::DayFirst);
        assert!(p.notes.iter().any(|n| n.contains("day first")), "{:?}", p.notes);
        let p = order("a\t1d\t03/11/2027\n", US);
        assert!(p.notes.iter().any(|n| n.contains("month first")), "{:?}", p.notes);
        assert!(order("a\t1d\t2027-11-03\n", US).notes.is_empty(), "ISO dates read one way");
    }

    #[test]
    fn copied_rows_read_back_cell_for_cell() {
        let rows: Vec<Vec<String>> = [
            vec!["ID", "Task Name", "Notes"],
            vec!["1", "Say \"hi\"\tthere", "two\nlines"],
            vec!["2", "=HYPERLINK(\"x\")", "-3"],
            vec!["3", "+ plus", ""],
            vec!["4", "\"Quoted\" start", "\""],
        ]
        .iter()
        .map(|r| r.iter().map(|c| c.to_string()).collect())
        .collect();
        let text = to_tsv(&rows);
        assert!(text.contains("'=HYPERLINK"), "a formula stays text in a spreadsheet: {text}");
        assert!(text.contains("\t-3\n"), "a number stays a number: {text}");
        let back = read(&text);
        assert!(back.headed);
        assert_eq!(
            back.grid.rows,
            [
                vec!["1", "Say \"hi\"\tthere", "two\nlines"],
                vec!["2", "=HYPERLINK(\"x\")", "-3"],
                vec!["3", "+ plus"],
                vec!["4", "\"Quoted\" start", "\""]
            ]
        );
    }
}
