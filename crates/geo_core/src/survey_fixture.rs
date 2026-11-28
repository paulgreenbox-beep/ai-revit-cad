//! Source assumptions for GEO-003. Expected results live in independent tests
//! and evidence, never in the production query/mesh implementation.
use crate::*;
use std::collections::BTreeMap;

pub const SYNTHETIC_SURVEY_MODEL_ID: &str = "GEO-SURVEY-001";
pub const SYNTHETIC_SURVEY_SCENARIO_ID: &str = "WATER-SURVEY-001";

fn known(value: f64, unit: ParameterUnit, source: &SourceId) -> Parameter<f64> {
    Parameter::Known {
        value,
        source_ids: vec![source.clone()],
        metadata: ParameterMetadata {
            unit,
            value_class: ValueClass::Synthetic,
            strength_context: StrengthContext::NotApplicable,
            saturation: SaturationContext::Unspecified,
            confidence_class: ConfidenceClass::Synthetic,
            engineering_verified: false,
            source_page_or_record: Some("GEO003 synthetic source table".into()),
            source_date: None,
            source_revision: Some("geo003-synthetic-v1".into()),
        },
    }
}

/// Four vertical boreholes, three IGE, sloping terrain, variable thickness and
/// an east-edge middle-layer pinch. Dates/values are synthetic assumptions.
/// Water observations are deliberately not an explicit dry scenario.
pub fn synthetic_survey_state() -> Result<GeoState, GeoError> {
    let survey = SourceId::new("SRC-GEO003-SURVEY")?;
    let logs = SourceId::new("SRC-GEO003-LOGS")?;
    let interpretation = SourceId::new("SRC-GEO003-INTERPRETATION")?;
    let water = SourceId::new("SRC-GEO003-WATER")?;
    let mut records = GeoRecords::default();
    for (id, title, reference) in [
        (
            &survey,
            "Synthetic collars",
            "A(0,0,100), B(20,0,102), C(20,10,104), D(0,10,102); local metres",
        ),
        (
            &logs,
            "Synthetic layer and material assumptions",
            "t1=2+0.05x, t2=3(1-x/20), t3=5+0.1y; no real site data",
        ),
        (
            &interpretation,
            "Explicit synthetic interpretation",
            "ABC and ACD cells; middle layer pinches at B,C; two source section polylines",
        ),
        (
            &water,
            "Synthetic dated point water observations",
            "Separate seasonal point observations; no temporal or spatial water interpolation",
        ),
    ] {
        records.sources.insert(
            id.clone(),
            SourceRecord {
                id: id.clone(),
                title: title.into(),
                origin: SourceOrigin::Synthetic,
                reference: reference.into(),
                content_sha256: None,
                observed_at: None,
                revision: 1,
                source_page_or_record: Some("GEO003 source assumptions v1".into()),
                source_date: None,
                source_revision: Some("geo003-synthetic-v1".into()),
            },
        );
    }
    let mut ige_ids = Vec::new();
    for (suffix, name, gamma, c, phi, elastic) in [
        ("FILL", "Synthetic fill", 18.0, 5.0, 22.0, Some(8000.0)),
        ("LOAM", "Synthetic loam", 19.0, 18.0, 24.0, Some(18000.0)),
        ("SAND", "Synthetic sand", 19.5, 0.0, 32.0, None),
    ] {
        let soil_id = GeoSoilId::new(format!("SOIL-GEO003-{suffix}"))?;
        let ige_id = IgeId::new(format!("IGE-GEO003-{suffix}"))?;
        let mut cohesion = known(c, ParameterUnit::Kpa, &logs);
        let mut friction = known(phi, ParameterUnit::Degree, &logs);
        for parameter in [&mut cohesion, &mut friction] {
            if let Parameter::Known { metadata, .. } = parameter {
                metadata.strength_context = StrengthContext::EffectiveDrained;
            }
        }
        records.soils.insert(
            soil_id.clone(),
            GeoSoilRecord {
                id: soil_id.clone(),
                name: name.into(),
                revision: 1,
                parameters: SoilParameters {
                    unit_weight_kn_m3: known(gamma, ParameterUnit::KnPerM3, &logs),
                    cohesion_kpa: cohesion,
                    friction_angle_deg: friction,
                    elastic_modulus_kpa: elastic
                        .map(|v| known(v, ParameterUnit::Kpa, &logs))
                        .unwrap_or(Parameter::Missing {
                            reason: "NOT_PROVIDED_IN_SYNTHETIC_SAND_SOURCE".into(),
                        }),
                    poisson_ratio: Parameter::Missing {
                        reason: "NOT_PROVIDED_IN_SYNTHETIC_SOURCE".into(),
                    },
                },
            },
        );
        records.iges.insert(
            ige_id.clone(),
            IgeRecord {
                id: ige_id.clone(),
                name: name.into(),
                soil_id,
                source_ids: vec![logs.clone()],
                revision: 1,
            },
        );
        ige_ids.push(ige_id);
    }
    let mut well_ids = Vec::new();
    let mut elevations: [BTreeMap<BoreholeId, Parameter<f64>>; 3] =
        std::array::from_fn(|_| BTreeMap::new());
    for (suffix, x, y) in [
        ("A", 0.0, 0.0),
        ("B", 20.0, 0.0),
        ("C", 20.0, 10.0),
        ("D", 0.0, 10.0),
    ] {
        let id = BoreholeId::new(format!("BH-GEO003-{suffix}"))?;
        let terrain = 100.0 + 0.1 * x + 0.2 * y;
        let thickness = [2.0 + 0.05 * x, 3.0 * (1.0 - x / 20.0), 5.0 + 0.1 * y];
        let mut top_depth = 0.0;
        let mut intervals = Vec::new();
        for layer in 0..3 {
            let bottom_depth = top_depth + thickness[layer];
            // A pinched interpretation has no positive-depth log interval.
            if bottom_depth > top_depth {
                intervals.push(BoreholeInterval {
                    id: BoreholeIntervalId::new(format!("{id}-L{}", layer + 1))?,
                    top_depth_m: top_depth,
                    bottom_depth_m: bottom_depth,
                    ige_id: ige_ids[layer].clone(),
                    source_ids: vec![logs.clone()],
                });
            }
            elevations[layer].insert(
                id.clone(),
                known(
                    terrain - bottom_depth,
                    ParameterUnit::Metre,
                    &interpretation,
                ),
            );
            top_depth = bottom_depth;
        }
        records.boreholes.insert(
            id.clone(),
            Borehole {
                id: id.clone(),
                collar_m: [x, y, terrain],
                source_ids: vec![logs.clone(), survey.clone()],
                intervals,
                revision: 1,
                total_depth_m: known(top_depth, ParameterUnit::Metre, &logs),
                drilling_date: Some("2026-03-01".into()),
                crs: Some("SYNTHETIC_LOCAL_METRES".into()),
                collar_vertical_datum: Some("SYNTHETIC_Z_UP".into()),
                depth_datum: "BELOW_COLLAR".into(),
                survey_source_ids: vec![survey.clone()],
                evidence_source_ids: vec![logs.clone()],
            },
        );
        well_ids.push(id);
    }
    let model_id = GroundModelId::new(SYNTHETIC_SURVEY_MODEL_ID)?;
    let mut section_ids = Vec::new();
    for (name, y) in [
        ("SECTION-GEO003-SOUTH", 0.0),
        ("SECTION-GEO003-NORTH", 10.0),
    ] {
        let id = GeoSectionId::new(name)?;
        records.sections.insert(
            id.clone(),
            InterpretedSection {
                id: id.clone(),
                model_id: model_id.clone(),
                polyline_xy_m: vec![[0.0, y], [20.0, y]],
                source_ids: vec![interpretation.clone()],
                revision: 1,
            },
        );
        section_ids.push(id);
    }
    let contacts = elevations
        .into_iter()
        .enumerate()
        .map(|(index, elevations_abs_m)| {
            Ok(LayerContact {
                id: HorizonId::new(format!("H-GEO003-{}", index + 1))?,
                ige_id: ige_ids[index].clone(),
                elevations_abs_m,
                source_ids: vec![interpretation.clone()],
                vertical_datum: Some("SYNTHETIC_Z_UP".into()),
            })
        })
        .collect::<Result<Vec<_>, GeoError>>()?;
    records.models.insert(
        model_id.clone(),
        GroundModel {
            id: model_id.clone(),
            name: "GEO003 synthetic sloping/pinching survey".into(),
            frame: GeoCoordinateFrame {
                name: "Synthetic local metric frame".into(),
                crs: Some("SYNTHETIC_LOCAL_METRES".into()),
                vertical_datum: Some("SYNTHETIC_Z_UP".into()),
                missing_borehole_crs: MissingBoreholeCrsPolicy::RequireExplicit,
            },
            borehole_ids: well_ids.clone(),
            triangles: vec![
                GeoTriangle {
                    id: TriangleId::new("GEO003-ABC")?,
                    vertices: [
                        well_ids[0].clone(),
                        well_ids[1].clone(),
                        well_ids[2].clone(),
                    ],
                    source_ids: vec![interpretation.clone()],
                },
                GeoTriangle {
                    id: TriangleId::new("GEO003-ACD")?,
                    vertices: [
                        well_ids[0].clone(),
                        well_ids[2].clone(),
                        well_ids[3].clone(),
                    ],
                    source_ids: vec![interpretation.clone()],
                },
            ],
            contacts,
            allow_pinch: true,
            unknown_zones: Vec::new(),
            interpolation: InterpolationMethod::ExplicitTinPiecewisePlanar,
            source_ids: vec![survey, logs, interpretation],
            section_ids,
            revision: 1,
        },
    );
    let mut observation_ids = Vec::new();
    for (name, xy_m, elevation, date) in [
        ("W-GEO003-A-SPRING", [0.0, 0.0], Some(98.0), "2026-04-15"),
        ("W-GEO003-A-AUTUMN", [0.0, 0.0], Some(97.5), "2026-10-01"),
        ("W-GEO003-C-SPRING", [20.0, 10.0], Some(100.0), "2026-04-15"),
        ("W-GEO003-D-UNREAD", [0.0, 10.0], None, "2026-04-15"),
    ] {
        let id = WaterObservationId::new(name)?;
        records.water_observations.insert(
            id.clone(),
            WaterObservation {
                id: id.clone(),
                xy_m,
                elevation_abs_m: elevation
                    .map(|v| known(v, ParameterUnit::Metre, &water))
                    .unwrap_or(Parameter::Missing {
                        reason: "NO_READING_IN_SYNTHETIC_RECORD".into(),
                    }),
                observed_at: Some(date.into()),
                revision: 1,
            },
        );
        observation_ids.push(id);
    }
    let scenario_id = GroundScenarioId::new(SYNTHETIC_SURVEY_SCENARIO_ID)?;
    records.scenarios.insert(
        scenario_id.clone(),
        GeoScenario {
            id: scenario_id,
            name: "Synthetic dated observations, no derived water surface".into(),
            model_id,
            water: WaterScenario::Observations { observation_ids },
            source_ids: vec![water],
            revision: 1,
        },
    );
    let state = GeoState {
        records,
        head_revision: Some(GeoSourceRevision {
            document_uuid: "GEO003-SYNTHETIC-SOURCE-ONLY".into(),
            operation_id: 1,
        }),
        snapshots: BTreeMap::new(),
    };
    validate_geo_state(&state)?;
    Ok(state)
}
