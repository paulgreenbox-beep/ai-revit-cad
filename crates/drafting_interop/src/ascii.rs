//! Bounded lexical validation that must run before CADCraft's permissive parser.
//! Raw UTF-8 is accepted only for group 1 of modern model-space TEXT; other DXF
//! values reject raw UTF-8. Legacy single-byte and CIF decoding are unsupported.

use cadcraft_dxf::Kind;
use crate::text::{MAX_DXF_TEXT_BYTES, decode_dxf_unicode_escapes};

pub(crate) const MAX_DXF_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_DXF_TAGS: usize = 200_000;
const MAX_LINE_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawTag {
    pub code: i32,
    pub value: String,
    pub line: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PreflightLimits {
    pub max_bytes: usize,
    pub max_tags: usize,
    pub max_line_bytes: usize,
}

impl Default for PreflightLimits {
    fn default() -> Self {
        Self {
            max_bytes: MAX_DXF_BYTES,
            max_tags: MAX_DXF_TAGS,
            max_line_bytes: MAX_LINE_BYTES,
        }
    }
}

/// Validate ASCII tag pairing and all typed numeric fields before CADCraft parses them.
/// CADCraft intentionally maps malformed numeric values to zero, so it cannot be
/// the first validation boundary for untrusted exchange files.
pub(crate) fn preflight_ascii(bytes: &[u8]) -> Result<(Vec<RawTag>, &[u8]), String> {
    preflight_ascii_with_limits(bytes, PreflightLimits::default())
}

fn preflight_ascii_with_limits<'a>(
    bytes: &'a [u8],
    limits: PreflightLimits,
) -> Result<(Vec<RawTag>, &'a [u8]), String> {
    if bytes.len() > limits.max_bytes {
        return Err(format!(
            "DXF exceeds the {} byte import budget",
            limits.max_bytes
        ));
    }
    if bytes.starts_with(b"AutoCAD Binary DXF\r\n\x1a\0") {
        return Err("binary DXF is outside the ASCII-only import boundary".into());
    }

    let content = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if content.iter().any(|byte| {
        *byte == 0 || (*byte < 0x20 && !matches!(*byte, b'\r' | b'\n' | b'\t'))
    }) {
        return Err("DXF input contains a forbidden byte control".into());
    }
    let text = std::str::from_utf8(content)
        .map_err(|_| "DXF input must be valid UTF-8; legacy single-byte encodings are unsupported")?;
    let line_count = text.lines().count();
    if line_count == 0 || line_count % 2 != 0 {
        return Err("DXF must contain complete group-code/value line pairs".into());
    }
    let pair_count = line_count / 2;
    if pair_count > limits.max_tags {
        return Err(format!(
            "DXF exceeds the {} tag import budget",
            limits.max_tags
        ));
    }

    let mut raw = Vec::with_capacity(pair_count);
    let mut lines = text.lines();
    for pair in 0..pair_count {
        let code_line_index = pair * 2;
        let value_line_index = code_line_index + 1;
        let code_text = lines
            .next()
            .ok_or_else(|| "DXF group code line is missing".to_string())?
            .trim();
        let value = lines
            .next()
            .ok_or_else(|| "DXF group value line is missing".to_string())?;
        if code_text.is_empty() {
            return Err(format!("line {}: group code is empty", code_line_index + 1));
        }
        if code_text.len() > limits.max_line_bytes || value.len() > limits.max_line_bytes {
            return Err(format!(
                "line {}: DXF line exceeds the {} byte limit",
                code_line_index + 1,
                limits.max_line_bytes
            ));
        }
        let code = code_text
            .parse::<i32>()
            .map_err(|_| format!("line {}: invalid group code", code_line_index + 1))?;
        if code < 0 {
            return Err(format!(
                "line {}: negative DXF group codes are invalid",
                code_line_index + 1
            ));
        }
        validate_typed_value(code, value, value_line_index + 1)?;
        raw.push(RawTag {
            code,
            value: value.to_string(),
            line: code_line_index + 1,
        });
    }

    validate_text_encoding(&raw)?;
    Ok((raw, content))
}

