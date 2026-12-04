use std::collections::VecDeque;
use std::fmt::Write as _;

use super::{clean, markdown_text, BriefMode, BriefOptions, BriefTable};

const MAX_COLUMNS: usize = 12;
const CELL_CHARS: usize = 120;

pub(super) struct Csv {
    columns: Vec<String>,
    pub(super) rows: usize,
    head: Vec<Vec<String>>,
    tail: VecDeque<Vec<String>>,
    first: Option<String>,
    last: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Start,
    Unquoted,
    Quoted,
    Closed,
}

pub(super) fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(super) fn is_csv(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("csv"))
}

pub(super) fn read_csv(bytes: &[u8], max_rows: usize) -> Option<Csv> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut result = Csv {
        columns: Vec::new(),
        rows: 0,
        head: Vec::new(),
        tail: VecDeque::new(),
        first: None,
        last: None,
    };
    let mut header = true;
    let mut add_row = |mut row: Vec<String>| {
        if header {
            result.columns = row;
            header = false;
            return;
        }
        result.rows += 1;
        let first_cell = row.first().cloned();
        if result.rows == 1 {
            result.first.clone_from(&first_cell);
        }
        result.last = first_cell;
        if max_rows == 0 || result.columns.len() > MAX_COLUMNS {
            return;
        }
        // Fit ragged records to the declared header for Markdown previews.
        // The verified CSV remains available in its original form.
        row.resize(result.columns.len(), String::new());
        if result.rows <= max_rows {
            result.head.push(row);
        } else {
            // Once a full table no longer fits, retain the first and latest rows.
            let tail_rows = max_rows.saturating_sub(1).min(5);
            if result.rows == max_rows + 1 {
                let split = result.head.len() - tail_rows;
                result.tail.extend(result.head.drain(split..));
                result.head.truncate(1);
            }
            if tail_rows != 0 {
                if result.tail.len() == tail_rows {
                    result.tail.pop_front();
                }
                result.tail.push_back(row);
            }
        }
    };
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut state = Field::Start;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match (state, ch) {
            (Field::Start, '"') => state = Field::Quoted,
            (Field::Quoted, '"') if chars.next_if_eq(&'"').is_some() => cell.push('"'),
            (Field::Quoted, '"') => state = Field::Closed,
            (Field::Quoted, ch) => cell.push(ch),
            (_, ',') => {
                row.push(std::mem::take(&mut cell));
                state = Field::Start;
            }
            (_, '\r' | '\n') => {
                if ch == '\r' {
                    chars.next_if_eq(&'\n');
                }
                row.push(std::mem::take(&mut cell));
                add_row(std::mem::take(&mut row));
                state = Field::Start;
            }
            (Field::Closed, _) | (Field::Unquoted, '"') => return None,
            (_, ch) => {
                cell.push(ch);
                state = Field::Unquoted;
            }
        }
    }
    if state == Field::Quoted {
        return None;
    }
    if state != Field::Start || !row.is_empty() {
        row.push(cell);
        add_row(row);
    }
    Some(result)
}

