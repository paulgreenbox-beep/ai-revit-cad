//! Bounded single-line DXF TEXT data and Unicode string handling.
//!
//! The drawing Core has no text entity yet. DxfText therefore represents
//! text at the interop boundary and is not inserted into ImportBatch.

use drafting_core::Point2;
use serde::{Deserialize, Serialize};

/// Conservative bound for a single DXF string value (group code 1).
pub(crate) const MAX_DXF_TEXT_BYTES: usize = 2048;
/// Keep text insertion/height inside the same model-space domain used by Core geometry.
const MAX_TEXT_ABS_COORDINATE_M: f64 = 1.0e12;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DxfText {
    /// Decoded user-visible content. Control characters and non-BMP scalars
    /// are rejected by this adapter.
    pub text: String,
    /// Insertion point in canonical metres.
    pub insertion: Point2,
    /// Text height in canonical metres.
    pub height_m: f64,
    /// Rotation in radians, counter-clockwise in the local XY plane.
    pub rotation_radians: f64,
    pub layer_name: String,
    /// Only STANDARD is currently exportable. Other names are retained as
    /// preview metadata and accompanied by a critical loss.
    pub style_name: String,
    /// Original DXF entity handle. Export allocates a new handle instead.
    pub source_handle: Option<String>,
}

impl DxfText {
    pub(crate) fn validate_content(&self) -> Result<(), String> {
        validate_unicode_text(&self.text)?;
        if self.text.len() > MAX_DXF_TEXT_BYTES {
            return Err(format!(
                "DXF TEXT content exceeds the {MAX_DXF_TEXT_BYTES} byte limit"
            ));
        }
        if !self.insertion.x.is_finite()
            || !self.insertion.y.is_finite()
            || !self.height_m.is_finite()
            || self.height_m <= 0.0
            || !self.rotation_radians.is_finite()
        {
            return Err("DXF TEXT has invalid insertion, height, or rotation values".into());
        }
        if self.insertion.x.abs() > MAX_TEXT_ABS_COORDINATE_M
            || self.insertion.y.abs() > MAX_TEXT_ABS_COORDINATE_M
            || self.height_m > MAX_TEXT_ABS_COORDINATE_M
        {
            return Err(format!(
                "DXF TEXT insertion or height exceeds the {MAX_TEXT_ABS_COORDINATE_M:.0} metre geometry limit"
            ));
        }
        if !self.rotation_radians.to_degrees().is_finite() {
            return Err("DXF TEXT rotation cannot be represented as a finite DXF degree value".into());
        }
        if self.layer_name.trim().is_empty()
            || self.layer_name.len() > 512
            || self.layer_name.contains(['\0', '\r', '\n'])
            || self.layer_name.chars().any(char::is_control)
        {
            return Err("DXF TEXT layer name is empty or outside the bounded text contract".into());
        }
        if self.style_name.trim().is_empty()
            || self.style_name.len() > 255
            || self.style_name.chars().any(char::is_control)
        {
            return Err("DXF TEXT style name is empty or outside the bounded text contract".into());
        }
        if self.source_handle.as_deref().is_some_and(|handle| {
            handle.is_empty()
                || handle.len() > 64
                || !handle.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            return Err("DXF TEXT source handle must be 1 to 64 hexadecimal digits".into());
        }
        Ok(())
    }
}

/// Decode the ASCII DXF Unicode escape spelling slash-U-plus-four-hex-digits
/// without the permissive replacement behavior of the low-level tag parser.
pub(crate) fn decode_dxf_unicode_escapes(value: &str) -> Result<String, String> {
    let chars: Vec<char> = value.chars().collect();
    let mut output = String::with_capacity(value.len());
    let mut index = 0usize;
    while index < chars.len() {
        let current = chars[index];
        if current == '\\'
            && chars.get(index + 1) == Some(&'u')
            && chars.get(index + 2) == Some(&'+')
        {
            return Err("DXF Unicode escape must use uppercase U".into());
        }
        if current == '\\'
            && chars.get(index + 1) == Some(&'U')
            && chars.get(index + 2) == Some(&'+')
        {
            let digits = chars
                .get(index + 3..index + 7)
                .ok_or_else(|| "truncated DXF Unicode escape; expected four hexadecimal digits".to_string())?;
            if digits.len() != 4 || !digits.iter().all(|ch| ch.is_ascii_hexdigit()) {
                return Err("malformed DXF Unicode escape; expected four hexadecimal digits".into());
            }
            let hex: String = digits.iter().collect();
            let scalar = u32::from_str_radix(&hex, 16)
                .map_err(|_| "malformed DXF Unicode escape".to_string())?;
            if (0xD800..=0xDFFF).contains(&scalar) {
                return Err("DXF Unicode escape names a surrogate, not a scalar value".into());
            }
            let decoded = char::from_u32(scalar)
                .ok_or_else(|| "DXF Unicode escape is not a valid Unicode scalar".to_string())?;
            if decoded.is_control() {
                return Err("DXF TEXT contains an escaped control character".into());
            }
            output.push(decoded);
            index += 7;
            continue;
        }
        if current.is_control() {
            return Err("DXF TEXT contains a control character".into());
        }
        output.push(current);
        index += 1;
    }
    if output.len() > MAX_DXF_TEXT_BYTES {
        return Err(format!(
            "decoded DXF text exceeds the {MAX_DXF_TEXT_BYTES} byte limit"
        ));
    }
    Ok(output)
}

/// Encode semantic text as ASCII DXF Unicode escapes. Literal backslashes
/// are escaped too, so a following U-plus sequence cannot be reinterpreted.
pub(crate) fn encode_dxf_unicode_escapes(value: &str) -> Result<String, String> {
    validate_unicode_text(value)?;
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => output.push_str("\\U+005C"),
            ch if ch.is_ascii() => output.push(ch),
            ch if u32::from(ch) <= 0xFFFF => {
                output.push_str(&format!("\\U+{:04X}", u32::from(ch)));
            }
            _ => {
                return Err(
                    "non-BMP DXF TEXT requires surrogate-pair handling outside this adapter"
                        .into(),
                );
            }
        }
        if output.len() > MAX_DXF_TEXT_BYTES {
            return Err(format!(
                "encoded DXF TEXT exceeds the {MAX_DXF_TEXT_BYTES} byte limit"
            ));
        }
    }
    Ok(output)
}

