//! Source style and renderer font are separate facts. No DWG filename is
//! resolved as a path and only the bundled, licensed face is used for output.
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DwgFontStatus { Found, Missing, Substituted, Unsupported }

impl DwgFontStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Found => "FOUND", Self::Missing => "MISSING",
            Self::Substituted => "SUBSTITUTED", Self::Unsupported => "UNSUPPORTED",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DwgFontDiagnostic {
    pub source_name: Option<String>,
    pub source_status: DwgFontStatus,
    pub render_status: DwgFontStatus,
    pub rendered_family: &'static str,
    pub availability_scope: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_shx_uses_only_bundled_substitution() {
        let font = diagnose_font(Some("missing-sintec-test-7e294e9d.shx"));
        assert_eq!(font.source_status, DwgFontStatus::Missing);
        assert_eq!(font.render_status, DwgFontStatus::Substituted);
        assert_eq!(diagnose_font(Some("IBMPlexSans-Regular.ttf")).render_status, DwgFontStatus::Found);
        assert_eq!(diagnose_font(Some("source.unknown")).source_status, DwgFontStatus::Unsupported);
    }
}

pub fn diagnose_font(source: Option<&str>) -> DwgFontDiagnostic {
    let source = source.map(str::trim).filter(|name| !name.is_empty());
    let basename = source.and_then(|name| name.rsplit(['/', '\\']).next());
    let bundled = basename.is_some_and(|name| name.eq_ignore_ascii_case("IBMPlexSans-Regular.ttf"));
    let extension = basename.and_then(|name| name.rsplit_once('.')).map(|(_, ext)| ext.to_ascii_lowercase());
    let usable_basename = basename.filter(|name| {
        name.len() <= 128 && !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || " ._-".contains(c))
    });
    let present = bundled || (cfg!(windows) && usable_basename.is_some_and(|name| {
        // System font discovery is limited to the real host font root.
        std::env::var_os("SystemRoot").is_some_and(|root| {
            let directory = std::path::PathBuf::from(root).join("Fonts");
            directory.is_absolute() && directory.join(name).is_file()
        })
    }));
    let source_status = match extension.as_deref() {
        None if source.is_none() => DwgFontStatus::Missing,
        Some("ttf" | "otf" | "shx" | "ttc") if present => DwgFontStatus::Found,
        Some("ttf" | "otf" | "shx" | "ttc") => DwgFontStatus::Missing,
        _ => DwgFontStatus::Unsupported,
    };
    DwgFontDiagnostic {
        source_name: source.map(str::to_owned),
        source_status,
        render_status: if bundled { DwgFontStatus::Found } else { DwgFontStatus::Substituted },
        rendered_family: "IBM Plex Sans",
        availability_scope: "bundled font and Windows system Fonts directory; CAD support paths are not searched",
    }
}
