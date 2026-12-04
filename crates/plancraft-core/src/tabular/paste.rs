//! Rows pasted from a spreadsheet, and rows copied for one: the tab-separated text Excel,
//! LibreOffice Calc and Google Sheets put on the clipboard (a cell holding a tab, a line break or
//! a quote is quoted, with doubled quotes inside).

use super::{Field, Grid, ImportOptions, Limits, guess_columns, guess_date_order, heading_key};

/// Pasted text read as a worksheet, with the field each column holds.
#[derive(Clone, Debug, Default)]
pub struct Pasted {
    pub grid: Grid,
    pub options: ImportOptions,
    /// Whether the first row was a heading row (columns matched by heading, not by position).
    pub headed: bool,
    /// What reading left out (rows or cells past the limits).
    pub notes: Vec<String>,
}

/// Reads pasted text. When its first row is a heading row (it names the task name column and at
/// least one other field, or it is a single "Name" or "Task Name" cell), the columns are matched
/// by heading, as an import does. Otherwise every row is data and the columns hold `positional`
/// in order (the task table's columns from Task Name on, `None` for one whose values can't be
/// pasted; the first column holds the names when `positional` names none).
pub fn read_pasted(text: &str, positional: &[Option<Field>]) -> Result<Pasted, String> {
    let mut limits = Limits::default();
    let rows = crate::guard::catch("reading pasted cells", || super::csv::rows(text, '\t', &mut limits))
        .map_err(|p| format!("PlanCraft hit an internal error reading the pasted cells ({})", p.message))?;
    let notes = limits.into_notes().into_iter().map(|n| n.replace("the file holds", "the pasted text holds")).collect();
    let Some(first) = rows.first() else { return Err("there are no cells to paste".to_string()) };
    if is_heading_row(first) {
        let grid = Grid::from_rows(rows);
        if grid.rows.is_empty() {
            return Err("there are only headings to paste, no rows".to_string());
        }
        let options = ImportOptions::guess(&grid, "");
        return Ok(Pasted { grid, options, headed: true, notes });
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut columns: Vec<Option<Field>> = positional.iter().copied().take(width).collect();
    columns.resize(width, None);
    if !columns.contains(&Some(Field::Name))
        && let Some(c) = columns.first_mut()
    {
        *c = Some(Field::Name);
    }
    let headers = columns.iter().map(|c| c.map_or_else(String::new, |f| f.label().to_string())).collect();
    let grid = Grid { headers, rows };
    let date_order = guess_date_order(&grid, &columns);
    Ok(Pasted { grid, options: ImportOptions { columns, date_order, name: String::new() }, headed: false, notes })
}

/// Whether a first pasted row holds headings rather than a task.
fn is_heading_row(cells: &[String]) -> bool {
    let fields = guess_columns(cells);
    let named = fields.contains(&Some(Field::Name));
    let recognised = fields.iter().flatten().count();
    let filled: Vec<&String> = cells.iter().filter(|c| !c.trim().is_empty()).collect();
    match filled.as_slice() {
        [only] => named && matches!(heading_key(only).as_str(), "name" | "taskname"),
        _ => named && recognised >= 2,
    }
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

    #[test]
    fn a_list_of_names_is_a_task_per_line() {
        let p = read_pasted("Design\r\nBuild, test and ship\r\n\r\nLaunch\r\n", &ENTRY).unwrap();
        assert!(!p.headed);
        assert_eq!(p.grid.rows, [vec!["Design"], vec!["Build, test and ship"], vec!["Launch"]]);
        assert_eq!(p.options.columns, [Some(Field::Name)]);
    }

    #[test]
    fn headings_match_columns_by_name() {
        let p = read_pasted("Task Name\tOwner\tDays\nDesign\tAna\t3\n", &ENTRY).unwrap();
        assert!(p.headed);
        assert_eq!(p.options.columns, [Some(Field::Name), Some(Field::Resources), Some(Field::Duration)]);
        assert_eq!(p.grid.rows, [vec!["Design", "Ana", "3"]]);
    }

    #[test]
    fn rows_without_headings_follow_the_table_columns() {
        let p = read_pasted("Design\t3 days\nBuild\t5d\tMon 11/16/26\n", &ENTRY).unwrap();
        assert!(!p.headed);
        assert_eq!(p.options.columns, [Some(Field::Name), Some(Field::Duration), Some(Field::Start)]);
        // A column the table can't paste into is left out; with no name column, the first holds names.
        let p = read_pasted("a\tb\n", &[None, Some(Field::Notes)]).unwrap();
        assert_eq!(p.options.columns, [Some(Field::Name), Some(Field::Notes)]);
    }

    #[test]
    fn a_task_named_like_a_heading_is_still_a_task() {
        for text in ["Summary\nDesign\n", "Task\t3 days\nDesign\t2 days\n", "Design\tReview\n"] {
            assert!(!read_pasted(text, &ENTRY).unwrap().headed, "{text:?}");
        }
        assert!(read_pasted("Task Name\nDesign\n", &ENTRY).unwrap().headed);
        assert!(read_pasted("Task Name\n", &ENTRY).is_err(), "headings alone paste nothing");
        assert!(read_pasted(" \r\n\t\n", &ENTRY).is_err());
        assert!(read_pasted("", &ENTRY).is_err());
    }

    #[test]
    fn copied_rows_read_back_cell_for_cell() {
        let rows: Vec<Vec<String>> = [
            vec!["ID", "Task Name", "Notes"],
            vec!["1", "Say \"hi\"\tthere", "two\nlines"],
            vec!["2", "=HYPERLINK(\"x\")", "-3"],
            vec!["3", "+ plus", ""],
        ]
        .iter()
        .map(|r| r.iter().map(|c| c.to_string()).collect())
        .collect();
        let text = to_tsv(&rows);
        assert!(text.contains("'=HYPERLINK"), "a formula stays text in a spreadsheet: {text}");
        assert!(text.contains("\t-3\n"), "a number stays a number: {text}");
        let back = read_pasted(&text, &ENTRY).unwrap();
        assert!(back.headed);
        assert_eq!(
            back.grid.rows,
            [vec!["1", "Say \"hi\"\tthere", "two\nlines"], vec!["2", "=HYPERLINK(\"x\")", "-3"], vec!["3", "+ plus"]]
        );
    }
}
