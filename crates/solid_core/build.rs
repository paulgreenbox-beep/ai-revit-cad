#[cfg(not(feature = "occt"))]
fn main() {}

#[cfg(feature = "occt")]
fn main() {
    use std::env;
    use std::path::{Path, PathBuf};

    println!("cargo:rerun-if-env-changed=SOLID_CORE_OCCT_ROOT");
    println!("cargo:rerun-if-env-changed=SOLID_CORE_OCCT_LINK_KIND");
    println!("cargo:rerun-if-changed=src/occt.rs");
    println!("cargo:rerun-if-changed=native/occt_bridge.hxx");
    println!("cargo:rerun-if-changed=native/occt_bridge.cxx");

    let configured_root = PathBuf::from(
        env::var_os("SOLID_CORE_OCCT_ROOT")
            .expect("occt feature requires explicit SOLID_CORE_OCCT_ROOT"),
    );
    assert!(
        configured_root.is_absolute(),
        "SOLID_CORE_OCCT_ROOT must be an absolute SDK path"
    );
    let root = compiler_compatible_root(
        configured_root
            .canonicalize()
            .expect("SOLID_CORE_OCCT_ROOT does not name an existing SDK directory"),
    );
    assert!(root.is_dir(), "SOLID_CORE_OCCT_ROOT must be a directory");

    let target = env::var("TARGET").expect("Cargo did not set TARGET");
    let include = first_existing(
        &root,
        &["inc", "include/opencascade", "include"],
        "OCCT headers",
    );
    assert!(
        include.join("Standard_Version.hxx").is_file(),
        "OCCT include directory lacks Standard_Version.hxx"
    );
    let library = if target.contains("windows") {
        first_existing(
            &root,
            &["win64/vc14/lib", "win64/vc143/lib", "lib"],
            "OCCT libraries",
        )
    } else if target.contains("linux") {
        first_existing(&root, &["lib", "lib64"], "OCCT libraries")
    } else {
        panic!("occt feature currently supports Windows and Linux targets only");
    };

    let link_kind = env::var("SOLID_CORE_OCCT_LINK_KIND")
        .expect("occt feature requires SOLID_CORE_OCCT_LINK_KIND=static or dylib");
    assert!(
        link_kind == "static" || link_kind == "dylib",
        "SOLID_CORE_OCCT_LINK_KIND must be static or dylib"
    );

    const TOOLKITS: &[&str] = &[
        "TKBO",
        "TKBool",
        "TKPrim",
        "TKMesh",
        "TKTopAlgo",
        "TKGeomAlgo",
        "TKGeomBase",
        "TKBRep",
        "TKG3d",
        "TKG2d",
        "TKMath",
        "TKernel",
    ];
    for toolkit in TOOLKITS {
        let present = if target.contains("windows") {
            library.join(format!("{toolkit}.lib")).is_file()
        } else if link_kind == "static" {
            library.join(format!("lib{toolkit}.a")).is_file()
        } else {
            library.join(format!("lib{toolkit}.so")).exists()
        };
        assert!(
            present,
            "OCCT SDK is missing {toolkit} for the selected target/link kind"
        );
    }

    println!("cargo:rustc-link-search=native={}", library.display());
    for toolkit in TOOLKITS {
        println!("cargo:rustc-link-lib={link_kind}={toolkit}");
    }

    cxx_build::bridge("src/occt.rs")
        .file("native/occt_bridge.cxx")
        .include("native")
        .include(include)
        .std("c++17")
        .compile("solid_core_occt_bridge");

    fn first_existing(root: &Path, candidates: &[&str], description: &str) -> PathBuf {
        candidates
            .iter()
            .map(|candidate| root.join(candidate))
            .find(|candidate| candidate.is_dir())
            .unwrap_or_else(|| panic!("{description} not found beneath SOLID_CORE_OCCT_ROOT"))
    }

    fn compiler_compatible_root(canonical: PathBuf) -> PathBuf {
        #[cfg(windows)]
        {
            let text = canonical
                .to_str()
                .expect("OCCT SDK path must be valid Unicode for the MSVC compiler");
            if let Some(stripped) = text.strip_prefix("\\\\?\\") {
                if stripped.starts_with("UNC\\") {
                    panic!("verbatim UNC OCCT SDK paths are unsupported; use a local drive path");
                }
                let bytes = stripped.as_bytes();
                assert!(
                    bytes.len() >= 3
                        && bytes[0].is_ascii_alphabetic()
                        && bytes[1] == b':'
                        && bytes[2] == b'\\',
                    "unsupported verbatim OCCT SDK path prefix"
                );
                return PathBuf::from(stripped);
            }
        }
        canonical
    }
}
