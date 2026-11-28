use crate::{
    Bounds3, ExactSolid, PlanarProfile, SolidError, SolidObservation, SolidRecipe,
    SolidRepresentation, TessellationOptions, TriangleMesh,
};

#[cxx::bridge(namespace = "solid_core::native")]
pub(crate) mod ffi {
    struct Point3 {
        x: f64,
        y: f64,
        z: f64,
    }

    struct NativeObservation {
        valid: bool,
        empty: bool,
        solid_count: u32,
        volume_m3: f64,
        surface_area_m2: f64,
        min: Point3,
        max: Point3,
    }

    struct NativeMesh {
        vertices: Vec<Point3>,
        indices: Vec<u32>,
    }

    unsafe extern "C++" {
        include!("occt_bridge.hxx");
        type Shape;
        fn make_box(origin: Point3, size: Point3) -> Result<UniquePtr<Shape>>;
        fn make_sphere(center: Point3, radius: f64) -> Result<UniquePtr<Shape>>;
        fn make_cylinder(
            base: Point3,
            axis: Point3,
            radius: f64,
            height: f64,
        ) -> Result<UniquePtr<Shape>>;
        fn make_extrusion(
            points: &[Point3],
            ring_ends: &[u32],
            direction: Point3,
        ) -> Result<UniquePtr<Shape>>;
        fn difference(base: &Shape, tool: &Shape) -> Result<UniquePtr<Shape>>;
        fn observe(shape: &Shape) -> Result<NativeObservation>;
        // Crate-private diagnostic used to compare the very same CUT operands.
        #[allow(dead_code)]
        fn brep_content_witness(shape: &Shape) -> Result<String>;
        fn tessellate(
            shape: &Shape,
            linear_deflection: f64,
            angular_deflection: f64,
            max_triangles: u32,
        ) -> Result<NativeMesh>;
        fn kernel_version() -> String;
        #[allow(dead_code)]
        fn kernel_header_version() -> String;
        #[allow(dead_code)]
        fn has_runtime_version() -> bool;
    }
}

fn point(value: [f64; 3]) -> ffi::Point3 {
    ffi::Point3 {
        x: value[0],
        y: value[1],
        z: value[2],
    }
}

fn array(value: ffi::Point3) -> [f64; 3] {
    [value.x, value.y, value.z]
}

fn failure(operation: &str, error: impl std::fmt::Display) -> SolidError {
    SolidError::KernelFailure {
        operation: operation.into(),
        message: error.to_string().chars().take(1024).collect(),
    }
}

fn borrowed(solid: &ExactSolid) -> Result<&ffi::Shape, SolidError> {
    solid.inner.as_ref().ok_or_else(|| SolidError::InvalidBrep {
        reason: "native shape handle is null".into(),
    })
}

pub(crate) fn rebuild(recipe: &SolidRecipe) -> Result<ExactSolid, SolidError> {
    // Public entry already validates the complete bounded tree before recursion.
    let inner = match recipe {
        SolidRecipe::Box { origin_m, size_m } => {
            ffi::make_box(point(*origin_m), point(*size_m)).map_err(|e| failure("box", e))?
        }
        SolidRecipe::Sphere { center_m, radius_m } => {
            ffi::make_sphere(point(*center_m), *radius_m).map_err(|e| failure("sphere", e))?
        }
        SolidRecipe::Cylinder {
            base_m,
            axis,
            radius_m,
            height_m,
        } => ffi::make_cylinder(point(*base_m), point(*axis), *radius_m, *height_m)
            .map_err(|e| failure("cylinder", e))?,
        SolidRecipe::Extrusion {
            profile,
            direction_m,
        } => {
            let (points, ends) = flattened(profile)?;
            ffi::make_extrusion(&points, &ends, point(*direction_m))
                .map_err(|e| failure("extrusion", e))?
        }
        SolidRecipe::Difference { base, tool } => {
            let left = rebuild(base)?;
            let right = rebuild(tool)?;
            ffi::difference(borrowed(&left)?, borrowed(&right)?)
                .map_err(|e| failure("difference", e))?
        }
    };
    let solid = ExactSolid { inner };
    let observation = observe(&solid)?;
    if !observation.valid {
        return Err(SolidError::InvalidBrep {
            reason: "OCCT BRepCheck rejected result".into(),
        });
    }
    Ok(solid)
}