fn validate_text_encoding(raw: &[RawTag]) -> Result<(), String> {
    let mut section = String::new();
    let mut record = String::new();
    let mut acad_version: Option<String> = None;
    let mut duplicate_acad_version = false;
    let mut saw_raw_utf8_text = false;

    for (index, tag) in raw.iter().enumerate() {
        if tag.code == 0 && tag.value.eq_ignore_ascii_case("SECTION") {
            section = raw
                .get(index + 1)
                .filter(|name| name.code == 2)
                .map(|name| name.value.to_ascii_uppercase())
                .unwrap_or_default();
            record.clear();
            continue;
        }
        if tag.code == 0 && tag.value.eq_ignore_ascii_case("ENDSEC") {
            section.clear();
            record.clear();
            continue;
        }
        if section == "ENTITIES" && tag.code == 0 {
            record = tag.value.to_ascii_uppercase();
        }

        if section == "HEADER" && tag.code == 9 && tag.value.eq_ignore_ascii_case("$ACADVER") {
            if let Some(version) = raw.get(index + 1).filter(|value| value.code == 1) {
                if acad_version.replace(version.value.clone()).is_some() {
                    duplicate_acad_version = true;
                }
            }
        }

        if section == "ENTITIES"
            && matches!(record.as_str(), "TEXT" | "MTEXT")
            && matches!(tag.code, 1 | 3)
        {
            if tag.value.len() > MAX_DXF_TEXT_BYTES {
                return Err(format!(
                    "line {}: DXF text value exceeds the {} byte limit",
                    tag.line + 1,
                    MAX_DXF_TEXT_BYTES
                ));
            }
            decode_dxf_unicode_escapes(&tag.value)
                .map_err(|message| format!("line {}: {message}", tag.line + 1))?;
        }

        if !tag.value.is_ascii() {
            saw_raw_utf8_text = true;
            if section != "ENTITIES" || record != "TEXT" || tag.code != 1 {
                return Err(format!(
                    "line {}: raw UTF-8 is supported only in TEXT group 1",
                    tag.line + 1
                ));
            }
            if tag.value.len() > MAX_DXF_TEXT_BYTES {
                return Err(format!(
                    "line {}: raw UTF-8 TEXT exceeds the {} byte limit",
                    tag.line + 1,
                    MAX_DXF_TEXT_BYTES
                ));
            }
        }
    }

    if saw_raw_utf8_text {
        let known_modern_version = acad_version.as_deref().is_some_and(|value| {
            ["AC1021", "AC1024", "AC1027", "AC1032"]
                .iter()
                .any(|known| value.eq_ignore_ascii_case(known))
        });
        if duplicate_acad_version || !known_modern_version {
            return Err(
                "raw UTF-8 TEXT requires one supported modern $ACADVER declaration: AC1021, AC1024, AC1027, or AC1032"
                    .into(),
            );
        }
    }
    Ok(())
}