fn validate_unicode_text(value: &str) -> Result<(), String> {
    if value.chars().any(char::is_control) {
        return Err("DXF TEXT control characters are unsupported".into());
    }
    if value.chars().any(|ch| u32::from(ch) > 0xFFFF) {
        return Err("non-BMP DXF TEXT is unsupported by this adapter".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_cyrillic_and_rejects_malformed_surrogate_and_control_escapes() {
        assert_eq!(
            decode_dxf_unicode_escapes("\\U+041A\\U+041C\\U+002D\\U+0030\\U+0031").unwrap(),
            "КМ-01"
        );
        for bad in [
            "\\U+12G4",
            "\\U+123",
            "\\U+D800",
            "\\U+DC00",
            "\\U+000A",
            "\\u+041A",
        ] {
            assert!(
                decode_dxf_unicode_escapes(bad).is_err(),
                "accepted {bad:?}"
            );
        }
    }

    #[test]
    fn encoder_round_trips_unicode_and_literal_escape_like_text() {
        let original = "КМ-01, Ось \\U+0041";
        let encoded = encode_dxf_unicode_escapes(original).unwrap();
        assert!(encoded.is_ascii());
        assert!(encoded.contains("\\U+041A"));
        assert!(encoded.contains("\\U+005C"));
        assert_eq!(decode_dxf_unicode_escapes(&encoded).unwrap(), original);
    }

    #[test]
    fn encoder_rejects_controls_and_non_bmp_scalars() {
        assert!(encode_dxf_unicode_escapes("line\nbreak").is_err());
        assert!(encode_dxf_unicode_escapes("emoji 😀").is_err());
    }

    #[test]
    fn text_payload_rejects_invalid_source_handle_provenance() {
        let text = DxfText {
            text: "OK".into(),
            insertion: Point2::new(0.0, 0.0),
            height_m: 0.01,
            rotation_radians: 0.0,
            layer_name: "0".into(),
            style_name: "STANDARD".into(),
            source_handle: Some("injected\nrecord".into()),
        };
        assert!(text.validate_content().is_err());
    }

    #[test]
    fn text_payload_obeys_core_coordinate_limit_and_finite_dxf_rotation() {
        let base = DxfText {
            text: "OK".into(),
            insertion: Point2::new(0.0, 0.0),
            height_m: 0.01,
            rotation_radians: 0.0,
            layer_name: "0".into(),
            style_name: "STANDARD".into(),
            source_handle: None,
        };
        assert_eq!(
            MAX_TEXT_ABS_COORDINATE_M,
            drafting_core::GeometryLimits::default().max_abs_coordinate_m
        );

        let mut huge_coordinate = base.clone();
        huge_coordinate.insertion.x = MAX_TEXT_ABS_COORDINATE_M + 1.0;
        assert!(huge_coordinate
            .validate_content()
            .expect_err("TEXT outside the Core geometry domain must fail")
            .contains("geometry limit"));

        let mut huge_height = base.clone();
        huge_height.height_m = MAX_TEXT_ABS_COORDINATE_M + 1.0;
        assert!(huge_height
            .validate_content()
            .expect_err("TEXT height outside the Core geometry domain must fail")
            .contains("geometry limit"));

        let mut overflowing_degrees = base;
        overflowing_degrees.rotation_radians = f64::MAX;
        assert!(overflowing_degrees
            .validate_content()
            .expect_err("finite radians that overflow DXF degrees must fail")
            .contains("finite DXF degree"));
    }
}
