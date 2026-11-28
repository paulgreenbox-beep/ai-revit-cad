//! Bounded read-only discovery; no candidate is executed or declared qualified.
use std::path::{Path, PathBuf};

pub fn discover_converter_candidates() -> Vec<PathBuf> {
    let mut found = Vec::new();
    if let Some(path) = std::env::var_os("AI_REVIT_ODA_CONVERTER") {
        consider(Path::new(&path), &mut found);
    }
    #[cfg(windows)]
    {
        for key in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(root) = std::env::var_os(key) {
                scan_standard_root(Path::new(&root), &mut found);
            }
        }
        // ODA's per-user installer places versioned application directories
        // beneath LOCALAPPDATA\Programs\ODA. Inspect that one bounded folder;
        // do not scan all of LocalAppData or recurse into unrelated user data.
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            let oda_root = Path::new(&local_app_data).join("Programs").join("ODA");
            scan_standard_root(&oda_root, &mut found);
        }
    }
    #[cfg(not(windows))]
    for path in ["/usr/bin/ODAFileConverter", "/usr/local/bin/ODAFileConverter"] {
        consider(Path::new(path), &mut found);
    }
    found.sort();
    found.dedup();
    found
}
#[cfg(any(windows,test))]
fn scan_standard_root(root: &Path, found: &mut Vec<PathBuf>) {
    if crate::reject_reparse_components(root).is_err() {
        return;
    }
    // No recursive drive scan and no registry/PATH command execution.
    for container in [root.to_path_buf(), root.join("ODA")] {
        if crate::reject_reparse_components(&container).is_err() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&container) else {
            continue;
        };
        for entry in entries.take(256).flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with("odafileconverter") || name.starts_with("oda file converter") {
                consider(&entry.path().join("ODAFileConverter.exe"), found);
            }
        }
    }
}
fn consider(path: &Path, found: &mut Vec<PathBuf>) {
    if path.is_absolute()
        && crate::reject_reparse_components(path).is_ok()
        && std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
    {
        if let Ok(path) = path.canonicalize() {
            found.push(path);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_lists_only_matching_regular_candidates_without_execution() {
        let root = std::env::temp_dir().join(format!(
            "cad-oda-discovery-{}-{}",
            std::process::id(),
            crate::unix_time_millis()
        ));
        std::fs::create_dir(&root).unwrap();
        let matching = root.join("ODAFileConverter-test");
        let unrelated = root.join("unrelated");
        std::fs::create_dir(&matching).unwrap();
        std::fs::create_dir(&unrelated).unwrap();
        std::fs::write(matching.join("ODAFileConverter.exe"), b"not an executable").unwrap();
        std::fs::write(unrelated.join("ODAFileConverter.exe"), b"do not inspect").unwrap();
        let mut found = Vec::new();
        scan_standard_root(&root, &mut found);
        assert_eq!(
            found,
            vec![matching.join("ODAFileConverter.exe").canonicalize().unwrap()]
        );
        assert_eq!(
            std::fs::read(matching.join("ODAFileConverter.exe")).unwrap(),
            b"not an executable"
        );

        let per_user_oda = root.join("Programs").join("ODA");
        let versioned = per_user_oda.join("ODAFileConverter 27.9.0");
        std::fs::create_dir_all(&versioned).unwrap();
        std::fs::write(versioned.join("ODAFileConverter.exe"), b"per-user fixture").unwrap();
        let mut per_user_found = Vec::new();
        scan_standard_root(&per_user_oda, &mut per_user_found);
        assert_eq!(
            per_user_found,
            vec![versioned.join("ODAFileConverter.exe").canonicalize().unwrap()]
        );
        // Only fresh generated fixture files; retained for diagnosis.
    }
}