fn validate_typed_value(code: i32, value: &str, line: usize) -> Result<(), String> {
    let trimmed = value.trim();
    match cadcraft_dxf::kind_of(code) {
        Kind::Real => {
            let number = trimmed
                .parse::<f64>()
                .map_err(|_| format!("line {line}: malformed real value for group {code}"))?;
            if !number.is_finite() {
                return Err(format!(
                    "line {line}: non-finite real value for group {code}"
                ));
            }
        }
        Kind::Int16 => {
            trimmed.parse::<i16>().map_err(|_| {
                format!("line {line}: malformed or out-of-range integer value for group {code}")
            })?;
        }
        Kind::Int32 => {
            trimmed.parse::<i32>().map_err(|_| {
                format!("line {line}: malformed or out-of-range integer value for group {code}")
            })?;
        }
        Kind::Int64 => {
            trimmed
                .parse::<i64>()
                .map_err(|_| format!("line {line}: malformed integer value for group {code}"))?;
        }
        Kind::Bool => {
            if trimmed != "0" && trimmed != "1" {
                return Err(format!("line {line}: boolean group {code} must be 0 or 1"));
            }
        }
        Kind::Hex => {
            if trimmed.len() % 2 != 0 || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(format!(
                    "line {line}: malformed hexadecimal value for group {code}"
                ));
            }
        }
        Kind::Str => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ascii_pairs_and_optional_bom() {
        let bytes =
            b"\xEF\xBB\xBF  0\r\nSECTION\r\n  2\r\nHEADER\r\n  0\r\nENDSEC\r\n  0\r\nEOF\r\n";
        let (tags, content) =
            preflight_ascii(bytes).expect("valid ASCII DXF should pass preflight");
        assert_eq!(tags.len(), 4);
        assert_eq!(content, &bytes[3..]);
    }

    #[test]
    fn rejects_malformed_numbers_before_cadcraft_can_coerce_them() {
        for value in ["not-a-number", "NaN", "inf", "-Infinity"] {
            let input = format!("10\n{value}\n");
            assert!(
                preflight_ascii(input.as_bytes()).is_err(),
                "accepted {value}"
            );
        }
        assert!(preflight_ascii(b"90\n1.5\n").is_err());
        assert!(preflight_ascii(b"290\n2\n").is_err());
    }

    #[test]
    fn rejects_binary_and_invalid_utf8_input() {
        assert!(preflight_ascii(b"AutoCAD Binary DXF\r\n\x1a\0garbage").is_err());
        assert!(preflight_ascii(b"1\n\xE9\n").is_err());
    }

    fn text_fixture(version: &str, entity: &str) -> Vec<u8> {
        format!(
            "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\n{version}\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{entity}0\nENDSEC\n0\nEOF\n"
        )
        .into_bytes()
    }

    #[test]
    fn accepts_unicode_escapes_and_modern_utf8_text_only_in_declared_scope() {
        let escaped = text_fixture(
            "AC1015",
            "0\nTEXT\n1\n\\U+041A\\U+041C-01\n",
        );
        assert!(preflight_ascii(&escaped).is_ok());

        let modern_utf8 = text_fixture("AC1021", "0\nTEXT\n1\nКМ-01\n");
        assert!(preflight_ascii(&modern_utf8).is_ok());

        let legacy_utf8 = text_fixture("AC1018", "0\nTEXT\n1\nКМ-01\n");
        assert!(preflight_ascii(&legacy_utf8)
            .expect_err("legacy DXF cannot contain raw UTF-8 TEXT")
            .contains("AC1021"));

        let unknown_version = text_fixture("AC9999", "0\nTEXT\n1\nКМ-01\n");
        assert!(preflight_ascii(&unknown_version)
            .expect_err("unknown version code does not qualify for raw UTF-8")
            .contains("AC1032"));

        let utf8_mtext = text_fixture("AC1021", "0\nMTEXT\n1\nКМ-01\n");
        assert!(preflight_ascii(&utf8_mtext)
            .expect_err("MTEXT is outside the raw UTF-8 text subset")
            .contains("only in TEXT group 1"));
    }

    #[test]
    fn rejects_malformed_unicode_escapes_controls_and_raw_utf8_outside_text() {
        for value in ["\\U+12G4", "\\U+123", "\\U+D800", "\\U+000A"] {
            let bytes = text_fixture("AC1021", &format!("0\nTEXT\n1\n{value}\n"));
            assert!(
                preflight_ascii(&bytes).is_err(),
                "accepted malformed Unicode TEXT value {value:?}"
            );
        }
        let utf8_layer = text_fixture("AC1021", "0\nTEXT\n8\nКириллица\n");
        assert!(preflight_ascii(&utf8_layer)
            .expect_err("UTF-8 layer names are not in this adapter subset")
            .contains("only in TEXT group 1"));
    }

    #[test]
    fn enforces_byte_tag_and_line_budgets() {
        let limits = PreflightLimits {
            max_bytes: 64,
            max_tags: 1,
            max_line_bytes: 8,
        };
        assert!(preflight_ascii_with_limits(b"1\na\n2\nb\n", limits).is_err());
        let limits = PreflightLimits {
            max_bytes: 64,
            max_tags: 4,
            max_line_bytes: 2,
        };
        assert!(preflight_ascii_with_limits(b"1\nlong\n", limits).is_err());
        let limits = PreflightLimits {
            max_bytes: 4,
            max_tags: 4,
            max_line_bytes: 8,
        };
        assert!(preflight_ascii_with_limits(b"1\n12345\n", limits).is_err());
    }

    #[test]
    fn rejects_odd_pairs_and_bad_group_codes() {
        assert!(preflight_ascii(b"0\nSECTION\n2\n").is_err());
        assert!(preflight_ascii(b"oops\nVALUE\n").is_err());
        assert!(preflight_ascii(b"-1\nVALUE\n").is_err());
    }
}
