use cad_command_core::CommandBatch;
use cad_scene_core::{FitTarget, SceneBuildOptions, SourceIdentity};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;
use viewer_core::Aabb;

pub const REQUEST_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectRequest {
    pub schema_version: u32,
    pub project: ProjectInput,
    #[serde(default)]
    pub batches: Vec<CommandBatch>,
    #[serde(default)]
    pub collision_baseline: Option<BaselineLedgerInput>,
    #[serde(default)]
    pub joint_plan: Option<crate::joint_plan::JointPlanRequest>,
    #[serde(default)]
    pub history_action: Option<HistoryAction>,
    #[serde(default)]
    pub scene: SceneBuildOptions,
    #[serde(default)]
    pub render: RenderRequest,
    #[serde(default)]
    pub clashes: ClashRequest,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryAction {
    Undo,
    Redo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineLedgerInput {
    pub ledger_path: PathBuf,
    pub ledger_sha256: String,
    pub receipt_path: PathBuf,
    pub receipt_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProjectInput {
    New {
        name: String,
    },
    Open {
        path: PathBuf,
        sha256: String,
        document_uuid: String,
        revision: u64,
        document_fingerprint: String,
    },
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    #[default]
    OrthographicIsometric,
    PerspectiveIsometric,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RenderRequest {
    pub width: u32,
    pub height: u32,
    pub fit: FitTarget,
    pub projection: Projection,
    pub vertical_span_m: Option<f64>,
    pub selected_sources: BTreeSet<SourceIdentity>,
    pub reveal_hidden_conflicts: bool,
    pub preset: Option<ViewPreset>,
    pub focus: Option<RenderFocus>,
    pub cad_quality: Option<CadQualityRequest>,
    pub isolate_focus: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewPreset {
    Front,
    Side,
    Plan,
    Isometric,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RenderFocus {
    Joint {
        joint_id: km_joint_core::JointId,
        context_radius_m: f64,
    },
    SourcePair {
        source_a: SourceIdentity,
        source_b: SourceIdentity,
        collision_id: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CadQualityRequest {
    pub aa_grid: u8,
    pub edges: bool,
    pub edge_width_px: f64,
    pub force_opaque: bool,
}
impl Default for CadQualityRequest {
    fn default() -> Self {
        Self {
            aa_grid: 2,
            edges: true,
            edge_width_px: 1.0,
            force_opaque: true,
        }
    }
}
impl Default for RenderRequest {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fit: FitTarget::Building,
            projection: Projection::OrthographicIsometric,
            vertical_span_m: None,
            selected_sources: BTreeSet::new(),
            reveal_hidden_conflicts: true,
            preset: None,
            focus: None,
            cad_quality: None,
            isolate_focus: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClashRequest {
    pub geometry_scope: ClashGeometryScope,
    pub clearance_m: f64,
    pub tolerance_m: f64,
    pub explicit_joints: Vec<JointRequest>,
}
impl Default for ClashRequest {
    fn default() -> Self {
        Self {
            geometry_scope: ClashGeometryScope::ConservativeSourceGeometry,
            clearance_m: 0.03,
            tolerance_m: 1e-8,
            explicit_joints: Vec::new(),
        }
    }
}

/// A display mesh does not attest its source BIM solid. Diagnostic mesh-only
/// verification therefore requires an explicit input choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClashGeometryScope {
    #[default]
    ConservativeSourceGeometry,
    DiagnosticClosedTriangleMeshes,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointRequest {
    pub source_a: SourceIdentity,
    pub source_b: SourceIdentity,
    pub connection_id: String,
    pub allowed_contact_region: Option<Aabb>,
    #[serde(default)]
    pub source_node_id: Option<structural_configurator::SemanticId>,
    #[serde(default)]
    pub assumption: Option<String>,
}

/// serde_ignored catches unknown fields even inside Core's older Command DTOs.
pub fn decode_request(bytes: &[u8]) -> Result<DirectRequest, String> {
    reject_duplicate_json_keys(bytes)?;
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let mut unknown = Vec::new();
    let request: DirectRequest =
        serde_ignored::deserialize(&mut deserializer, |path| unknown.push(path.to_string()))
            .map_err(|e| format!("invalid typed request: {e}"))?;
    deserializer.end().map_err(|e| e.to_string())?;
    if !unknown.is_empty() {
        return Err(format!("unknown request fields: {}", unknown.join(", ")));
    }
    if request.schema_version != REQUEST_VERSION {
        return Err("unsupported request schema version".into());
    }
    if request.history_action.is_some()
        && (!request.batches.is_empty()
            || request.joint_plan.is_some()
            || !matches!(request.project, ProjectInput::Open { .. }))
    {
        return Err("history action requires a bound existing project and no other edits".into());
    }
    if let Some(baseline) = &request.collision_baseline {
        crate::validate_sha(&baseline.ledger_sha256)?;
        crate::validate_sha(&baseline.receipt_sha256)?;
    }
    if request.render.width == 0
        || request.render.height == 0
        || request.render.width > 4096
        || request.render.height > 4096
        || u64::from(request.render.width) * u64::from(request.render.height) > 8_388_608
    {
        return Err("render dimensions exceed the admitted pixel budget".into());
    }
    if request.render.isolate_focus && request.render.focus.is_none() {
        return Err("isolate_focus requires an explicit source focus".into());
    }
    if let Some(quality) = &request.render.cad_quality {
        if !matches!(quality.aa_grid, 1 | 2 | 4)
            || !quality.edge_width_px.is_finite()
            || !(0.25..=8.0).contains(&quality.edge_width_px)
        {
            return Err("invalid bounded CAD quality parameters".into());
        }
    }
    if let Some(focus) = &request.render.focus {
        match focus {
            RenderFocus::Joint {
                context_radius_m, ..
            } => {
                if !context_radius_m.is_finite() || !(0.01..=10.0).contains(context_radius_m) {
                    return Err("joint context radius must be 0.01..10 metres".into());
                }
            }
            RenderFocus::SourcePair {
                source_a,
                source_b,
                collision_id,
            } => {
                if source_a == source_b
                    || collision_id
                        .as_ref()
                        .is_some_and(|s| s.is_empty() || s.len() > 128)
                {
                    return Err("invalid source-pair focus".into());
                }
            }
        }
    }
    if request
        .render
        .vertical_span_m
        .is_some_and(|v| !v.is_finite() || v <= 0.0 || v > 1e6)
    {
        return Err("orthographic vertical span must be bounded positive metres".into());
    }
    if matches!(request.render.projection, Projection::PerspectiveIsometric)
        && request.render.vertical_span_m.is_some()
    {
        return Err("vertical_span_m applies only to orthographic projection".into());
    }
    if !request.clashes.clearance_m.is_finite()
        || !(0.0..=10.0).contains(&request.clashes.clearance_m)
        || !request.clashes.tolerance_m.is_finite()
        || !(1e-12..=1e-3).contains(&request.clashes.tolerance_m)
    {
        return Err("clash tolerances must be bounded metre values".into());
    }
    if request.clashes.explicit_joints.len() > 10_000
        || request.render.selected_sources.len() > 10_000
    {
        return Err("too many joint/selection records".into());
    }
    for joint in &request.clashes.explicit_joints {
        if joint.source_node_id.is_none() || joint.allowed_contact_region.is_none() {
            return Err("CLI v1 joints require an explicit source node and contact region".into());
        }
        if joint.source_a == joint.source_b
            || joint.connection_id.trim().is_empty()
            || joint.connection_id.len() > 128
        {
            return Err("invalid explicit joint identity".into());
        }
        if joint.assumption.as_ref().is_some_and(|s| s.len() > 4096) {
            return Err("joint assumption note exceeds limit".into());
        }
    }
    Ok(request)
}

/// A bounded preliminary structural pass rejects duplicate keys at every depth.
fn reject_duplicate_json_keys(bytes: &[u8]) -> Result<(), String> {
    struct Unique;
    impl<'de> Deserialize<'de> for Unique {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct Visitor;
            impl<'de> serde::de::Visitor<'de> for Visitor {
                type Value = Unique;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("unambiguous JSON")
                }
                fn visit_map<M: serde::de::MapAccess<'de>>(
                    self,
                    mut map: M,
                ) -> Result<Unique, M::Error> {
                    let mut keys = BTreeSet::new();
                    while let Some(key) = map.next_key::<String>()? {
                        if !keys.insert(key) {
                            return Err(serde::de::Error::custom("duplicate JSON key"));
                        }
                        map.next_value::<Unique>()?;
                    }
                    Ok(Unique)
                }
                fn visit_seq<S: serde::de::SeqAccess<'de>>(
                    self,
                    mut seq: S,
                ) -> Result<Unique, S::Error> {
                    while seq.next_element::<Unique>()?.is_some() {}
                    Ok(Unique)
                }
                fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_string<E: serde::de::Error>(self, _: String) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_unit<E: serde::de::Error>(self) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_none<E: serde::de::Error>(self) -> Result<Unique, E> {
                    Ok(Unique)
                }
            }
            d.deserialize_any(Visitor)
        }
    }
    let mut d = serde_json::Deserializer::from_slice(bytes);
    Unique::deserialize(&mut d).map_err(|e| e.to_string())?;
    d.end().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_decoder_rejects_duplicate_and_hidden_core_command_fields() {
        assert!(reject_duplicate_json_keys(br#"{"a":{"x":1,"x":2}}"#).is_err());
        assert!(reject_duplicate_json_keys(br#"{"a":[1,true,null,{"x":"ok"}]}"#).is_ok());
        let valid = br#"{"schema_version":1,"project":{"kind":"new","name":"synthetic"},"batches":[{"version":1,"command_id":"one","expected_revision":0,"expected_fingerprint":null,"commands":[{"create_level":{"name":"L0","elevation_m":0,"height_m":null,"hidden_field":true}}]}]}"#;
        assert!(decode_request(valid).is_err());
        let valid = String::from_utf8(valid.to_vec())
            .unwrap()
            .replace(",\"hidden_field\":true", "");
        assert!(decode_request(valid.as_bytes()).is_ok());
    }

    #[test]
    fn diagnostic_scope_requires_explicit_choice_and_joints_require_source_binding() {
        let minimal = br#"{"schema_version":1,"project":{"kind":"new","name":"synthetic"}}"#;
        assert_eq!(
            decode_request(minimal).unwrap().clashes.geometry_scope,
            ClashGeometryScope::ConservativeSourceGeometry
        );
        let mut example = crate::sample::demo_request("before").unwrap();
        assert!(!example.clashes.explicit_joints.is_empty());
        let bytes = serde_json::to_vec(&example).unwrap();
        assert_eq!(
            decode_request(&bytes).unwrap().clashes.geometry_scope,
            ClashGeometryScope::DiagnosticClosedTriangleMeshes
        );
        example.clashes.explicit_joints[0].source_node_id = None;
        assert!(decode_request(&serde_json::to_vec(&example).unwrap()).is_err());
    }
}
