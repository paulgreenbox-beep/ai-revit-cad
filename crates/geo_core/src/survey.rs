//! Immutable survey presentation and XYZ lookup over the existing bounded TIN.
//! These DTOs are derived views, never an alternative authoritative soil model.
//! CHEAPEST_VERIFICATION_PATH: cargo test --offline --locked -p geo_core -j 1.
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoViewProvenance {
    pub snapshot_id: GeoSnapshotId,
    pub source_revision: GeoSourceRevision,
    pub selection: GeoSnapshotSelection,
    pub selection_fingerprint: String,
    pub content_fingerprint: String,
    pub source_ids: Vec<SourceId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoSurfaceFacet {
    pub triangle_id: TriangleId,
    /// Absolute model XYZ metres, in the declared frame; source vertex order.
    pub vertices_m: [[f64; 3]; 3],
    /// Layer thickness at each vertex is pinched. Always false for terrain.
    pub pinched_vertices: [bool; 3],
    pub source_ids: Vec<SourceId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoContactMesh {
    pub horizon_id: HorizonId,
    pub ige_id: IgeId,
    pub facets: Vec<GeoSurfaceFacet>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoMeshCellOmission {
    pub triangle_id: TriangleId,
    pub status: QueryStatus,
    pub reasons: Vec<String>,
    pub source_ids: Vec<SourceId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoSoilParameterIssue {
    pub soil_id: GeoSoilId,
    pub parameter: String,
    pub status: QueryStatus,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoWaterView {
    pub scenario: WaterScenario,
    /// Original observations, including separate dates and Missing/Conflicting.
    pub observations: Vec<WaterObservation>,
    /// Refers to a derived water surface, not the validity of the observations.
    pub surface_status: QueryStatus,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoModelView {
    pub provenance: GeoViewProvenance,
    pub model_id: GroundModelId,
    pub name: String,
    pub frame: GeoCoordinateFrame,
    pub method: InterpolationMethod,
    /// Mesh coverage only; Known does not imply known material parameters/water.
    pub status: QueryStatus,
    pub reasons: Vec<String>,
    pub terrain_facets: Vec<GeoSurfaceFacet>,
    pub contact_meshes: Vec<GeoContactMesh>,
    pub omitted_cells: Vec<GeoMeshCellOmission>,
    pub boreholes: Vec<Borehole>,
    pub iges: Vec<IgeRecord>,
    pub soils: Vec<GeoSoilRecord>,
    pub parameter_issues: Vec<GeoSoilParameterIssue>,
    pub sections: Vec<InterpretedSection>,
    pub water: GeoWaterView,
    pub sources: Vec<SourceRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GeoMaterialLocation {
    WithinLayer,
    OnTerrain,
    OnModelBase,
    ContactBoundary,
    AboveTerrain,
    BelowModel,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoMaterialMatch {
    pub layer: QueriedLayer,
    pub ige: IgeRecord,
    pub soil: GeoSoilRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoMaterialQueryResult {
    pub xyz_m: [f64; 3],
    pub status: QueryStatus,
    pub location: GeoMaterialLocation,
    /// At a contact, all touching layers are retained, including pinch flags.
    /// A zero-thickness layer never becomes a unique occupied material.
    pub candidates: Vec<GeoMaterialMatch>,
    pub parameter_issues: Vec<GeoSoilParameterIssue>,
    pub column: Option<GroundColumn>,
    pub reasons: Vec<String>,
    pub provenance: GeoViewProvenance,
}

fn provenance(
    resolved: &ResolvedGeoSnapshot,
    ids: impl IntoIterator<Item = SourceId>,
) -> GeoViewProvenance {
    let snapshot = &resolved.snapshot;
    GeoViewProvenance {
        snapshot_id: snapshot.id.clone(),
        source_revision: snapshot.source_revision.clone(),
        selection: snapshot.selection.clone(),
        selection_fingerprint: snapshot.selection_fingerprint.clone(),
        content_fingerprint: snapshot.content_fingerprint.clone(),
        source_ids: ids
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    }
}

fn soil_parameter_issues(soil: &GeoSoilRecord) -> Vec<GeoSoilParameterIssue> {
    let parameters = &soil.parameters;
    [
        ("unit_weight_kn_m3", &parameters.unit_weight_kn_m3),
        ("cohesion_kpa", &parameters.cohesion_kpa),
        ("friction_angle_deg", &parameters.friction_angle_deg),
        ("elastic_modulus_kpa", &parameters.elastic_modulus_kpa),
        ("poisson_ratio", &parameters.poisson_ratio),
    ]
    .into_iter()
    .filter_map(|(name, parameter)| {
        let (status, reasons) = match parameter {
            Parameter::Known { .. } => return None,
            Parameter::Missing { reason } => (QueryStatus::Unknown, vec![reason.clone()]),
            Parameter::Conflicting { .. } => (
                QueryStatus::Conflicting,
                vec!["SOURCE_PARAMETER_CONFLICTING".into()],
            ),
        };
        Some(GeoSoilParameterIssue {
            soil_id: soil.id.clone(),
            parameter: name.into(),
            status,
            reasons,
        })
    })
    .collect()
}

fn water_view(resolved: &ResolvedGeoSnapshot) -> GeoWaterView {
    let (observations, surface_status, reasons) = match &resolved.scenario.water {
        WaterScenario::Unknown => (
            Vec::new(),
            QueryStatus::Unknown,
            vec!["WATER_SCENARIO_UNKNOWN".into()],
        ),
        WaterScenario::ExplicitDry { .. } => (
            Vec::new(),
            QueryStatus::Unsupported,
            vec!["EXPLICIT_DRY_ASSUMPTION_NO_WATER_SURFACE".into()],
        ),
        WaterScenario::Observations { observation_ids } => (
            observation_ids
                .iter()
                .map(|id| resolved.snapshot.records.water_observations[id].clone())
                .collect(),
            QueryStatus::Unsupported,
            vec!["DATED_POINT_OBSERVATIONS_ARE_NOT_AN_INTERPOLATED_WATER_SURFACE".into()],
        ),
    };
    GeoWaterView {
        scenario: resolved.scenario.water.clone(),
        observations,
        surface_status,
        reasons,
    }
}

/// Builds exact surface facets only for completely supported declared cells.
/// Unknown-zone intersections omit a whole cell; no triangle bridges the hole.
/// Pinched contacts remain coincident surfaces with the original IGE identity.
/// No vertical extrusion, extrapolation, water interpolation or solve occurs.
pub fn build_geo_model_view(resolved: &ResolvedGeoSnapshot) -> Result<GeoModelView, GeoError> {
    let (records, model) = geometry::model_for_query(resolved)?;
    let cells = geometry::mesh_cell_columns(resolved)?;
    let mut terrain_facets = Vec::with_capacity(cells.len());
    let mut contact_meshes: Vec<_> = model
        .contacts
        .iter()
        .map(|contact| GeoContactMesh {
            horizon_id: contact.id.clone(),
            ige_id: contact.ige_id.clone(),
            facets: Vec::new(),
        })
        .collect();
    let mut omitted_cells = Vec::new();
    let mut reasons = BTreeSet::new();
    let mut status = QueryStatus::Known;
    for (triangle_id, answers) in cells {
        if answers
            .iter()
            .any(|answer| answer.status != QueryStatus::Known || answer.column.is_none())
        {
            let cell_status = if answers.iter().any(|a| a.status == QueryStatus::Conflicting) {
                QueryStatus::Conflicting
            } else if answers.iter().any(|a| a.status == QueryStatus::Unsupported) {
                QueryStatus::Unsupported
            } else {
                QueryStatus::Unknown
            };
            if status != QueryStatus::Conflicting {
                if cell_status == QueryStatus::Conflicting || status != QueryStatus::Unsupported {
                    status = cell_status;
                }
            }
            let cell_reasons: Vec<_> = answers
                .iter()
                .flat_map(|a| a.reasons.iter().cloned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            reasons.extend(cell_reasons.iter().cloned());
            omitted_cells.push(GeoMeshCellOmission {
                triangle_id,
                status: cell_status,
                reasons: cell_reasons,
                source_ids: answers
                    .iter()
                    .flat_map(|a| a.source_ids.iter().cloned())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            });
            continue;
        }
        let columns: [&GroundColumn; 3] =
            std::array::from_fn(|i| answers[i].column.as_ref().expect("checked column"));
        let source_ids: Vec<_> = columns
            .iter()
            .flat_map(|column| column.source_ids.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        terrain_facets.push(GeoSurfaceFacet {
            triangle_id: triangle_id.clone(),
            vertices_m: std::array::from_fn(|i| {
                [
                    columns[i].xy_m[0],
                    columns[i].xy_m[1],
                    columns[i].terrain_abs_m,
                ]
            }),
            pinched_vertices: [false; 3],
            source_ids: source_ids.clone(),
        });
        for (index, mesh) in contact_meshes.iter_mut().enumerate() {
            mesh.facets.push(GeoSurfaceFacet {
                triangle_id: triangle_id.clone(),
                vertices_m: std::array::from_fn(|i| {
                    [
                        columns[i].xy_m[0],
                        columns[i].xy_m[1],
                        columns[i].layers[index].bottom_abs_m,
                    ]
                }),
                pinched_vertices: std::array::from_fn(|i| columns[i].layers[index].pinched),
                source_ids: source_ids.clone(),
            });
        }
    }
    if model.triangles.is_empty() {
        status = QueryStatus::Unknown;
        reasons.insert("NO_EXPLICIT_TIN_CELLS".into());
    }
    let soils: Vec<_> = records.soils.values().cloned().collect();
    Ok(GeoModelView {
        provenance: provenance(resolved, records.sources.keys().cloned()),
        model_id: model.id.clone(),
        name: model.name.clone(),
        frame: model.frame.clone(),
        method: model.interpolation,
        status,
        reasons: reasons.into_iter().collect(),
        terrain_facets,
        contact_meshes,
        omitted_cells,
        boreholes: model
            .borehole_ids
            .iter()
            .map(|id| records.boreholes[id].clone())
            .collect(),
        iges: records.iges.values().cloned().collect(),
        parameter_issues: soils.iter().flat_map(soil_parameter_issues).collect(),
        soils,
        sections: model
            .section_ids
            .iter()
            .map(|id| records.sections[id].clone())
            .collect(),
        water: water_view(resolved),
        sources: records.sources.values().cloned().collect(),
    })
}

/// Queries a section actually listed by the selected model. Uses the existing
/// station/boundary kernel and adds the saved interpretation's source IDs.
pub fn query_saved_section(
    resolved: &ResolvedGeoSnapshot,
    section_id: &GeoSectionId,
    max_spacing_m: f64,
) -> Result<GeoQueryResult, GeoError> {
    let (records, model) = geometry::model_for_query(resolved)?;
    if !model.section_ids.contains(section_id) {
        return Err(GeoError::MissingReference {
            entity: "selected model section".into(),
            id: section_id.to_string(),
        });
    }
    let section = &records.sections[section_id];
    let mut result = geometry::query_section(resolved, &section.polyline_xy_m, max_spacing_m)?;
    result.source_ids.extend(section.source_ids.iter().cloned());
    result.source_ids.sort();
    result.source_ids.dedup();
    Ok(result)
}

/// Exact finite-f64 Z containment over the existing bounded XY column. A point
/// exactly on an internal contact returns all touching layers and Unknown,
/// rather than choosing one soil or assigning volume to a pinched layer.
/// Terrain and model-base endpoints retain the single modeled-side layer with
/// explicit OnTerrain/OnModelBase locations; no coverage is implied beyond it.
/// Known identifies a layer only; raw missing/conflicting parameters survive.
pub fn query_material_at(
    resolved: &ResolvedGeoSnapshot,
    xyz_m: [f64; 3],
) -> Result<GeoMaterialQueryResult, GeoError> {
    for (axis, value) in xyz_m.iter().enumerate() {
        if !value.is_finite() || value.abs() > MAX_ABS_COORDINATE_M {
            return Err(GeoError::InvalidInput {
                path: format!("material.xyz_m[{axis}]"),
                message: "coordinate must be finite and within model bounds".into(),
            });
        }
    }
    let answer = geometry::query_column(resolved, [xyz_m[0], xyz_m[1]])?;
    let mut result = GeoMaterialQueryResult {
        xyz_m,
        status: answer.status,
        location: GeoMaterialLocation::Unresolved,
        candidates: Vec::new(),
        parameter_issues: Vec::new(),
        column: answer.column,
        reasons: answer.reasons,
        provenance: provenance(resolved, answer.source_ids),
    };
    let Some(column) = &result.column else {
        return Ok(result);
    };
    let z = xyz_m[2];
    if z > column.terrain_abs_m {
        result.status = QueryStatus::OutsideCoverage;
        result.location = GeoMaterialLocation::AboveTerrain;
        result.reasons.push("POINT_ABOVE_TERRAIN".into());
        return Ok(result);
    }
    let Some(last) = column.layers.last() else {
        return Ok(result);
    };
    if z < last.bottom_abs_m {
        result.status = QueryStatus::OutsideCoverage;
        result.location = GeoMaterialLocation::BelowModel;
        result
            .reasons
            .push("POINT_BELOW_INVESTIGATED_MODEL_BASE".into());
        return Ok(result);
    }
    let records = &resolved.snapshot.records;
    for layer in &column.layers {
        if z <= layer.top_abs_m && z >= layer.bottom_abs_m {
            let ige = records.iges[&layer.ige_id].clone();
            let soil = records.soils[&ige.soil_id].clone();
            let parameters = &soil.parameters;
            for parameter in [
                &parameters.unit_weight_kn_m3,
                &parameters.cohesion_kpa,
                &parameters.friction_angle_deg,
                &parameters.elastic_modulus_kpa,
                &parameters.poisson_ratio,
            ] {
                match parameter {
                    Parameter::Known { source_ids, .. } => result
                        .provenance
                        .source_ids
                        .extend(source_ids.iter().cloned()),
                    Parameter::Conflicting { candidates } => {
                        for candidate in candidates {
                            result
                                .provenance
                                .source_ids
                                .extend(candidate.source_ids.iter().cloned());
                        }
                    }
                    Parameter::Missing { .. } => {}
                }
            }
            result.parameter_issues.extend(soil_parameter_issues(&soil));
            result.candidates.push(GeoMaterialMatch {
                layer: layer.clone(),
                ige,
                soil,
            });
        }
    }
    if result.candidates.len() == 1 && !result.candidates[0].layer.pinched {
        result.location = if z == column.terrain_abs_m {
            GeoMaterialLocation::OnTerrain
        } else if z == last.bottom_abs_m {
            GeoMaterialLocation::OnModelBase
        } else {
            GeoMaterialLocation::WithinLayer
        };
        result.status = QueryStatus::Known;
    } else {
        result.location = GeoMaterialLocation::ContactBoundary;
        result.status = QueryStatus::Unknown;
        result
            .reasons
            .push("CONTACT_BOUNDARY_HAS_NO_UNIQUE_OCCUPIED_MATERIAL".into());
    }
    result.parameter_issues.sort_by(|a, b| {
        a.soil_id
            .cmp(&b.soil_id)
            .then_with(|| a.parameter.cmp(&b.parameter))
    });
    result.parameter_issues.dedup();
    result.provenance.source_ids.sort();
    result.provenance.source_ids.dedup();
    Ok(result)
}

impl ResolvedGeoSnapshot {
    pub fn model_view(&self) -> Result<GeoModelView, GeoError> {
        build_geo_model_view(self)
    }
    pub fn material_at(&self, xyz_m: [f64; 3]) -> Result<GeoMaterialQueryResult, GeoError> {
        query_material_at(self, xyz_m)
    }
    pub fn saved_section(
        &self,
        id: &GeoSectionId,
        spacing_m: f64,
    ) -> Result<GeoQueryResult, GeoError> {
        query_saved_section(self, id, spacing_m)
    }
}