fn flattened(profile: &PlanarProfile) -> Result<(Vec<ffi::Point3>, Vec<u32>), SolidError> {
    let mut points = Vec::new();
    let mut ends = Vec::new();
    for (index, ring) in std::iter::once(&profile.outer)
        .chain(&profile.holes)
        .enumerate()
    {
        // With the right-handed authored plane, outer is CCW and holes are CW.
        // Reuse validation's translated, scaled, compensated orientation. Raw
        // absolute-coordinate shoelace loses small areas after large shifts.
        let reverse = crate::validation::ring_is_ccw(ring)? != (index == 0);
        let ordered: Box<dyn Iterator<Item = &[f64; 2]> + '_> = if reverse {
            Box::new(ring.iter().rev())
        } else {
            Box::new(ring.iter())
        };
        for p in ordered {
            let world = std::array::from_fn(|axis| {
                profile.origin_m[axis] + profile.x_axis[axis] * p[0] + profile.y_axis[axis] * p[1]
            });
            if !world.iter().all(|coordinate: &f64| coordinate.is_finite()) {
                return Err(SolidError::InvalidInput {
                    field: "profile".into(),
                    reason: "world-coordinate overflow".into(),
                });
            }
            points.push(point(world));
        }
        ends.push(
            u32::try_from(points.len()).map_err(|_| SolidError::ComplexityLimit {
                kind: "profile vertices".into(),
                limit: u32::MAX as usize,
            })?,
        );
    }
    Ok((points, ends))
}

pub(crate) fn observe(solid: &ExactSolid) -> Result<SolidObservation, SolidError> {
    let value = ffi::observe(borrowed(solid)?).map_err(|e| failure("observe", e))?;
    let min = array(value.min);
    let max = array(value.max);
    if !value.valid
        || !value.volume_m3.is_finite()
        || value.volume_m3 < 0.0
        || !value.surface_area_m2.is_finite()
        || value.surface_area_m2 < 0.0
        || (!value.empty
            && (value.solid_count == 0
                || value.volume_m3 == 0.0
                || value.surface_area_m2 == 0.0
                || !min.iter().chain(&max).all(|v| v.is_finite())
                || (0..3).any(|i| min[i] >= max[i] || !(max[i] - min[i]).is_finite())))
        || (value.empty
            && (value.solid_count != 0 || value.volume_m3 != 0.0 || value.surface_area_m2 != 0.0))
    {
        return Err(SolidError::InvalidBrep {
            reason: "invalid native topology or nonfinite/inconsistent BRep measurements".into(),
        });
    }
    Ok(SolidObservation {
        representation: SolidRepresentation::ExactBrep,
        valid: value.valid,
        is_empty: value.empty,
        solid_count: value.solid_count,
        volume_m3: value.volume_m3,
        surface_area_m2: value.surface_area_m2,
        bounds_m: (!value.empty).then_some(Bounds3 { min, max }),
    })
}

