//! Revision-bound editing of one native DWG table in the isolated MSS pilot.
use crate::cad_2d::dwg::dwg_frame_format::FrameSheet;
use std::collections::BTreeSet;

pub(crate) type Cells = Vec<Vec<String>>;

pub(crate) struct DwgGrid {
    pub sheet: FrameSheet,
    pub table: String,
    pub epoch: u64,
    pub revision: u64,
    pub cells: Cells,
    source_cells: Cells,
    undo: Vec<Cells>,
    redo: Vec<Cells>,
    operations: BTreeSet<String>,
}

impl DwgGrid {
    pub fn new(sheet: FrameSheet, table: String, epoch: u64, cells: Cells) -> Self {
        Self { sheet, table, epoch, revision: 1, source_cells: cells.clone(), cells,
            undo: Vec::new(), redo: Vec::new(), operations: BTreeSet::new() }
    }

    pub fn ids(&self) -> Option<(u64, u64)> {
        Some((u64::from_str_radix(&self.sheet.space_handle, 16).ok()?,
              u64::from_str_radix(&self.table, 16).ok()?))
    }

    pub fn edited(&self) -> bool { self.cells != self.source_cells }

    pub fn matches_source(&self, sheet: &FrameSheet, table: &str, cells: &Cells) -> bool {
        self.sheet.source == sheet.source && self.sheet.sha256 == sheet.sha256
            && self.sheet.space_handle == sheet.space_handle && self.sheet.format == sheet.format
            && self.table == table && self.source_cells == *cells
    }

    pub fn replace(&mut self, cells: Cells, operation: String) -> Result<(), &'static str> {
        if self.operations.contains(&operation) { return Err("OPERATION_ID_ALREADY_APPLIED"); }
        if self.operations.len() >= 64 { return Err("OPERATION_LIMIT"); }
        if self.cells.len() != cells.len() || self.cells.iter().zip(&cells).any(|(old, new)| old.len() != new.len()) {
            return Err("TARGET_SHAPE_MISMATCH");
        }
        // The writer encodes line breaks. Arbitrary MTEXT controls are outside the pilot.
        if cells.iter().flatten().any(|cell| cell.contains(['\\', '{', '}']) || cell.chars().any(|ch| ch != '\n' && ch.is_control())) {
            return Err("DWG_UNSUPPORTED_CELL_TEXT");
        }
        if cells == self.cells { return Err("NO_TABLE_CHANGE"); }
        let revision = self.revision.checked_add(1).ok_or("REVISION_EXHAUSTED")?;
        self.undo.push(std::mem::replace(&mut self.cells, cells));
        self.redo.clear();
        self.operations.insert(operation);
        self.revision = revision;
        Ok(())
    }

    pub fn step(&mut self, redo: bool) -> bool {
        let Some(revision) = self.revision.checked_add(1) else { return false; };
        let (source, target) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some(cells) = source.pop() else { return false; };
        target.push(std::mem::replace(&mut self.cells, cells));
        self.revision = revision;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cad_2d::dwg::dwg_frame_format::DwgFrameFormat;

    #[test]
    fn dwg_grid_is_revision_bound_and_reversible() {
        let sheet = FrameSheet { source: "in.dwg".into(), sha256: String::new(),
            space_handle: "1576".into(), format: DwgFrameFormat::A3 };
        let old = vec![vec!["Старая".into(), "".into()]];
        let new = vec![vec!["0012".into(), "=1+2".into()]];
        let mut grid = DwgGrid::new(sheet, "15EA".into(), 4, old.clone());
        assert_eq!(grid.replace(new.clone(), "one".into()), Ok(()));
        assert!(grid.edited());
        assert_eq!(grid.replace(old.clone(), "one".into()), Err("OPERATION_ID_ALREADY_APPLIED"));
        assert_eq!(grid.replace(vec![vec!["текст\\P".into(), "".into()]], "bad".into()), Err("DWG_UNSUPPORTED_CELL_TEXT"));
        assert!(grid.step(false));
        assert_eq!(grid.cells, old);
        assert!(!grid.edited());
        assert!(grid.step(true));
        assert_eq!(grid.cells, new);
        assert_eq!(grid.revision, 4);
    }

    #[test]
    fn dwg_grid_retains_edits_only_for_the_same_source_and_checks_actual_dirty_content() {
        let sheet = FrameSheet { source: "in.dwg".into(), sha256: "original".into(),
            space_handle: "1576".into(), format: DwgFrameFormat::A3 };
        let old = vec![vec!["Старая".into()]];
        let new = vec![vec!["Новая".into()]];
        let mut grid = DwgGrid::new(sheet.clone(), "15EA".into(), 4, old.clone());
        assert_eq!(grid.replace(new.clone(), "first".into()), Ok(()));
        assert!(grid.matches_source(&sheet, "15EA", &old));
        assert!(!grid.matches_source(&sheet, "15EA", &new));
        assert!(!grid.matches_source(&sheet, "15EB", &old));
        let replacement = FrameSheet { sha256: "replacement".into(), ..sheet };
        assert!(!grid.matches_source(&replacement, "15EA", &old));
        assert_eq!(grid.replace(old, "second".into()), Ok(()));
        assert!(!grid.edited());
        assert!(grid.step(false));
        assert!(grid.edited());
        assert_eq!(grid.cells, new);
    }
}
