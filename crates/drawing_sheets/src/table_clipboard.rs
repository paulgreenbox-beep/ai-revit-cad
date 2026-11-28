//! Bounded spreadsheet clipboard interchange. The range is plain cell text;
//! it carries no workbook formula, formatting, or execution context.

use crate::model::MAX_TEXT_BYTES;

pub const MAX_TABLE_ROWS: usize = 100;
pub const MAX_TABLE_COLUMNS: usize = 32;
pub const MAX_TABLE_CELLS: usize = 2048;
pub const MAX_TABLE_TEXT_BYTES: usize = 128 * 1024;

pub(crate) fn table_shape(cells: &[Vec<String>]) -> Result<(usize, usize), String> {
    let rows = cells.len();
    let columns = cells.first().map_or(0, Vec::len);
    if rows == 0
        || columns == 0
        || rows > MAX_TABLE_ROWS
        || columns > MAX_TABLE_COLUMNS
        || rows * columns > MAX_TABLE_CELLS
    {
        return Err(format!(
            "table range requires 1..={MAX_TABLE_ROWS} rows, 1..={MAX_TABLE_COLUMNS} columns and at most {MAX_TABLE_CELLS} cells"
        ));
    }
    let mut bytes = 0;
    for row in cells {
        if row.len() != columns {
            return Err("table rows must have the same number of cells".into());
        }
        for value in row {
            check_cell(value)?;
            bytes += value.len();
            if bytes > MAX_TABLE_TEXT_BYTES {
                return Err(format!(
                    "table text exceeds the {MAX_TABLE_TEXT_BYTES}-byte limit"
                ));
            }
        }
    }
    Ok((rows, columns))
}

fn check_cell(value: &str) -> Result<(), String> {
    if value.len() > MAX_TEXT_BYTES {
        return Err(format!(
            "table cell exceeds the {MAX_TEXT_BYTES}-byte limit"
        ));
    }
    if value
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n'))
    {
        return Err("table cells contain an unsupported control character".into());
    }
    Ok(())
}

/// Parse a rectangular Excel-style Unicode TSV range without evaluating cells.
/// A doubled quote within a quoted cell is literal and CRLF becomes LF within cells.
pub fn parse_excel_tsv(input: &str) -> Result<Vec<Vec<String>>, String> {
    if input.is_empty() || input.len() > MAX_TABLE_TEXT_BYTES {
        return Err(format!(
            "clipboard requires 1..={MAX_TABLE_TEXT_BYTES} UTF-8 bytes"
        ));
    }
    #[derive(PartialEq, Eq)]
    enum Field {
        Start,
        Plain,
        Quoted,
        Closed,
    }
    let mut chars = input.chars().peekable();
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut field = Field::Start;
    while let Some(mut ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            ch = '\n';
        }
        if field == Field::Quoted {
            if ch != '"' {
                cell.push(ch);
            } else if chars.peek() == Some(&'"') {
                chars.next();
                cell.push('"');
            } else {
                field = Field::Closed;
            }
        } else if matches!(ch, '\t' | '\n') {
            append_cell(&mut row, &mut cell)?;
            if ch == '\n' {
                append_row(&mut rows, &mut row)?;
            }
            field = Field::Start;
        } else if field == Field::Closed {
            return Err("unexpected characters after the closing clipboard quote".into());
        } else if field == Field::Start && ch == '"' {
            field = Field::Quoted;
        } else {
            cell.push(ch);
            field = Field::Plain;
        }
    }
    if field == Field::Quoted {
        return Err("unterminated quoted clipboard cell".into());
    }
    if field != Field::Start || !row.is_empty() {
        append_cell(&mut row, &mut cell)?;
        append_row(&mut rows, &mut row)?;
    }
    table_shape(&rows)?;
    Ok(rows)
}

fn append_cell(row: &mut Vec<String>, cell: &mut String) -> Result<(), String> {
    if row.len() >= MAX_TABLE_COLUMNS {
        return Err(format!(
            "clipboard range exceeds {MAX_TABLE_COLUMNS} columns"
        ));
    }
    check_cell(cell)?;
    row.push(std::mem::take(cell));
    Ok(())
}

fn append_row(rows: &mut Vec<Vec<String>>, row: &mut Vec<String>) -> Result<(), String> {
    if rows.len() >= MAX_TABLE_ROWS || (rows.len() + 1) * row.len() > MAX_TABLE_CELLS {
        return Err(format!(
            "clipboard range exceeds {MAX_TABLE_ROWS} rows or {MAX_TABLE_CELLS} cells"
        ));
    }
    if rows.first().is_some_and(|first| first.len() != row.len()) {
        return Err("table rows must have the same number of cells".into());
    }
    rows.push(std::mem::take(row));
    Ok(())
}

/// Encode the same cell text, retaining explicitly blank rows and columns.
/// Callers pasting into a spreadsheet should invoke its explicit literal-values path.
pub fn to_excel_tsv(cells: &[Vec<String>]) -> Result<String, String> {
    let (_, columns) = table_shape(cells)?;
    let mut text = String::new();
    for (row_index, row) in cells.iter().enumerate() {
        if row_index != 0 {
            text.push_str("\r\n");
        }
        for (column_index, cell) in row.iter().enumerate() {
            if column_index != 0 {
                text.push('\t');
            }
            if (columns == 1 && cell.is_empty()) || cell.contains(['\t', '\n', '"']) {
                text.push('"');
                for ch in cell.chars() {
                    if ch == '"' {
                        text.push('"');
                    }
                    text.push(ch);
                }
                text.push('"');
            } else {
                text.push_str(cell);
            }
        }
    }
    if text.len() > MAX_TABLE_TEXT_BYTES {
        return Err(format!(
            "clipboard encoding exceeds the {MAX_TABLE_TEXT_BYTES}-byte limit"
        ));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreadsheet_clipboard_keeps_rectangular_utf8_cells_and_blanks() {
        let range = "Артикул\tПримечание\t\r\n001\t\"3\tшт.\r\nТекст \"\"А\"\"\"\t=2+2\r\n";
        let cells = parse_excel_tsv(range).unwrap();
        assert_eq!(
            cells,
            [
                ["Артикул", "Примечание", ""],
                ["001", "3\tшт.\nТекст \"А\"", "=2+2"],
            ]
        );
        assert_eq!(
            parse_excel_tsv(&to_excel_tsv(&cells).unwrap()).unwrap(),
            cells
        );
        let one_column = vec![vec!["".into()], vec!["0".into()], vec!["".into()]];
        assert_eq!(
            parse_excel_tsv(&to_excel_tsv(&one_column).unwrap()).unwrap(),
            one_column
        );
    }

    #[test]
    fn spreadsheet_clipboard_refuses_bad_rectangles_and_quotes() {
        assert!(parse_excel_tsv("a\tb\nc").is_err());
        assert!(parse_excel_tsv("\"abc").is_err());
        assert!(parse_excel_tsv("\"a\"b").is_err());
        assert!(parse_excel_tsv("a\u{0000}").is_err());
        assert!(parse_excel_tsv(&"a\t".repeat(MAX_TABLE_COLUMNS)).is_err());
        assert!(parse_excel_tsv(&"a\n".repeat(MAX_TABLE_ROWS + 1)).is_err());
        assert!(parse_excel_tsv(&"a".repeat(MAX_TEXT_BYTES + 1)).is_err());
    }
}
