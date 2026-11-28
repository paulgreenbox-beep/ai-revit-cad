//! Reference-only saved model-view descriptors. No generated mesh is stored.
//! Persistence admission is a separate feature gate; DTO validation grants none.
use crate::CoreError;
use km_joint_core::{ConnectedMemberRef, JointId};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;
use structural_configurator::SemanticId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelViewPreset {
    Plan,
    Front,
    Side,
    Isometric,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModelViewSelection {
    AllStructure {
        building_id: SemanticId,
    },
    Section {
        building_id: SemanticId,
        section_id: SemanticId,
    },
    Members {
        #[serde(deserialize_with = "unique_members")]
        members: BTreeSet<ConnectedMemberRef>,
    },
    Joint {
        joint_id: JointId,
        include_connected_members: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSectionPlane {
    pub origin_m: [f64; 3],
    pub normal: [f64; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelViewSpec {
    pub schema_version: u32,
    pub preset: ModelViewPreset,
    pub selection: Vec<ModelViewSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section_plane: Option<ModelSectionPlane>,
}

fn unique_members<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeSet<ConnectedMemberRef>, D::Error> {
    let values = Vec::<ConnectedMemberRef>::deserialize(deserializer)?;
    let count = values.len();
    if count > 20_000 {
        return Err(serde::de::Error::custom(
            "model member selection exceeds limit",
        ));
    }
    let unique: BTreeSet<_> = values.into_iter().collect();
    if unique.len() != count {
        return Err(serde::de::Error::custom("duplicate model member reference"));
    }
    Ok(unique)
}

pub fn validate_model_view(spec: &ModelViewSpec) -> Result<(), CoreError> {
    let fail = |message: &str| CoreError::InvalidDocument(format!("model view: {message}"));
    let id_ok = |id: &SemanticId| !id.as_str().trim().is_empty() && id.as_str().len() <= 512;
    if spec.schema_version != 1 || spec.selection.is_empty() || spec.selection.len() > 4096 {
        return Err(fail("unsupported schema or selection count"));
    }
    if spec
        .selection
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .len()
        != spec.selection.len()
    {
        return Err(fail("duplicate source selection"));
    }
    let mut member_count = 0usize;
    for source in &spec.selection {
        match source {
            ModelViewSelection::AllStructure { building_id } => {
                if !id_ok(building_id) {
                    return Err(fail("invalid building ID"));
                }
            }
            ModelViewSelection::Section {
                building_id,
                section_id,
            } => {
                if !id_ok(building_id) || !id_ok(section_id) {
                    return Err(fail("invalid section reference"));
                }
            }
            ModelViewSelection::Members { members } => {
                member_count += members.len();
                if members.is_empty()
                    || member_count > 20_000
                    || members
                        .iter()
                        .any(|m| !id_ok(&m.building_id) || !id_ok(&m.member_id))
                {
                    return Err(fail("invalid or oversized member selection"));
                }
            }
            ModelViewSelection::Joint { joint_id, .. } => {
                if joint_id.get() == 0 {
                    return Err(fail("zero joint ID"));
                }
            }
        }
    }
    if let Some(plane) = spec.section_plane {
        if plane
            .origin_m
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 1e9)
            || plane.normal.iter().any(|v| !v.is_finite())
            || (plane.normal.iter().map(|v| v * v).sum::<f64>() - 1.0).abs() > 1e-8
        {
            return Err(fail(
                "section plane requires bounded metre origin and unit normal",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_spec_has_no_geometry_and_rejects_invalid_plane_or_sources() {
        let mut spec = ModelViewSpec {
            schema_version: 1,
            preset: ModelViewPreset::Front,
            selection: vec![ModelViewSelection::AllStructure {
                building_id: SemanticId::new("fixture").unwrap(),
            }],
            section_plane: None,
        };
        validate_model_view(&spec).unwrap();
        spec.section_plane = Some(ModelSectionPlane {
            origin_m: [0., 0., 0.],
            normal: [0., 0., 0.],
        });
        assert!(validate_model_view(&spec).is_err());
        spec.section_plane = None;
        spec.selection.push(spec.selection[0].clone());
        assert!(validate_model_view(&spec).is_err());
    }
}