pub(crate) fn tessellate(
    solid: &ExactSolid,
    options: TessellationOptions,
) -> Result<TriangleMesh, SolidError> {
    let mesh = ffi::tessellate(
        borrowed(solid)?,
        options.linear_deflection_m,
        options.angular_deflection_rad,
        options.max_triangles as u32,
    )
    .map_err(|e| failure("tessellate", e))?;
    let vertices_m: Vec<_> = mesh.vertices.into_iter().map(array).collect();
    if mesh.indices.len() % 3 != 0
        || mesh.indices.len() / 3 > options.max_triangles
        || !vertices_m.iter().flatten().all(|v| v.is_finite())
        || mesh
            .indices
            .iter()
            .any(|&index| index as usize >= vertices_m.len())
    {
        return Err(SolidError::InvalidBrep {
            reason: "invalid tessellation payload".into(),
        });
    }
    Ok(TriangleMesh {
        vertices_m,
        triangles: mesh
            .indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SolidGeometryBackend;

    #[test]
    fn cut_preserves_the_actual_native_operand_breps() {
        let backend = crate::OcctBackend;
        let base = backend
            .rebuild(&SolidRecipe::Box {
                origin_m: [0.0; 3],
                size_m: [4.0, 3.0, 2.0],
            })
            .unwrap();
        let tool = backend
            .rebuild(&SolidRecipe::Cylinder {
                base_m: [2.0, 1.5, -1.0],
                axis: [0.0, 0.0, 1.0],
                radius_m: 0.5,
                height_m: 4.0,
            })
            .unwrap();
        let before_base = observe(&base).unwrap();
        let before_tool = observe(&tool).unwrap();
        let base_brep = ffi::brep_content_witness(borrowed(&base).unwrap()).unwrap();
        let tool_brep = ffi::brep_content_witness(borrowed(&tool).unwrap()).unwrap();
        assert!(base_brep.contains("TShapes"));
        assert!(tool_brep.contains("TShapes"));

        // These are exactly the handles observed above, without recipe rebuilds
        // or copies between the snapshots and the actual Boolean operation.
        let cut = ExactSolid {
            inner: ffi::difference(borrowed(&base).unwrap(), borrowed(&tool).unwrap()).unwrap(),
        };
        let result = observe(&cut).unwrap();
        assert!(result.valid && !result.is_empty);
        assert_eq!(result.solid_count, 1);
        let expected_volume = 24.0 - std::f64::consts::PI / 2.0;
        let expected_area = 52.0 + 3.0 * std::f64::consts::PI / 2.0;
        assert!((result.volume_m3 - expected_volume).abs() < 1.0e-8);
        assert!((result.surface_area_m2 - expected_area).abs() < 1.0e-8);
        assert_eq!(observe(&base).unwrap(), before_base);
        assert_eq!(observe(&tool).unwrap(), before_tool);
        assert_eq!(
            ffi::brep_content_witness(borrowed(&base).unwrap()).unwrap(),
            base_brep
        );
        assert_eq!(
            ffi::brep_content_witness(borrowed(&tool).unwrap()).unwrap(),
            tool_brep
        );
        println!(
            "actual CUT operands: analytic observations and serialized BRep content unchanged"
        );
    }

    #[test]
    fn selected_sdk_version_is_asserted_in_native_execution() {
        let actual = ffi::kernel_version();
        let header = ffi::kernel_header_version();
        println!(
            "OCCT header version: {header}; library version: {actual}; exported runtime accessor: {}",
            ffi::has_runtime_version()
        );
        assert!(!actual.is_empty());
        if let Ok(expected) = std::env::var("SOLID_CORE_EXPECT_OCCT_VERSION") {
            println!("OCCT selected SDK version assertion: {expected}");
            assert!(
                ffi::has_runtime_version(),
                "selected SDK evidence requires runtime accessor"
            );
            assert_eq!(header, expected);
            assert_eq!(actual, expected);
        }
        // Prove that this process can execute an actual kernel operation too.
        let solid = crate::OcctBackend
            .rebuild(&SolidRecipe::Sphere {
                center_m: [0.0; 3],
                radius_m: 1.0,
            })
            .unwrap();
        assert!(observe(&solid).unwrap().valid);
    }

    #[cfg(windows)]
    #[test]
    fn loaded_occt_modules_match_the_selected_sdk() {
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStringExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleHandleW(name: *const u16) -> *mut c_void;
            fn GetModuleFileNameW(module: *mut c_void, path: *mut u16, size: u32) -> u32;
        }

        let selected = std::path::PathBuf::from(
            std::env::var_os("SOLID_CORE_OCCT_ROOT").expect("selected SDK root"),
        )
        .join("win64/vc14/bin");
        let selected = std::fs::canonicalize(selected).unwrap();
        let mut loaded = Vec::new();
        for name in [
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
        ] {
            let filename = format!("{name}.dll");
            let wide: Vec<_> = filename.encode_utf16().chain(std::iter::once(0)).collect();
            // Read-only loader inspection of this test process, with owned UTF-16 buffers.
            let module = unsafe { GetModuleHandleW(wide.as_ptr()) };
            if module.is_null() {
                println!("OCCT link input not loaded by this process: {filename}");
                continue;
            }
            let mut buffer = vec![0u16; 32768];
            let count =
                unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) };
            assert!(count > 0 && (count as usize) < buffer.len());
            let path =
                std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer[..count as usize]));
            let path = std::fs::canonicalize(path).unwrap();
            assert_eq!(path.parent().unwrap(), selected, "{filename}");
            loaded.push(name);
            println!("loaded OCCT module: {}", path.display());
        }
        for required in ["TKBO", "TKPrim", "TKBRep", "TKMath", "TKernel"] {
            assert!(
                loaded.contains(&required),
                "used kernel module {required} must be loaded"
            );
        }
    }

    #[test]
    fn large_local_shift_preserves_canonical_ring_winding() {
        let shift = 1.0e9;
        let profile = PlanarProfile {
            origin_m: [-shift, -shift, 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
            // Clockwise, with exact binary fractions whose absolute shoelace cancels.
            outer: vec![
                [shift, shift],
                [shift, shift + 0.125],
                [shift + 0.125, shift + 0.125],
                [shift + 0.125, shift],
            ],
            holes: vec![],
        };
        SolidRecipe::Extrusion {
            profile: profile.clone(),
            direction_m: [0.0, 0.0, 0.25],
        }
        .validate()
        .unwrap();
        let (points, ends) = flattened(&profile).unwrap();
        assert_eq!(ends, vec![4]);
        let world: Vec<_> = points.into_iter().map(array).collect();
        assert_eq!(
            world,
            vec![
                [0.125, 0.0, 0.0],
                [0.125, 0.125, 0.0],
                [0.0, 0.125, 0.0],
                [0.0, 0.0, 0.0]
            ]
        );
    }
}
