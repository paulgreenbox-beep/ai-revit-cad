//! Bounded descriptive metadata, never a claim that paper space or XREFs render.
//! Group fields follow Autodesk's DXF LAYOUT/BLOCK/common entity reference.
use crate::{ImportOptions, import_preview};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DxfLayoutMetadata {
    pub name: String,
    pub declared_layout: bool,
    pub entity_count: usize,
    pub rendering_supported: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DxfXrefMetadata {
    pub block_name: String,
    /// Data only. This path must never be opened by metadata extraction.
    pub reference_path: Option<String>,
    pub overlay: bool,
    pub resolved_by_adapter: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DxfMetadata {
    pub acad_version: Option<String>,
    pub declared_insunits: Option<i64>,
    pub layouts: Vec<DxfLayoutMetadata>,
    pub xrefs: Vec<DxfXrefMetadata>,
    pub entity_types: BTreeMap<String, usize>,
    pub model_entity_count: usize,
    pub paper_entity_count: usize,
    pub full_drawing_preserved: bool,
}

/// Reuses the existing strict import preflight, budgets and tag backend. No
/// directory, reference, Document, converter, or user model is opened here.
pub fn metadata_preview(bytes: &[u8], options: &ImportOptions) -> Result<DxfMetadata, String> {
    let _validated = import_preview(bytes, options)?;
    let (_, ascii) = crate::ascii::preflight_ascii(bytes)?;
    let tags = cadcraft_dxf::parse(ascii).map_err(|e| e.to_string())?;
    let sections = cadcraft_dxf::sections(&tags);
    let mut metadata = DxfMetadata {
        acad_version: None, declared_insunits: None, layouts: Vec::new(), xrefs: Vec::new(),
        entity_types: BTreeMap::new(), model_entity_count: 0, paper_entity_count: 0,
        full_drawing_preserved: false,
    };
    let mut layouts = BTreeMap::<String, DxfLayoutMetadata>::new();
    for section in sections {
        match section.name.to_ascii_uppercase().as_str() {
            "HEADER" => {
                for pair in section.tags.windows(2) {
                    if pair[0].code != 9 { continue; }
                    match pair[0].str().as_str() {
                        "$ACADVER" if pair[1].code == 1 => {
                            if metadata.acad_version.replace(pair[1].str()).is_some() { return Err("duplicate DXF version metadata".into()); }
                        }
                        "$INSUNITS" if pair[1].code == 70 => {
                            if metadata.declared_insunits.replace(pair[1].i64()).is_some() { return Err("duplicate DXF units metadata".into()); }
                        }
                        _ => {}
                    }
                }
            }
            "OBJECTS" => for (kind, record) in cadcraft_dxf::records(&section.tags) {
                if kind != "LAYOUT" { continue; }
                // Code 1 also occurs in AcDbPlotSettings. Select AcDbLayout
                // explicitly instead of misreporting a plot configuration.
                let start = record.iter().position(|t| t.code == 100 && t.str() == "AcDbLayout")
                    .ok_or("LAYOUT without AcDbLayout subclass cannot be interpreted")?;
                let name = one_string(&record[start+1..], 1)?.ok_or("LAYOUT name is missing")?;
                let entry = layout_entry(&mut layouts, name)?;
                if entry.declared_layout { return Err("duplicate DXF LAYOUT name".into()); }
                entry.declared_layout = true;
            },
            "BLOCKS" => for (kind, record) in cadcraft_dxf::records(&section.tags) {
                if kind != "BLOCK" { continue; }
                let flags = one_i64(&record, 70)?.unwrap_or(0);
                if flags < 0 { return Err("negative DXF BLOCK flags are invalid".into()); }
                if flags & 12 == 0 { continue; }
                if metadata.xrefs.len() >= 128 { return Err("DXF XREF metadata budget exceeded".into()); }
                metadata.xrefs.push(DxfXrefMetadata {
                    block_name: one_string(&record, 2)?.ok_or("XREF block name missing")?,
                    reference_path: one_string(&record, 1)?, overlay: flags & 8 != 0,
                    resolved_by_adapter: false,
                });
            },
            "ENTITIES" => for (kind, record) in cadcraft_dxf::records(&section.tags) {
                *metadata.entity_types.entry(kind).or_default() += 1;
                let name = one_string(&record, 410)?;
                let paper_flag = one_i64(&record, 67)?;
                if paper_flag.is_some_and(|v| !matches!(v, 0 | 1)) { return Err("invalid DXF space flag".into()); }
                let named_paper = name.as_ref().map(|n| !n.eq_ignore_ascii_case("Model"));
                if let (Some(flag), Some(named)) = (paper_flag, named_paper) {
                    if (flag == 1) != named { return Err("contradictory DXF space flag and layout name".into()); }
                }
                let paper = paper_flag.map(|v| v == 1).or(named_paper).unwrap_or(false);
                if paper { metadata.paper_entity_count += 1; } else { metadata.model_entity_count += 1; }
                let name = name.unwrap_or_else(|| if paper { "<UNNAMED_PAPER_SPACE>" } else { "Model" }.into());
                layout_entry(&mut layouts, name)?.entity_count += 1;
            },
            _ => {}
        }
    }
    metadata.layouts = layouts.into_values().collect();
    Ok(metadata)
}

fn one_string(tags: &[cadcraft_dxf::Tag], code: i32) -> Result<Option<String>, String> {
    let mut selected = tags.iter().filter(|t| t.code == code);
    let value = selected.next().map(|t| t.str());
    if selected.next().is_some() { return Err(format!("ambiguous repeated metadata group {code}")); }
    if value.as_ref().is_some_and(|s| s.trim().is_empty() || s.len() > 4096 || s.contains('\0')) {
        return Err("invalid bounded DXF metadata text".into());
    }
    Ok(value)
}
fn one_i64(tags: &[cadcraft_dxf::Tag], code: i32) -> Result<Option<i64>, String> {
    let mut selected = tags.iter().filter(|t| t.code == code);
    let value = selected.next().map(|t| t.i64());
    if selected.next().is_some() { return Err(format!("ambiguous repeated metadata group {code}")); }
    Ok(value)
}
fn layout_entry(layouts: &mut BTreeMap<String, DxfLayoutMetadata>, name: String) -> Result<&mut DxfLayoutMetadata, String> {
    let key = name.to_lowercase();
    if !layouts.contains_key(&key) && layouts.len() >= 128 { return Err("DXF layout metadata budget exceeded".into()); }
    Ok(layouts.entry(key).or_insert_with(|| DxfLayoutMetadata {
        name, declared_layout: false, entity_count: 0, rendering_supported: false,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(extra: &str, entities: &str) -> Vec<u8> {
        format!("0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1015\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n{extra}0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n0\nEOF\n").into_bytes()
    }
    #[test]
    fn layouts_use_subclass_name_and_external_paths_remain_data() {
        let bytes=fixture("0\nSECTION\n2\nOBJECTS\n0\nLAYOUT\n100\nAcDbPlotSettings\n1\nPrinter\n100\nAcDbLayout\n1\nSheet-A\n0\nENDSEC\n0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nexternal\n70\n12\n1\nC:/private/never-open.dwg\n0\nENDBLK\n0\nENDSEC\n", "0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1000\n21\n0\n0\nTEXT\n67\n1\n410\nSheet-A\n1\nUnrendered\n");
        let value=metadata_preview(&bytes,&ImportOptions::default()).unwrap();
        assert_eq!(value.acad_version.as_deref(),Some("AC1015"));
        assert_eq!(value.declared_insunits,Some(4));
        assert_eq!((value.model_entity_count,value.paper_entity_count),(1,1));
        let sheet=value.layouts.iter().find(|l|l.name=="Sheet-A").unwrap();
        assert!(sheet.declared_layout); assert_eq!(sheet.entity_count,1); assert!(!sheet.rendering_supported);
        assert_eq!(value.xrefs[0].reference_path.as_deref(),Some("C:/private/never-open.dwg"));
        assert!(value.xrefs[0].overlay); assert!(!value.xrefs[0].resolved_by_adapter);
        let preview=import_preview(&bytes,&ImportOptions::default()).unwrap();
        assert!(preview.report.has_critical()); assert!(!preview.can_apply);
    }
    #[test]
    fn layouts_are_not_claimed_for_ambiguous_or_unbounded_input() {
        let bad=fixture("0\nSECTION\n2\nOBJECTS\n0\nLAYOUT\n1\nUnknown-subclass\n0\nENDSEC\n", "");
        assert!(metadata_preview(&bad,&ImportOptions::default()).is_err());
        assert!(metadata_preview(&vec![b' ';8*1024*1024+1],&ImportOptions::default()).is_err());
    }
    #[test]
    fn space_conflicts_and_repeated_flags_fail_instead_of_guessing() {
        for fields in ["67\n0\n410\nSheet-A\n", "67\n1\n410\nModel\n", "67\n0\n67\n1\n"] {
            let bytes=fixture("",&format!("0\nLINE\n8\n0\n{fields}10\n0\n20\n0\n11\n1\n21\n0\n"));
            assert!(metadata_preview(&bytes,&ImportOptions::default()).is_err());
        }
        let bytes=fixture("0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\na\n70\n4\n70\n8\n0\nENDBLK\n0\nENDSEC\n", "");
        assert!(metadata_preview(&bytes,&ImportOptions::default()).is_err());
        let bytes=fixture("0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\na\n70\n-1\n0\nENDBLK\n0\nENDSEC\n", "");
        assert!(metadata_preview(&bytes,&ImportOptions::default()).is_err());
    }
    #[test]
    fn xref_flag_bits_are_distinguished_from_dependent_metadata() {
        for (flags,count,overlay) in [(4,1,false),(8,1,true),(16,0,false),(32,0,false),(64,0,false)] {
            let bytes=fixture(&format!("0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\na\n70\n{flags}\n1\nnot-opened.dwg\n0\nENDBLK\n0\nENDSEC\n"), "");
            let parsed=metadata_preview(&bytes,&ImportOptions::default()).unwrap();
            assert_eq!(parsed.xrefs.len(),count);
            if count==1 { assert_eq!(parsed.xrefs[0].overlay,overlay); }
        }
    }
}
