use crate::{SheetsError, SheetsResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::cell::RefCell;
use std::fmt;
use std::sync::Arc;

pub const MAX_FONT_FACES: usize = 4;
pub const MAX_FONT_FACE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FONT_SET_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_FONT_CIDS_PER_FACE: usize = 65_534;

/// One caller-supplied, licensed TrueType font face. The expected digest pins
/// the exact bytes before the face is admitted to a FontSet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFaceInput {
    pub id: String,
    pub bytes: Vec<u8>,
    pub face_index: u32,
    pub expected_sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontEmbeddingPermission {
    Installable,
    PreviewAndPrint,
    Editable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FontFaceManifest {
    pub id: String,
    pub sha256: String,
    pub face_index: u32,
    pub units_per_em: u16,
    pub glyph_count: u16,
    pub fs_type: u16,
    pub permission: FontEmbeddingPermission,
}

#[derive(Clone)]
struct FontFace {
    id: String,
    bytes: Arc<[u8]>,
    face_index: u32,
}

/// A bounded, explicitly supplied set of embeddable TrueType fonts.
pub struct FontSet {
    faces: Vec<FontFace>,
    manifest: Vec<FontFaceManifest>,
    fingerprint: String,
}

/// Measures the same simple-scalar layout used by the PDF writer.
#[derive(Clone, Copy, Debug)]
pub struct TextBoundsEm {
    pub advance: f64,
    pub min_y: f64,
    pub max_y: f64,
}

impl fmt::Debug for FontSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontSet")
            .field("manifest", &self.manifest)
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

impl FontSet {
    pub fn measure_text(&self, text: &str) -> Option<TextBoundsEm> {
        let catalog = FontCatalog::new(self).ok()?;
        let layout = catalog.layout(text).ok()?;
        Some(TextBoundsEm { advance: layout.advance_em, min_y: layout.min_y_em, max_y: layout.max_y_em })
    }

    pub fn new(inputs: Vec<FontFaceInput>) -> SheetsResult<Self> {
        if inputs.is_empty() || inputs.len() > MAX_FONT_FACES {
            return Err(font_invalid("fonts", "font set must contain 1 to 4 faces"));
        }
        let mut total_bytes = 0usize;
        let mut ids = std::collections::BTreeSet::new();
        let mut faces = Vec::with_capacity(inputs.len());
        let mut manifest = Vec::with_capacity(inputs.len());
        for (index, input) in inputs.into_iter().enumerate() {
            if input.id.is_empty()
                || input.id.len() > 64
                || !input.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                || !ids.insert(input.id.clone())
            {
                return Err(font_invalid(
                    &format!("fonts[{index}].id"),
                    "font ID must be unique bounded ASCII letters, digits, '_' or '-'",
                ));
            }
            if input.bytes.is_empty() || input.bytes.len() > MAX_FONT_FACE_BYTES {
                return Err(font_invalid(
                    &format!("fonts[{index}].bytes"),
                    "font face must contain 1 to 16 MiB",
                ));
            }
            total_bytes = total_bytes
                .checked_add(input.bytes.len())
                .ok_or_else(|| font_limit("font byte count overflow"))?;
            if total_bytes > MAX_FONT_SET_BYTES {
                return Err(font_limit("font set exceeds 32 MiB"));
            }
            if input.face_index != 0 || input.bytes.get(..4) == Some(b"ttcf") {
                return Err(font_invalid(
                    &format!("fonts[{index}].bytes"),
                    "font collections and nonzero face indices cannot be embedded as an unchanged FontFile2",
                ));
            }
            if input.bytes.get(..4) != Some(&[0, 1, 0, 0]) {
                return Err(font_invalid(
                    &format!("fonts[{index}].bytes"),
                    "only standalone sfnt TrueType files can be embedded",
                ));
            }
            if !valid_sha256(&input.expected_sha256) {
                return Err(font_invalid(
                    &format!("fonts[{index}].expected_sha256"),
                    "expected font digest must be 64 lowercase hexadecimal characters",
                ));
            }
            let sha256 = format!("{:x}", Sha256::digest(&input.bytes));
            if sha256 != input.expected_sha256 {
                return Err(font_invalid(
                    &format!("fonts[{index}].bytes"),
                    "font bytes do not match the caller-supplied SHA-256",
                ));
            }
            let face = ttf_parser::Face::parse(&input.bytes, input.face_index).map_err(|_| {
                font_invalid(
                    &format!("fonts[{index}].bytes"),
                    "font face is not a valid TrueType face",
                )
            })?;
            if face.tables().glyf.is_none() || face.is_variable() {
                return Err(font_invalid(
                    &format!("fonts[{index}].bytes"),
                    "only static TrueType glyf-outline faces are supported",
                ));
            }
            let os2 = face
                .table_data(ttf_parser::Tag::from_bytes(b"OS/2"))
                .ok_or_else(|| font_invalid(&format!("fonts[{index}].bytes"), "OS/2 embedding flags are required"))?;
            let fs_type = u16::from_be_bytes(
                os2.get(8..10)
                    .ok_or_else(|| font_invalid(&format!("fonts[{index}].bytes"), "OS/2 embedding flags are truncated"))?
                    .try_into()
                    .map_err(|_| font_invalid(&format!("fonts[{index}].bytes"), "OS/2 embedding flags are invalid"))?,
            );
            if fs_type & !0x030E != 0 {
                return Err(font_invalid(
                    &format!("fonts[{index}].bytes"),
                    "font sets reserved OS/2 fsType bits",
                ));
            }
            let permission = match face.permissions() {
                Some(ttf_parser::os2::Permissions::Installable) => FontEmbeddingPermission::Installable,
                Some(ttf_parser::os2::Permissions::PreviewAndPrint) => FontEmbeddingPermission::PreviewAndPrint,
                Some(ttf_parser::os2::Permissions::Editable) => FontEmbeddingPermission::Editable,
                Some(ttf_parser::os2::Permissions::Restricted) => {
                    return Err(font_invalid(
                        &format!("fonts[{index}].bytes"),
                        "font license flags prohibit embedding",
                    ));
                }
                None => {
                    return Err(font_invalid(
                        &format!("fonts[{index}].bytes"),
                        "font OS/2 embedding permission is malformed",
                    ));
                }
            };
            if !face.is_outline_embedding_allowed() {
                return Err(font_invalid(
                    &format!("fonts[{index}].bytes"),
                    "font license flags prohibit outline embedding",
                ));
            }
            let units_per_em = face.units_per_em();
            let glyph_count = face.number_of_glyphs();
            if units_per_em == 0 || glyph_count == 0 {
                return Err(font_invalid(
                    &format!("fonts[{index}].bytes"),
                    "font has invalid units-per-em or glyph count",
                ));
            }
            manifest.push(FontFaceManifest {
                id: input.id.clone(),
                sha256,
                face_index: input.face_index,
                units_per_em,
                glyph_count,
                fs_type,
                permission,
            });
            faces.push(FontFace {
                id: input.id,
                bytes: Arc::from(input.bytes),
                face_index: input.face_index,
            });
        }
        let manifest_bytes = serde_json::to_vec(&manifest).map_err(|error| SheetsError::Serialization {
            message: format!("font manifest serialization failed: {error}"),
        })?;
        let fingerprint = format!("{:x}", Sha256::digest(&manifest_bytes));
        Ok(Self { faces, manifest, fingerprint })
    }

    pub fn manifest(&self) -> &[FontFaceManifest] { &self.manifest }
    pub fn fingerprint(&self) -> &str { &self.fingerprint }
    pub fn len(&self) -> usize { self.faces.len() }
    pub fn is_empty(&self) -> bool { self.faces.is_empty() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlyphMetrics {
    pub font_index: usize,
    pub glyph_id: u16,
    pub advance_units: u16,
    pub units_per_em: u16,
    pub bbox: Option<(i16, i16, i16, i16)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PositionedGlyph {
    pub character: char,
    pub metrics: GlyphMetrics,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextLayout {
    pub glyphs: Vec<PositionedGlyph>,
    pub advance_em: f64,
    pub min_x_em: f64,
    pub min_y_em: f64,
    pub max_x_em: f64,
    pub max_y_em: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FontTextError {
    UnsupportedShaping(char),
    MissingGlyph(char),
    TooManyGlyphs,
}

pub(crate) struct FontCatalog<'a> {
    set: &'a FontSet,
    faces: Vec<ttf_parser::Face<'a>>,
    metrics: RefCell<BTreeMap<char, Option<GlyphMetrics>>>,
}

impl<'a> FontCatalog<'a> {
    pub(crate) fn new(set: &'a FontSet) -> SheetsResult<Self> {
        if set.is_empty() { return Err(font_invalid("fonts", "font set is empty")); }
        let mut faces = Vec::with_capacity(set.faces.len());
        for (index, font) in set.faces.iter().enumerate() {
            let face = ttf_parser::Face::parse(font.bytes.as_ref(), font.face_index).map_err(|_| {
                font_invalid(&format!("fonts[{index}]"), "validated font face no longer parses")
            })?;
            faces.push(face);
        }
        Ok(Self { set, faces, metrics: RefCell::new(BTreeMap::new()) })
    }

    pub(crate) fn glyph(&self, character: char) -> Option<GlyphMetrics> {
        if let Some(cached) = self.metrics.borrow().get(&character) { return *cached; }
        let result = self.faces.iter().enumerate().find_map(|(font_index, face)| {
            let glyph = face.glyph_index(character)?;
            if glyph.0 == 0 { return None; }
            let advance_units = face.glyph_hor_advance(glyph)?;
            let bbox = face.glyph_bounding_box(glyph)
                .map(|b| (b.x_min, b.y_min, b.x_max, b.y_max));
            Some(GlyphMetrics {
                font_index,
                glyph_id: glyph.0,
                advance_units,
                units_per_em: face.units_per_em(),
                bbox,
            })
        });
        self.metrics.borrow_mut().insert(character, result);
        result
    }

    pub(crate) fn layout(&self, text: &str) -> Result<TextLayout, FontTextError> {
        let mut glyphs = Vec::new();
        let mut pen = 0.0_f64;
        let mut min_x = 0.0_f64;
        let mut min_y = 0.0_f64;
        let mut max_x = 0.0_f64;
        let mut max_y = 0.0_f64;
        for character in text.chars() {
            if !simple_ltr_scalar(character) {
                return Err(FontTextError::UnsupportedShaping(character));
            }
            let metrics = self.glyph(character).ok_or(FontTextError::MissingGlyph(character))?;
            if glyphs.len() >= MAX_FONT_CIDS_PER_FACE {
                return Err(FontTextError::TooManyGlyphs);
            }
            if metrics.bbox.is_none() && !blank_scalar(character) {
                return Err(FontTextError::MissingGlyph(character));
            }
            let scale = 1.0 / f64::from(metrics.units_per_em);
            if let Some((x_min, y_min, x_max, y_max)) = metrics.bbox {
                min_x = min_x.min(pen + f64::from(x_min) * scale);
                min_y = min_y.min(f64::from(y_min) * scale);
                max_x = max_x.max(pen + f64::from(x_max) * scale);
                max_y = max_y.max(f64::from(y_max) * scale);
            }
            glyphs.push(PositionedGlyph { character, metrics });
            pen += f64::from(metrics.advance_units) * scale;
            max_x = max_x.max(pen);
            if !pen.is_finite() || !max_x.is_finite() {
                return Err(FontTextError::TooManyGlyphs);
            }
        }
        Ok(TextLayout {
            glyphs,
            advance_em: pen,
            min_x_em: min_x,
            min_y_em: min_y,
            max_x_em: max_x,
            max_y_em: max_y,
        })
    }

    pub(crate) fn face(&self, index: usize) -> &ttf_parser::Face<'a> { &self.faces[index] }
    pub(crate) fn font_bytes(&self, index: usize) -> &[u8] { self.set.faces[index].bytes.as_ref() }
    pub(crate) fn font_id(&self, index: usize) -> &str { &self.set.faces[index].id }
    pub(crate) fn font_face_index(&self, index: usize) -> u32 { self.set.faces[index].face_index }
    pub(crate) fn manifest(&self) -> &[FontFaceManifest] { self.set.manifest() }
    pub(crate) fn fingerprint(&self) -> &str { self.set.fingerprint() }
    pub(crate) fn font_count(&self) -> usize { self.faces.len() }
}

/// This first Unicode backend intentionally supports only simple left-to-right
/// scalar text. Combining sequences, bidi controls, and scripts requiring
/// shaping are recorded as losses by the compiler.
fn simple_ltr_scalar(c: char) -> bool {
    let n = c as u32;
    if matches!(n, 0x20..=0x7E | 0x00A0..=0x00FF | 0x0100..=0x024F | 0x0370..=0x047F | 0x048A..=0x052F | 0x1E00..=0x1EFF) {
        return n != 0x00AD;
    }
    matches!(n,
        0x2010..=0x2015 | 0x2018..=0x201F | 0x2020..=0x2027 |
        0x2030..=0x203A | 0x203C..=0x2047 | 0x204A..=0x205E |
        0x20A0..=0x20CF | 0x2100..=0x214F | 0x2190..=0x22FF |
        0x2300..=0x23FF | 0x2500..=0x257F | 0x25A0..=0x25FF)
}

fn blank_scalar(c: char) -> bool { matches!(c, ' ' | '\u{00A0}') }

fn font_invalid(path: &str, message: &str) -> SheetsError {
    SheetsError::InvalidInput { path: path.to_owned(), message: message.to_owned() }
}
fn font_limit(message: &str) -> SheetsError {
    SheetsError::ResourceLimit { message: message.to_owned() }
}
fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const IBM_PLEX: &[u8] = include_bytes!("../../../third_party/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
    const IBM_PLEX_SHA256: &str = "975dcda37d80f038dcd143c22e33ca2d97a0cc5a929aace1c749153b0fe1afa5";
    const NOTO_SANS: &[u8] = include_bytes!("../../../third_party/fonts/noto-sans/NotoSans-Regular.ttf");
    const NOTO_SANS_SHA256: &str = "371924e7480d3d01807fdc1bd30442d0a6651e6b5ea546482f5883d613cf0419";

    fn ibm_plex_face() -> FontFaceInput {
        FontFaceInput {
            id: "ibm_plex_sans_regular".into(),
            bytes: IBM_PLEX.to_vec(),
            face_index: 0,
            expected_sha256: IBM_PLEX_SHA256.into(),
        }
    }

    fn font_set() -> FontSet {
        FontSet::new(vec![ibm_plex_face()]).unwrap()
    }

    #[test]
    fn pinned_font_accepts_latin_cyrillic_and_engineering_scalar_corpus() {
        let set = font_set();
        assert_eq!(set.manifest()[0].fs_type, 0);
        let catalog = FontCatalog::new(&set).unwrap();
        let text = "Ёж Й № Ø ± 0,30 м";
        let layout = catalog.layout(text).unwrap();
        assert_eq!(layout.glyphs.len(), text.chars().count());
        assert!(layout.advance_em > 0.0);
        for character in text.chars() { assert!(catalog.glyph(character).is_some(), "{character:?}"); }
    }

    #[test]
    fn tray_notation_measures_every_glyph_in_the_primary_and_fallback_faces() {
        let horizontal = "└┘ 300×55-M S37";
        let primary = font_set();
        let primary_catalog = FontCatalog::new(&primary).unwrap();
        assert!(matches!(primary_catalog.layout(horizontal), Err(FontTextError::MissingGlyph('└'))));

        let set = FontSet::new(vec![ibm_plex_face(), FontFaceInput {
            id: "noto_sans_regular".into(),
            bytes: NOTO_SANS.to_vec(),
            face_index: 0,
            expected_sha256: NOTO_SANS_SHA256.into(),
        }]).unwrap();
        let catalog = FontCatalog::new(&set).unwrap();
        let line = catalog.layout(horizontal).unwrap();
        assert_eq!(line.glyphs.iter().map(|glyph| glyph.character).collect::<String>(), horizontal);
        for (glyph, expected_id) in line.glyphs[..2].iter().zip([2075, 2076]) {
            assert_eq!(glyph.metrics.font_index, 1);
            assert_eq!(glyph.metrics.glyph_id, expected_id);
            assert_eq!(glyph.metrics.advance_units, 1450);
            assert_eq!(glyph.metrics.units_per_em, 2048);
            assert!(glyph.metrics.bbox.is_some());
        }
        assert!(line.glyphs[2..].iter().all(|glyph| glyph.metrics.font_index == 0));
        assert!((line.advance_em - (2900.0 / 2048.0 + 7064.0 / 1000.0)).abs() < 1e-12);
        assert_eq!(set.measure_text(horizontal).unwrap().advance, line.advance_em);

        let vertical = catalog.layout("] 100×55-M S35").unwrap();
        let bracket = vertical.glyphs[0].metrics;
        assert_eq!(vertical.glyphs[0].character, ']');
        assert_eq!((bracket.font_index, bracket.glyph_id, bracket.advance_units), (0, 118, 317));
        assert!(bracket.bbox.is_some());
        assert!(set.measure_text("Lev. +15.730").is_some());
    }

    #[test]
    fn text_width_uses_measured_font_advances_and_rejects_shaping_sequences() {
        let set = font_set();
        let catalog = FontCatalog::new(&set).unwrap();
        let narrow = catalog.layout("iiii").unwrap().advance_em;
        let wide = catalog.layout("WWWW").unwrap().advance_em;
        assert!(wide > narrow);
        assert!(matches!(catalog.layout("е\u{0308}"), Err(FontTextError::UnsupportedShaping('\u{0308}'))));
        assert!(matches!(catalog.layout("\u{0645}"), Err(FontTextError::UnsupportedShaping('\u{0645}'))));
        assert!(matches!(catalog.layout("\u{200D}"), Err(FontTextError::UnsupportedShaping('\u{200D}'))));
    }

    #[test]
    fn font_set_checks_pinned_bytes_before_accepting_face() {
        let error = FontSet::new(vec![FontFaceInput {
            id: "ibm_plex_sans_regular".into(),
            bytes: IBM_PLEX.to_vec(),
            face_index: 0,
            expected_sha256: "0".repeat(64),
        }]).unwrap_err();
        assert!(matches!(error, SheetsError::InvalidInput { path, .. } if path == "fonts[0].bytes"));
    }

    #[test]
    fn font_set_rejects_collections_nonzero_faces_and_restricted_embedding() {
        let mut collection = IBM_PLEX.to_vec();
        collection[..4].copy_from_slice(b"ttcf");
        let collection_hash = format!("{:x}", Sha256::digest(&collection));
        let error = FontSet::new(vec![FontFaceInput {
            id: "collection".into(), bytes: collection, face_index: 0, expected_sha256: collection_hash,
        }]).unwrap_err();
        assert!(matches!(error, SheetsError::InvalidInput { .. }));

        let error = FontSet::new(vec![FontFaceInput {
            id: "nonzero_face".into(), bytes: IBM_PLEX.to_vec(), face_index: 1,
            expected_sha256: IBM_PLEX_SHA256.into(),
        }]).unwrap_err();
        assert!(matches!(error, SheetsError::InvalidInput { .. }));

        let mut restricted = IBM_PLEX.to_vec();
        let table_count = u16::from_be_bytes([restricted[4], restricted[5]]) as usize;
        let mut os2_offset = None;
        for index in 0..table_count {
            let record = 12 + index * 16;
            if restricted.get(record..record + 4) == Some(b"OS/2") {
                let offset = u32::from_be_bytes(restricted[record + 8..record + 12].try_into().unwrap()) as usize;
                os2_offset = Some(offset);
                break;
            }
        }
        let fs_type = os2_offset.unwrap() + 8;
        restricted[fs_type..fs_type + 2].copy_from_slice(&2_u16.to_be_bytes());
        let restricted_hash = format!("{:x}", Sha256::digest(&restricted));
        let error = FontSet::new(vec![FontFaceInput {
            id: "restricted".into(), bytes: restricted, face_index: 0, expected_sha256: restricted_hash,
        }]).unwrap_err();
        assert!(matches!(error, SheetsError::InvalidInput { .. }));
    }
}
