//! Bounded, planar projection of the worker's ACAD_TABLE cell payload.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const UNSUPPORTED_TABLE_CONTENT: &str = "UNSUPPORTED_TABLE_CONTENT";
const MAX_TABLE_CELLS: usize = 8_192;
const MAX_TABLE_LABELS: usize = 4_096;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableContent {
    position: [f64; 3],
    normal: [f64; 3],
    horizontal_direction: Option<[f64; 3]>,
    rotation: Option<f64>,
    scales: Option<[f64; 3]>,
    flow_direction: Option<u8>,
    pub row_count: usize,
    pub column_count: usize,
    pub rows: Vec<TableRow>,
    pub columns: Vec<TableColumn>,
    #[serde(default)]
    pub merged_ranges: Vec<MergedRange>,
    pub content_complete: bool,
    #[serde(default)]
    pub content_issues: Vec<String>,
    style: Option<TableFormat>,
    style_override: Option<TableFormat>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRow {
    pub height: f64,
    pub cells: Vec<TableCell>,
    style: Option<TableFormat>,
    style_override: Option<TableFormat>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableColumn {
    pub width: f64,
    style: Option<TableFormat>,
    style_override: Option<TableFormat>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCell {
    pub contents: Vec<CellContent>,
    #[serde(flatten)]
    effective: TableFormat,
    style: Option<TableFormat>,
    style_override: Option<TableFormat>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellContent {
    pub kind: CellKind,
    pub text: Option<String>,
    pub plain_text: Option<String>,
    pub formatted_text: Option<String>,
    format: Option<TableFormat>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CellKind { Value, Block, Field, Unsupported }

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TableFormat {
    alignment: Option<u8>,
    text_height: Option<f64>,
    text_style: Option<String>,
    text_style_handle: Option<String>,
    font: Option<String>,
    big_font: Option<String>,
    rotation: Option<f64>,
    horizontal_margin: Option<f64>,
    vertical_margin: Option<f64>,
    right_margin: Option<f64>,
    bottom_margin: Option<f64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedRange {
    pub top_row: usize,
    pub left_column: usize,
    pub bottom_row: usize,
    pub right_column: usize,
}

pub fn parse_table(geometry: &Value) -> Result<TableContent, &'static str> {
    let table: TableContent = serde_json::from_value(geometry.clone())
        .map_err(|_| UNSUPPORTED_TABLE_CONTENT)?;
    if table.row_count == 0 || table.column_count == 0
        || table.row_count.saturating_mul(table.column_count) > MAX_TABLE_CELLS
        || table.row_count != table.rows.len() || table.column_count != table.columns.len()
        || table.rows.iter().any(|row| row.cells.len() != table.column_count)
        || !table.position.iter().all(|v| v.is_finite() && v.abs() <= 1.0e12)
        || table.normal.iter().zip([0.0, 0.0, 1.0]).any(|(v, target)| (*v - target).abs() > 1.0e-9)
    {
        return Err(UNSUPPORTED_TABLE_CONTENT);
    }
    Ok(table)
}

impl TableContent {
    /// Values for spreadsheet interchange. Complex cell objects are not
    /// silently replaced by empty strings.
    pub fn plain_cells(&self) -> Result<Vec<Vec<String>>, &'static str> {
        if !self.merged_ranges.is_empty() {
            return Err(UNSUPPORTED_TABLE_CONTENT);
        }
        self.rows.iter().map(|row| {
            row.cells.iter().map(|cell| match cell.contents.as_slice() {
                [] => Ok(String::new()),
                [value] if value.kind == CellKind::Value => Ok(value.plain_text.as_ref()
                    .or(value.text.as_ref()).or(value.formatted_text.as_ref()).cloned().unwrap_or_default()),
                _ => Err(UNSUPPORTED_TABLE_CONTENT),
            }).collect()
        }).collect()
    }

    pub fn cell_counts(&self) -> (usize, usize, usize, usize) {
        let mut result = (0, 0, 0, 0);
        for content in self.rows.iter().flat_map(|row| &row.cells).flat_map(|cell| &cell.contents) {
            match content.kind {
                CellKind::Value => result.0 += usize::from(content.formatted_text.as_ref().or(content.text.as_ref()).is_some_and(|s| !s.is_empty())),
                CellKind::Block => result.1 += 1,
                CellKind::Field => result.2 += 1,
                CellKind::Unsupported => result.3 += 1,
            }
        }
        result
    }
}

struct Grid {
    x: Vec<f64>,
    y: Vec<f64>,
    merged: Vec<Option<MergedRange>>,
    angle: f64,
    scale: f64,
    row_direction: f64,
}

impl Grid {
    fn new(table: &TableContent) -> Result<Self, &'static str> {
        fn offsets(values: impl Iterator<Item = f64>) -> Result<Vec<f64>, &'static str> {
            let mut result = vec![0.0];
            for step in values {
                let end = result.last().copied().unwrap_or(0.0) + step;
                if !step.is_finite() || step <= 0.0 || !end.is_finite() || end > 1.0e9 {
                    return Err(UNSUPPORTED_TABLE_CONTENT);
                }
                result.push(end);
            }
            Ok(result)
        }
        let x = offsets(table.columns.iter().map(|column| column.width))?;
        let y = offsets(table.rows.iter().map(|row| row.height))?;
        let [sx, sy, _] = table.scales.unwrap_or([1.0; 3]);
        if !sx.is_finite() || sx <= 0.0 || !sy.is_finite() || (sx - sy).abs() > 1.0e-7 * sx {
            return Err(UNSUPPORTED_TABLE_CONTENT);
        }
        let horizontal = table.horizontal_direction.and_then(|[x, y, z]| {
            (x.is_finite() && y.is_finite() && x.hypot(y) > 1.0e-10 && z.abs() <= 1.0e-9)
                .then(|| y.atan2(x))
        });
        let angle = horizontal.filter(|v| v.abs() > 1.0e-9).or(table.rotation).unwrap_or(0.0);
        if !angle.is_finite() {
            return Err(UNSUPPORTED_TABLE_CONTENT);
        }
        let mut merged = vec![None; table.row_count * table.column_count];
        for &range in &table.merged_ranges {
            if range.top_row > range.bottom_row || range.left_column > range.right_column
                || range.bottom_row >= table.row_count || range.right_column >= table.column_count
            {
                return Err(UNSUPPORTED_TABLE_CONTENT);
            }
            for row in range.top_row..=range.bottom_row {
                for col in range.left_column..=range.right_column {
                    if merged[row * table.column_count + col].replace(range).is_some() {
                        return Err(UNSUPPORTED_TABLE_CONTENT);
                    }
                }
            }
        }
        let row_direction = if table.flow_direction == Some(1) { 1.0 } else { -1.0 };
        Ok(Self { x, y, merged, angle, scale: sx, row_direction })
    }

    fn point(&self, table: &TableContent, x: f64, down: f64) -> [f64; 3] {
        let (sin, cos) = self.angle.sin_cos();
        [table.position[0] + self.scale * (cos * x - sin * down * self.row_direction),
         table.position[1] + self.scale * (sin * x + cos * down * self.row_direction), table.position[2]]
    }

    fn range(&self, table: &TableContent, row: usize, column: usize) -> MergedRange {
        self.merged[row * table.column_count + column].unwrap_or(MergedRange {
            top_row: row, left_column: column, bottom_row: row, right_column: column,
        })
    }
}

pub(super) struct TableText {
    pub row: u32,
    pub column: u32,
    pub geometry: Value,
    pub bounds: [[f64; 3]; 4],
}

pub(super) fn table_labels(geometry: &Value) -> Result<Vec<TableText>, &'static str> {
    let table = parse_table(geometry)?;
    let grid = Grid::new(&table)?;
    let mut labels = Vec::new();
    for (row_index, row) in table.rows.iter().enumerate() {
        for (column_index, cell) in row.cells.iter().enumerate() {
            let rect = grid.range(&table, row_index, column_index);
            if rect.top_row != row_index || rect.left_column != column_index { continue }
            let column = &table.columns[column_index];
            // Multi-content cells are preserved in the raw DTO. Their layout
            // requires per-content offsets absent from the pinned reader.
            let [content] = cell.contents.as_slice() else { continue };
            if content.kind != CellKind::Value { continue }
            let Some(text) = content.formatted_text.as_deref().filter(|v| !v.is_empty())
                .or(content.plain_text.as_deref().filter(|v| !v.is_empty())).or(content.text.as_deref())
                .filter(|text| !text.trim().is_empty()) else { continue };
            let formats = [Some(&cell.effective), content.format.as_ref(), cell.style_override.as_ref(), cell.style.as_ref(),
                row.style_override.as_ref(), row.style.as_ref(), column.style_override.as_ref(),
                column.style.as_ref(), table.style_override.as_ref(), table.style.as_ref()];
            let value = |field: fn(&TableFormat) -> Option<f64>| {
                formats.iter().flatten().find_map(|format| field(format)).filter(|v| v.is_finite())
            };
            let name = |field: fn(&TableFormat) -> Option<&String>| {
                formats.iter().flatten().find_map(|format| field(format))
            };
            let left = grid.x[rect.left_column];
            let right = grid.x[rect.right_column + 1];
            let top = grid.y[rect.top_row];
            let bottom = grid.y[rect.bottom_row + 1];
            let Some(height) = value(|f| f.text_height).filter(|height| *height > 0.0) else { continue };
            // The fallback preview font needs room to separate the ink from
            // a cell border, including in files with an inch-sized default
            // margin stored in a millimetre paper space.
            let margin = |size: Option<f64>, dim: f64| size.unwrap_or_default().max(height * 0.4).min(dim * 0.4);
            let horizontal = value(|f| f.horizontal_margin);
            let vertical = value(|f| f.vertical_margin);
            let (left, right) = (left + margin(horizontal, right - left), right -
                margin(value(|f| f.right_margin).filter(|v| *v > 0.0).or(horizontal), right - left));
            let (top, bottom) = (top + margin(vertical, bottom - top), bottom -
                margin(value(|f| f.bottom_margin).filter(|v| *v > 0.0).or(vertical), bottom - top));
            let alignment = formats.iter().flatten().find_map(|f| f.alignment)
                .filter(|value| (1..=9).contains(value)).unwrap_or(5);
            let x = match (alignment - 1) % 3 {
                0 => left,
                2 => right,
                _ => (left + right) * 0.5,
            };
            let (upper, lower) = if grid.row_direction < 0.0 { (top, bottom) } else { (bottom, top) };
            let down = match (alignment - 1) / 3 {
                0 => upper,
                2 => lower,
                _ => (top + bottom) * 0.5,
            };
            if labels.len() == MAX_TABLE_LABELS { return Err(UNSUPPORTED_TABLE_CONTENT) }
            let bounds = [(left,top),(right,top),(right,bottom),(left,bottom)]
                .map(|(u,v)| grid.point(&table,u,v));
            labels.push(TableText { row: row_index as u32, column: column_index as u32, bounds, geometry: json!({
                "position":grid.point(&table,x,down),"normal":[0,0,1],"attachmentPoint":alignment,
                "height":height*grid.scale,"rotation":grid.angle+value(|f|f.rotation).unwrap_or(0.0),
                "text":text,"rawCellText":content.text,"plainText":content.plain_text,
                "style":name(|f|f.text_style.as_ref()),"styleHandle":name(|f|f.text_style_handle.as_ref()),
                "font":name(|f|f.font.as_ref()),"bigFont":name(|f|f.big_font.as_ref())
            }) });
        }
    }

    Ok(labels)
}

/// Canonical cell boundary segments, excluding edges inside a merged cell.
pub(super) fn table_segments(geometry: &Value) -> Result<Vec<[[f64; 3]; 2]>, &'static str> {
    let table = parse_table(geometry)?;
    let grid = Grid::new(&table)?;
    let point = |column, row| grid.point(&table, grid.x[column], grid.y[row]);
    let mut result = Vec::new();
    for row in 0..=table.row_count {
        for column in 0..table.column_count {
            let merged = row > 0 && row < table.row_count
                && grid.range(&table, row - 1, column).bottom_row >= row;
            if !merged {
                result.push([point(column, row), point(column + 1, row)]);
            }
        }
    }
    for column in 0..=table.column_count {
        for row in 0..table.row_count {
            let merged = column > 0 && column < table.column_count
                && grid.range(&table, row, column - 1).right_column >= column;
            if !merged {
                result.push([point(column, row), point(column, row + 1)]);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn millimetre_table_leaves_space_between_ink_and_cell_edges() {
        let packet = json!({"position":[190,174,0],"normal":[0,0,1],"flowDirection":0,
            "rowCount":1,"columnCount":1,"columns":[{"width":8}],
            "rows":[{"height":8,"cells":[{"contents":[{"kind":"value","text":"Поз.","plainText":"Поз."}],
                "alignment":1,"textHeight":2.5,"styleOverride":{"horizontalMargin":0.06,"verticalMargin":0.06}}]}],
            "contentComplete":true});
        let cell = table_labels(&packet).unwrap().pop().unwrap();
        assert_eq!(cell.geometry["position"], json!([191.0,173.0,0.0]));
        assert_eq!(cell.geometry["height"], 2.5);
        assert_eq!(cell.bounds, [[191.0,173.0,0.0],[197.0,173.0,0.0],[197.0,167.0,0.0],[191.0,167.0,0.0]]);
    }

    #[test]
    fn merged_cells_keep_one_label_and_omit_the_internal_border() {
        let packet = json!({"position":[10,20,0],"normal":[0,0,1],
            "rowCount":1,"columnCount":2,"columns":[{"width":10},{"width":20}],
            "rows":[{"height":8,"cells":[{"contents":[{"kind":"value","text":"Пример",
                "format":{"textHeight":2.5,"alignment":5}}]},{"contents":[]}]}],
            "mergedRanges":[{"topRow":0,"leftColumn":0,"bottomRow":0,"rightColumn":1}],
            "contentComplete":true});
        let labels = table_labels(&packet).unwrap();
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].geometry["position"], json!([25.0,16.0,0.0]));
        assert_eq!(labels[0].geometry["text"], "Пример");
        let lines = table_segments(&packet).unwrap();
        assert_eq!(lines.len(), 6);
        assert!(!lines.contains(&[[20.0,20.0,0.0],[20.0,12.0,0.0]]));
    }

    #[test]
    fn missing_grid_refuses_explicitly() {
        let error = parse_table(&json!({"position":[0,0,0]})).unwrap_err();
        assert_eq!(error, UNSUPPORTED_TABLE_CONTENT);
    }
}