pub(super) fn summarize(
    output: &mut String,
    path: &str,
    table: Csv,
    options: &BriefOptions,
    has_series: bool,
) -> BriefTable {
    let agent = options.mode == BriefMode::Agent;
    let name = basename(path);
    let shadow = has_series && name == "chart-data.csv";
    let roster = has_series
        && name != "series.csv"
        && options.max_rows > 0
        && table.rows > options.max_rows
        && (!time_series(&table)
            || table.columns.iter().any(|column| {
                matches!(
                    column.to_ascii_lowercase().as_str(),
                    "id" | "accession" | "cik" | "entity_id" | "loan_id"
                )
            }));
    let inlined = !shadow && !roster && !table.head.is_empty();
    if !shadow && !roster {
        if agent {
            let _ = writeln!(output, "\n## Data: {}\n", markdown_text(path));
        } else {
            output.push_str("\n## Data\n\n");
        }
        let _ = write!(
            output,
            "{} rows × {} columns",
            table.rows,
            table.columns.len()
        );
        if time_series(&table) {
            if let (Some(first), Some(last)) = (&table.first, &table.last) {
                let _ = write!(
                    output,
                    " · {} → {}",
                    display_cell(first, options.mode),
                    display_cell(last, options.mode)
                );
            }
        }
        if !inlined && !table.columns.is_empty() {
            let columns: Vec<_> = table
                .columns
                .iter()
                .map(|name| display_cell(name, options.mode))
                .collect();
            let _ = write!(output, ": {}", columns.join(", "));
        }
        output.push_str("\n\n");
        if inlined {
            write_row(output, &table.columns, options.mode);
            output.push('|');
            for _ in &table.columns {
                output.push_str(" --- |");
            }
            output.push('\n');
            for row in &table.head {
                write_row(output, row, options.mode);
            }
            let omitted = table.rows - table.head.len() - table.tail.len();
            if omitted > 0 {
                let _ = write!(output, "| … {omitted} rows omitted … |");
                for _ in table.columns.iter().skip(1) {
                    output.push_str(" |");
                }
                output.push('\n');
            }
            for row in &table.tail {
                write_row(output, row, options.mode);
            }
        }
    }
    BriefTable {
        path: agent.then(|| path.to_owned()),
        rows: table.rows,
        columns: if agent {
            table.columns
        } else {
            table
                .columns
                .iter()
                .map(|column| clean(column, options.mode))
                .collect()
        },
        inlined,
    }
}

fn time_series(table: &Csv) -> bool {
    table.columns.first().is_some_and(|name| {
        matches!(
            name.to_ascii_lowercase().as_str(),
            "date" | "period" | "month" | "week" | "year"
        )
    }) || [&table.first, &table.last].iter().all(|value| {
        value.as_deref().is_some_and(|value| {
            let bytes = value.as_bytes();
            bytes
                .get(..4)
                .is_some_and(|year| year.iter().all(u8::is_ascii_digit))
                && bytes.get(4) == Some(&b'-')
                && bytes
                    .get(5..7)
                    .is_some_and(|month| month.iter().all(u8::is_ascii_digit))
        })
    })
}

fn write_row(output: &mut String, cells: &[String], mode: BriefMode) {
    output.push('|');
    for cell in cells {
        let _ = write!(output, " {} |", display_cell(cell, mode));
    }
    output.push('\n');
}

fn display_cell(cell: &str, mode: BriefMode) -> String {
    let text = clean(cell, mode);
    if let Some((cut, _)) = text.char_indices().nth(CELL_CHARS) {
        format!("{}…", markdown_text(&text[..cut]))
    } else {
        markdown_text(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_quoted_cells_bom_crlf_and_ragged_records() {
        let csv = read_csv("\u{feff}date,note,n\r\n2026-01,\"line 1,\nline \"\"2\"\"\",0001\r\n2026-02,short\r\n2026-03,last,1,spare\n".as_bytes(), 6).unwrap();
        assert_eq!(csv.columns, ["date", "note", "n"]);
        assert_eq!(csv.rows, 3);
        assert_eq!(csv.head[0], ["2026-01", "line 1,\nline \"2\"", "0001"]);
        assert_eq!(csv.head[1], ["2026-02", "short", ""]);
        assert_eq!(csv.head[2], ["2026-03", "last", "1"]);
        assert_eq!(read_csv(b"a,b\n", 12).unwrap().rows, 0);
        assert!(read_csv(b"", 12).unwrap().columns.is_empty());
        assert!(read_csv(b"a,b\n\xff", 12).is_none());
        assert!(read_csv(b"a,b\n\"unterminated", 12).is_none());
    }

    #[test]
    fn wide_tables_have_counts_and_no_rows_in_markdown() {
        let csv = read_csv(b"a,b,c,d,e,f,g,h,i,j,k,l,m\npreview\n", 12).unwrap();
        let mut markdown = String::new();
        let facts = summarize(
            &mut markdown,
            "wide.csv",
            csv,
            &BriefOptions::default(),
            false,
        );
        assert!(!facts.inlined);
        assert!(markdown.contains("1 rows × 13 columns"));
        assert!(!markdown.contains("preview"));
    }
}
