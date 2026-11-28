//! Derived collision ledger. Physical facts and construction intent are separate.
//! This module does not edit members or attest connection capacity.
use ai_revit_core::{Document, JointId};
use cad_scene_core::{SceneManifest, SceneSourceBinding, SourceIdentity, StructuralSourceKind};
use clash_core::{ClashClassification, ClashFinding, ClashReport};
use km_joint_core::{ContactEndpoint, JointComponentId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use structural_configurator::SemanticId;
use viewer_core::ObjectId;

const MAX_JOINT_PARTICIPATION_ASSOCIATIONS: usize = 100_000;
const PHYSICAL_GEOMETRY_SCOPE: &str = "DIAGNOSTIC_CLOSED_TRIANGLE_MESHES";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PhysicalGeometry {
    Separated,
    Clearance,
    Touching,
    Penetration,
    SelfIntersection,
    Unverified,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConstructiveIntent {
    NoConnectionExpected,
    ConnectionRequired,
    ConnectionDeclared,
    IndependentMembers,
    ExpansionJoint,
    UnknownIntent,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CheckOutcome {
    GeometryRepaired,
    ConstructivelyResolvedInDeclaredScope,
    UnresolvedClash,
    InsufficientGeometry,
    ConnectionNotVerified,
}

#[derive(Clone, Debug, Serialize)]
pub struct CollisionRow {
    pub collision_id: String,
    pub identity_origin: &'static str,
    pub source_pair_key: String,
    pub source_document_uuid: String,
    pub baseline_revision: u64,
    pub source_document_fingerprint: String,
    pub scene_fingerprint: String,
    pub source_finding_index: usize,
    pub section_ids: BTreeSet<String>,
    pub source_a: SceneSourceBinding,
    pub source_b: SceneSourceBinding,
    pub member_a_details: Value,
    pub member_b_details: Value,
    pub physical_geometry_scope: &'static str,
    pub source_geometry_admission_a: Value,
    pub source_geometry_admission_b: Value,
    pub source_geometry_verification_status: &'static str,
    pub physical_geometry: PhysicalGeometry,
    pub constructive_intent: ConstructiveIntent,
    pub check_outcome: Option<CheckOutcome>,
    pub raw_finding: ClashFinding,
    pub measured_geometry_quality: &'static str,
    pub expected_structural_joint: &'static str,
    pub actual_structural_joint: Option<String>,
    pub joint_design_status: &'static str,
    pub engineering_verification_status: &'static str,
    pub legacy_declared_connection_ids: Vec<String>,
    pub actual_document_joint_ids: Vec<String>,
    pub actual_document_joint_participation: Vec<Value>,
    pub proposed_corrective_action: &'static str,
    pub resulting_collision_id: Option<String>,
    pub evidence_links: Vec<String>,
}

pub fn physical_class(finding: &ClashFinding) -> PhysicalGeometry {
    match finding
        .underlying_classification
        .as_ref()
        .unwrap_or(&finding.classification)
    {
        ClashClassification::Penetration => PhysicalGeometry::Penetration,
        ClashClassification::Touching => PhysicalGeometry::Touching,
        ClashClassification::Clearance => PhysicalGeometry::Clearance,
        ClashClassification::Separated => PhysicalGeometry::Separated,
        ClashClassification::Unverified | ClashClassification::IntentionalJoint => {
            PhysicalGeometry::Unverified
        }
    }
}

/// The key uses typed source identities, not scene-local numeric object IDs.
pub fn source_pair_key(a: &SourceIdentity, b: &SourceIdentity) -> Result<String, String> {
    let mut pair = [
        serde_json::to_string(a).map_err(|e| e.to_string())?,
        serde_json::to_string(b).map_err(|e| e.to_string())?,
    ];
    pair.sort();
    let mut canonical = b"km-source-ref-json-v1\n".to_vec();
    canonical.extend(serde_json::to_vec(&pair).map_err(|e| e.to_string())?);
    Ok(crate::sha256(&canonical))
}

pub fn baseline_id(uuid: &str, baseline_revision: u64, pair: &str) -> String {
    // Later disposition carries this ID unchanged rather than recomputing it
    // using a later revision. It was not present in the historical baseline.
    format!(
        "KM-COLL-v1-{}",
        crate::sha256(format!("{uuid}\n{baseline_revision}\n{pair}").as_bytes())
    )
}

fn source_details(document: &Document, binding: &SceneSourceBinding) -> Value {
    if let SourceIdentity::Structural {
        kind: StructuralSourceKind::Member,
        semantic_id,
        ..
    } = &binding.source
    {
        if let Some(state) = document.structural_configurator().current() {
            if let Some(member) = state.generated.members.get(semantic_id) {
                let profile = state
                    .building
                    .profiles
                    .iter()
                    .find(|p| p.id == member.profile_id);
                return json!({"member":member,"profile":profile,
                    "analytical_start_m":state.generated.nodes.get(&member.start).map(|n|n.position_m),
                    "analytical_end_m":state.generated.nodes.get(&member.end).map(|n|n.position_m),
                    "profile_visualization_is_physical_authority":false,
                    "world_bounds_m":binding.world_bounds});
            }
        }
    }
    json!({"source":binding.source,"world_bounds_m":binding.world_bounds,
        "structural_member":"NOT_APPLICABLE_OR_NOT_AVAILABLE"})
}

fn contact_endpoint_source(
    endpoint: &ContactEndpoint,
    current_building_id: Option<&SemanticId>,
    joint_id: JointId,
) -> Option<SourceIdentity> {
    match endpoint {
        ContactEndpoint::Member { member } => Some(SourceIdentity::Structural {
            building_id: member.building_id.clone(),
            kind: StructuralSourceKind::Member,
            semantic_id: member.member_id.clone(),
        }),
        ContactEndpoint::Component { key } => Some(SourceIdentity::JointComponent {
            building_id: current_building_id?.clone(),
            component_id: JointComponentId::new(joint_id, key.clone()),
        }),
    }
}

fn source_geometry_verification_status(source: &SourceIdentity, quality: &Value) -> &'static str {
    match source {
        SourceIdentity::Structural {
            kind: StructuralSourceKind::Member,
            ..
        } if quality["physical_steel_profile_admission"] == "EXPLICIT_GEOMETRY_ONLY_ADMISSION"
            && quality["representation"] == "idealized_profile_triangle_mesh_not_brep"
            && quality["exact_source_solid_equivalence"] == false
            && quality["engineering_capacity"] == "NOT_VERIFIED" =>
        {
            "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE"
        }
        SourceIdentity::JointComponent { .. }
            if quality["representation"] == "constructed_joint_prism_triangle_mesh_not_brep"
                && quality["physical_steel_profile_admission"] == "NOT_APPLICABLE_COMPONENT_RECIPE"
                && quality["exact_source_solid_equivalence"] == false
                && quality["engineering_capacity"] == "NOT_VERIFIED" =>
        {
            "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE"
        }
        _ => "INSUFFICIENT_GEOMETRY",
    }
}

fn source_geometry_admission(document: &Document, source: &SourceIdentity) -> Value {
    let quality = crate::render_dispatch::source_geometry_quality(document, source);
    let status = source_geometry_verification_status(source, &quality);
    json!({
        "source_identity":source,
        "source_geometry_verification_status":status,
        "physical_geometry_scope":PHYSICAL_GEOMETRY_SCOPE,
        "source_geometry_quality":quality,
        "bim_brep_equivalence_verified":false,
        "engineering_capacity":"NOT_VERIFIED"
    })
}

fn pair_source_geometry_status(a: &Value, b: &Value) -> &'static str {
    if a["source_geometry_verification_status"] == "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE"
        && b["source_geometry_verification_status"] == "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE"
    {
        "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE"
    } else {
        "INSUFFICIENT_GEOMETRY"
    }
}

fn unknown_source_geometry_admission(reason: &str) -> Value {
    json!({
        "source_identity":null,
        "source_geometry_verification_status":"UNKNOWN",
        "physical_geometry_scope":PHYSICAL_GEOMETRY_SCOPE,
        "source_geometry_quality":null,
        "reason":reason,
        "bim_brep_equivalence_verified":false,
        "engineering_capacity":"NOT_VERIFIED"
    })
}

fn current_source_geometry_admissions_by_object_id(
    current: &Value,
    manifest: &SceneManifest,
) -> Result<BTreeMap<ObjectId, Value>, String> {
    let Some(records) = current["source_geometry_admissions_by_object_id"].as_object() else {
        return Ok(BTreeMap::new());
    };
    let mut admissions = BTreeMap::new();
    for (object_id, binding) in &manifest.objects {
        let Some(record) = records.get(&object_id.to_string()) else {
            continue;
        };
        if revision(&record["object_id"])? != *object_id
            || record["document_uuid"] != manifest.document_uuid
            || revision(&record["document_revision"])? != manifest.document_revision
            || decode_source(&record["source_identity"])? != binding.source
            || record["physical_geometry_scope"] != PHYSICAL_GEOMETRY_SCOPE
            || record["bim_brep_equivalence_verified"] != false
            || record["engineering_capacity"] != "NOT_VERIFIED"
        {
            return Err("current source-geometry admission does not bind its Scene object".into());
        }
        let expected = source_geometry_verification_status(
            &binding.source,
            &record["source_geometry_quality"],
        );
        if record["source_geometry_verification_status"] != expected {
            return Err("current source-geometry admission status disagrees with its typed quality".into());
        }
        admissions.insert(*object_id, record.clone());
    }
    Ok(admissions)
}

fn current_source_geometry_admission_for(
    binding: Option<&SceneSourceBinding>,
    admissions: &BTreeMap<ObjectId, Value>,
) -> Value {
    let Some(binding) = binding else {
        return unknown_source_geometry_admission("typed source is absent from the current Scene");
    };
    admissions
        .get(&binding.object_id)
        .cloned()
        .unwrap_or_else(|| unknown_source_geometry_admission("current Scene admission record is absent"))
}

fn findings_by_source_pair<'a>(
    manifest: &SceneManifest,
    report: &'a ClashReport,
) -> Result<BTreeMap<String, (usize, &'a ClashFinding)>, String> {
    let mut findings = BTreeMap::new();
    for (index, finding) in report.findings.iter().enumerate() {
        let a = manifest.objects.get(&finding.object_a).ok_or("finding source A is absent")?;
        let b = manifest.objects.get(&finding.object_b).ok_or("finding source B is absent")?;
        let pair = source_pair_key(&a.source, &b.source)?;
        if findings.insert(pair, (index, finding)).is_some() {
            return Err("duplicate authoritative source pair in current clash report".into());
        }
    }
    Ok(findings)
}

fn binding_map<'a>(
    manifest: &'a SceneManifest,
) -> BTreeMap<SourceIdentity, Vec<&'a SceneSourceBinding>> {
    let mut bindings = BTreeMap::new();
    for binding in manifest.objects.values() {
        bindings.entry(binding.source.clone()).or_insert_with(Vec::new).push(binding);
    }
    bindings
}

fn mapped_source(source: Option<&SourceIdentity>, bindings: &BTreeMap<SourceIdentity, Vec<&SceneSourceBinding>>) -> Value {
    let Some(source) = source else {
        return json!({"status":"SOURCE_IDENTITY_NOT_RESOLVED","source_identity":null,"current_bindings":[]});
    };
    let current_bindings = bindings.get(source).cloned().unwrap_or_default();
    let status = match current_bindings.len() {
        0 => "SOURCE_NOT_PRESENT_IN_CURRENT_SCENE",
        1 => "MAPPED_TO_CURRENT_SCENE_OBJECT",
        _ => "AMBIGUOUS_CURRENT_SCENE_MAPPING",
    };
    json!({"status":status,"source_identity":source,"current_bindings":current_bindings})
}

fn current_contact_fact(
    pair: Option<&str>,
    findings: &BTreeMap<String, (usize, &ClashFinding)>,
) -> Value {
    let Some((index, finding)) = pair.and_then(|key| findings.get(key)).copied() else {
        return json!({"status":"NOT_MEASURED","reason":"no exact typed source-pair finding in the current clash report"});
    };
    json!({
        "status":"MEASURED_FROM_CURRENT_EXACT_SOURCE_PAIR",
        "finding_index":index,
        "physical_geometry":physical_class(finding),
        "reported_classification":finding.classification,
        "underlying_classification":finding.underlying_classification,
        "separation_m":finding.separation_m,
        "boundary_distance_m":finding.boundary_distance_m,
        "method":finding.method,
        "witnesses":finding.witnesses,
        "reasons":finding.reasons
    })
}

fn actual_document_contacts(
    document: &Document,
    manifest: &SceneManifest,
    report: &ClashReport,
) -> Result<(Vec<Value>, BTreeMap<String, BTreeSet<String>>), String> {
    let current_building_id = document
        .structural_configurator()
        .current()
        .map(|state| &state.generated.id);
    let findings = findings_by_source_pair(manifest, report)?;
    let bindings = binding_map(manifest);
    let mut declarations = Vec::new();
    let mut joints_by_pair = BTreeMap::<String, BTreeSet<String>>::new();
    for (joint_id, joint) in &document.joints().state().joints {
        if *joint_id != joint.id {
            return Err("current Document joint map key disagrees with its JointId".into());
        }
        let joint_id_text = joint_id.as_u64().to_string();
        for (contact_index, contact) in joint.definition.contacts.iter().enumerate() {
            let source_from = contact_endpoint_source(&contact.from, current_building_id, *joint_id);
            let source_to = contact_endpoint_source(&contact.to, current_building_id, *joint_id);
            let pair = match (&source_from, &source_to) {
                (Some(from), Some(to)) => Some(source_pair_key(from, to)?),
                _ => None,
            };
            if let Some(pair) = &pair {
                joints_by_pair.entry(pair.clone()).or_default().insert(joint_id_text.clone());
            }
            let resolution = if pair.is_some() { "RESOLVED_TYPED_SOURCE_PAIR" } else { "CURRENT_BUILDING_ID_UNAVAILABLE_FOR_COMPONENT" };
            let from_mapping = mapped_source(source_from.as_ref(), &bindings);
            let to_mapping = mapped_source(source_to.as_ref(), &bindings);
            let measured_fact = current_contact_fact(pair.as_deref(), &findings);
            declarations.push(json!({
                "source_document_uuid":document.document_uuid.to_string(),
                "document_revision":document.revision(),
                "actual_document_joint_id":joint_id_text.clone(),
                "joint_family":joint.definition.family,
                "joint_geometry_scope":joint.definition.scope,
                "contact_index":contact_index,
                "contact_declaration":contact,
                "source_from":source_from,
                "source_to":source_to,
                "source_pair_key":pair.clone(),
                "source_pair_resolution":resolution,
                "current_scene_mapping":{
                    "from":from_mapping,
                    "to":to_mapping
                },
                "current_pair_fact":measured_fact,
                "load_path_status":"NOT_VERIFIED",
                "connection_capacity_status":"NOT_VERIFIED",
                "engineering_verification_status":"NOT_VERIFIED",
                "physical_classification_overridden":false
            }));
        }
    }
    Ok((declarations, joints_by_pair))
}

fn actual_document_joint_member_participation(
    document: &Document,
    actual_contacts: &[Value],
) -> Result<(Vec<Value>, BTreeMap<String, Vec<Value>>), String> {
    let mut direct_pairs_by_joint = BTreeMap::<String, BTreeSet<String>>::new();
    for contact in actual_contacts {
        let (Some(pair), Some(joint_id)) = (
            contact["source_pair_key"].as_str(),
            contact["actual_document_joint_id"].as_str(),
        ) else {
            continue;
        };
        direct_pairs_by_joint
            .entry(joint_id.to_owned())
            .or_default()
            .insert(pair.to_owned());
    }

    let mut associations = Vec::new();
    let mut by_pair = BTreeMap::<String, Vec<Value>>::new();
    for (joint_id, joint) in &document.joints().state().joints {
        if *joint_id != joint.id {
            return Err("current Document joint map key disagrees with its JointId".into());
        }
        let joint_id_text = joint_id.as_u64().to_string();
        let members = joint.definition.members.iter().collect::<Vec<_>>();
        for first in 0..members.len() {
            for second in (first + 1)..members.len() {
                let source_a = SourceIdentity::Structural {
                    building_id: members[first].building_id.clone(),
                    kind: StructuralSourceKind::Member,
                    semantic_id: members[first].member_id.clone(),
                };
                let source_b = SourceIdentity::Structural {
                    building_id: members[second].building_id.clone(),
                    kind: StructuralSourceKind::Member,
                    semantic_id: members[second].member_id.clone(),
                };
                let pair = source_pair_key(&source_a, &source_b)?;
                if direct_pairs_by_joint
                    .get(&joint_id_text)
                    .is_some_and(|pairs| pairs.contains(&pair))
                {
                    continue;
                }
                if associations.len() >= MAX_JOINT_PARTICIPATION_ASSOCIATIONS {
                    return Err("current Document joint participation inventory exceeds its limit".into());
                }
                let association = json!({
                    "source_document_uuid":document.document_uuid.to_string(),
                    "document_revision":document.revision(),
                    "actual_document_joint_id":joint_id_text,
                    "joint_family":joint.definition.family,
                    "source_pair_key":pair,
                    "source_a":source_a,
                    "source_b":source_b,
                    "relationship":"BOTH_MEMBERS_IN_JOINT_NOT_DIRECT_CONTACT",
                    "association_basis":"CURRENT_DOCUMENT_JOINT_DEFINITION_MEMBERS",
                    "does_not_override_physical_classification":true,
                    "load_path_status":"NOT_VERIFIED",
                    "connection_capacity_status":"NOT_VERIFIED",
                    "engineering_verification_status":"NOT_VERIFIED"
                });
                by_pair.entry(pair).or_default().push(association.clone());
                associations.push(association);
            }
        }
    }
    Ok((associations, by_pair))
}

pub fn build_audit(
    document: &Document,
    document_fingerprint: &str,
    manifest: &SceneManifest,
    report: &ClashReport,
    joint_inputs: &[crate::request::JointRequest],
) -> Result<Value, String> {
    if manifest.document_uuid != document.document_uuid.to_string()
        || manifest.document_revision != document.revision()
        || report.source_fingerprint != manifest.scene_fingerprint
    {
        return Err("collision ledger source/document/scene mismatch".into());
    }
    if cad_command_core::document_fingerprint(document).map_err(|e| e.to_string())?
        != document_fingerprint
    {
        return Err("collision ledger document fingerprint mismatch".into());
    }
    for (id, binding) in &manifest.objects {
        if *id != binding.object_id
            || binding.document_uuid != manifest.document_uuid
            || binding.document_revision != manifest.document_revision
        {
            return Err("collision ledger per-object source binding mismatch".into());
        }
    }
    let uuid = document.document_uuid.to_string();
    let (actual_contacts, actual_joints_by_pair) = actual_document_contacts(document, manifest, report)?;
    let (actual_joint_participation, participation_by_pair) =
        actual_document_joint_member_participation(document, &actual_contacts)?;
    let mut admissions_by_object_id = BTreeMap::<ObjectId, Value>::new();
    let mut admission_inventory_by_object_id = BTreeMap::<String, Value>::new();
    for (object_id, binding) in &manifest.objects {
        if *object_id != binding.object_id {
            return Err("source-geometry admission Scene object ID mismatch".into());
        }
        let mut admission = source_geometry_admission(document, &binding.source);
        admission["object_id"] = json!(object_id.to_string());
        admission["document_uuid"] = json!(manifest.document_uuid);
        admission["document_revision"] = json!(manifest.document_revision);
        admissions_by_object_id.insert(*object_id, admission.clone());
        admission_inventory_by_object_id.insert(object_id.to_string(), admission);
    }
    let mut declared = BTreeMap::<String, Vec<String>>::new();
    let mut declaration_evidence = BTreeMap::<String, Vec<Value>>::new();
    for joint in joint_inputs {
        declared
            .entry(source_pair_key(&joint.source_a, &joint.source_b)?)
            .or_default()
            .push(joint.connection_id.clone());
        declaration_evidence
            .entry(source_pair_key(&joint.source_a, &joint.source_b)?)
            .or_default()
            .push(json!({"input":joint,"km_connection_accepted":false}));
    }
    let mut rows = Vec::new();
    let mut conditional = Vec::new();
    let mut raw_counts = BTreeMap::<String, usize>::new();
    let mut all_facts = Vec::new();
    let mut unique = BTreeSet::new();
    for (index, finding) in report.findings.iter().enumerate() {
        let a = manifest
            .objects
            .get(&finding.object_a)
            .ok_or("ledger source A is absent")?;
        let b = manifest
            .objects
            .get(&finding.object_b)
            .ok_or("ledger source B is absent")?;
        let pair = source_pair_key(&a.source, &b.source)?;
        if !unique.insert(pair.clone()) {
            return Err("duplicate authoritative source pair in collision ledger".into());
        }
        let physical = physical_class(finding);
        *raw_counts
            .entry(
                serde_json::to_value(physical)
                    .map_err(|e| e.to_string())?
                    .as_str()
                    .ok_or("physical enum encoding")?
                    .to_owned(),
            )
            .or_default() += 1;
        let declarations = declared.get(&pair).cloned().unwrap_or_default();
        let actual_document_joint_ids = actual_joints_by_pair
            .get(&pair)
            .map(|ids| ids.iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        let actual_document_joint_participation = participation_by_pair
            .get(&pair)
            .cloned()
            .unwrap_or_default();
        let source_geometry_admission_a = admissions_by_object_id
            .get(&finding.object_a)
            .cloned()
            .ok_or("source-geometry admission A is absent")?;
        let source_geometry_admission_b = admissions_by_object_id
            .get(&finding.object_b)
            .cloned()
            .ok_or("source-geometry admission B is absent")?;
        let source_geometry_verification_status =
            pair_source_geometry_status(&source_geometry_admission_a, &source_geometry_admission_b);
        let row = CollisionRow {
            collision_id: baseline_id(&uuid, document.revision(), &pair),
            identity_origin: "NEW_LEDGER_ID_NOT_A_HISTORICAL_COLLISION_ID",
            source_pair_key: pair,
            source_document_uuid: uuid.clone(),
            baseline_revision: document.revision(),
            source_document_fingerprint: document_fingerprint.to_owned(),
            scene_fingerprint: manifest.scene_fingerprint.clone(),
            source_finding_index: index,
            section_ids: a
                .sections
                .iter()
                .chain(b.sections.iter())
                .map(ToString::to_string)
                .collect(),
            source_a: a.clone(),
            source_b: b.clone(),
            member_a_details: source_details(document, a),
            member_b_details: source_details(document, b),
            physical_geometry_scope: PHYSICAL_GEOMETRY_SCOPE,
            source_geometry_admission_a,
            source_geometry_admission_b,
            source_geometry_verification_status,
            physical_geometry: physical,
            constructive_intent: if declarations.is_empty() && actual_document_joint_ids.is_empty() {
                ConstructiveIntent::UnknownIntent
            } else {
                ConstructiveIntent::ConnectionDeclared
            },
            check_outcome: if source_geometry_verification_status != "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE"
                || physical == PhysicalGeometry::Unverified
            {
                Some(CheckOutcome::InsufficientGeometry)
            } else if finding.classification == ClashClassification::IntentionalJoint {
                Some(CheckOutcome::ConnectionNotVerified)
            } else if physical == PhysicalGeometry::Penetration {
                Some(CheckOutcome::UnresolvedClash)
            } else {
                None
            },
            raw_finding: finding.clone(),
            measured_geometry_quality: "DIAGNOSTIC_TRIANGLE_MESH_NOT_EXACT_BREP",
            expected_structural_joint: "PENDING_KM_CAD_DISPOSITION",
            actual_structural_joint: (actual_document_joint_ids.len() == 1)
                .then(|| actual_document_joint_ids[0].clone()),
            joint_design_status: "NOT_VERIFIED",
            engineering_verification_status: "STRUCTURAL_CAPACITY_NOT_VERIFIED",
            legacy_declared_connection_ids: declarations,
            actual_document_joint_ids,
            actual_document_joint_participation,
            proposed_corrective_action: "PENDING_EXPLICIT_PARAMETERIZED_JOINT_OR_RESIDUAL_STATUS",
            resulting_collision_id: None,
            evidence_links: vec![
                format!("clashes.json#/report/findings/{index}"),
                "scene-manifest.json".into(),
                "execution-receipt.json".into(),
            ],
        };
        if finding.classification == ClashClassification::Penetration {
            rows.push(row.clone());
        }
        if finding.classification == ClashClassification::IntentionalJoint {
            conditional.push(row.clone());
        }
        all_facts.push(row);
    }
    Ok(
        json!({"schema_version":1,"source_document_uuid":uuid,"source_revision":document.revision(),
        "source_document_fingerprint":document_fingerprint,"scene_fingerprint":manifest.scene_fingerprint,
        "scope":"DERIVED_DIAGNOSTIC_MESH_AUDIT_NOT_KM_CONNECTION_ACCEPTANCE",
        "physical_geometry_scope":PHYSICAL_GEOMETRY_SCOPE,
        "canonical_source_ref_encoding":"km-source-ref-json-v1","declaration_evidence_by_pair":declaration_evidence,
        "collision_id_policy":"New UUID/baseline-revision/canonical-source-pair identities; carry baseline IDs unchanged into disposition",
        "unexempted_penetration_count":rows.len(),"conditional_joint_count":conditional.len(),
        "raw_physical_counts":raw_counts,"rows":rows,"conditional_joint_inventory":conditional,
        "source_geometry_admissions_by_object_id":admission_inventory_by_object_id,
        "actual_contact_declaration_count":actual_contacts.len(),"actual_contact_declarations":actual_contacts,
        "actual_document_joint_participation_count":actual_joint_participation.len(),
        "actual_document_joint_participation":actual_joint_participation,
        "actual_document_joint_participation_semantics":"Joint member co-participation only; not a direct contact, measured physical finding, load path or capacity determination",
        "load_path_status":"NOT_VERIFIED","connection_capacity_status":"NOT_VERIFIED",
        "physical_findings":all_facts,"object_issues":report.object_issues,"engineering_approval":false,
        "no_analysis_or_model_edit":true}),
    )
}

pub fn stringify_audit_revisions(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                if matches!(
                    key.as_str(),
                    "document_revision" | "source_revision" | "baseline_revision"
                ) {
                    if let Some(n) = item.as_u64() {
                        *item = Value::String(n.to_string());
                    }
                } else {
                    stringify_audit_revisions(item);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                stringify_audit_revisions(item);
            }
        }
        _ => {}
    }
}

fn revision(value: &Value) -> Result<u64, String> {
    if let Some(n) = value.as_u64() {
        return Ok(n);
    }
    let text = value.as_str().ok_or("missing ledger revision")?;
    let n = text.parse::<u64>().map_err(|_| "invalid ledger revision")?;
    if n.to_string() != text {
        return Err("noncanonical ledger revision".into());
    }
    Ok(n)
}

fn is_canonical_nonzero_sha256(value: &str) -> bool {
    value.len() == 64
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && value.bytes().any(|byte| byte != b'0')
}

fn validate_baseline_receipt_scene_binding(audit: &Value, receipt: &Value) -> Result<(), String> {
    let document_fingerprint = audit["source_document_fingerprint"]
        .as_str()
        .ok_or("baseline document fingerprint missing")?;
    let scene_fingerprint = audit["scene_fingerprint"]
        .as_str()
        .ok_or("baseline scene fingerprint missing")?;
    if !is_canonical_nonzero_sha256(document_fingerprint)
        || !is_canonical_nonzero_sha256(scene_fingerprint)
        || receipt["scene_fingerprint"] != scene_fingerprint
    {
        return Err("baseline receipt/ledger fingerprint binding mismatch".into());
    }
    Ok(())
}

fn decode_source(value: &Value) -> Result<SourceIdentity, String> {
    let mut source = value.clone();
    // Existing Core ElementId requests use u64; output uses decimal strings.
    if source.get("domain").and_then(Value::as_str) == Some("bim") {
        let id = revision(&source["element_id"])?;
        source["element_id"] = json!(id);
    }
    serde_json::from_value(source).map_err(|e| format!("invalid baseline source reference: {e}"))
}

pub struct CheckedBaseline {
    pub audit: Value,
    pub evidence: Value,
}

pub fn read_baseline(
    input: &crate::request::BaselineLedgerInput,
) -> Result<CheckedBaseline, String> {
    let (ledger_path, bytes) =
        crate::file_io::read_bounded(&input.ledger_path, crate::file_io::MAX_PROJECT_BYTES)?;
    if crate::sha256(&bytes) != input.ledger_sha256.to_ascii_lowercase() {
        return Err("baseline ledger byte hash mismatch".into());
    }
    let (receipt_path, receipt_bytes) =
        crate::file_io::read_bounded(&input.receipt_path, crate::file_io::MAX_PROJECT_BYTES)?;
    if crate::sha256(&receipt_bytes) != input.receipt_sha256.to_ascii_lowercase() {
        return Err("baseline receipt byte hash mismatch".into());
    }
    let audit: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let receipt: Value = serde_json::from_slice(&receipt_bytes).map_err(|e| e.to_string())?;
    validate_baseline_receipt_scene_binding(&audit, &receipt)?;
    if audit["schema_version"] != 1
        || audit["canonical_source_ref_encoding"] != "km-source-ref-json-v1"
        || receipt["execution_status"] != "completed"
        || receipt["outputs"]["collision-audit.json"]["sha256"]
            != input.ledger_sha256.to_ascii_lowercase()
        || receipt["document_uuid"] != audit["source_document_uuid"]
        || revision(&receipt["document_revision"])? != revision(&audit["source_revision"])?
        || receipt["document_fingerprint"] != audit["source_document_fingerprint"]
    {
        return Err("baseline ledger/receipt/source binding mismatch".into());
    }
    Ok(CheckedBaseline {
        audit,
        evidence: json!({"ledger_path":ledger_path,"ledger_sha256":crate::sha256(&bytes),
        "receipt_path":receipt_path,"receipt_sha256":crate::sha256(&receipt_bytes),
        "source_binding":"Declared historical receipt and exact bytes; not cryptographic author authentication"}),
    })
}

fn baseline_binding_source(
    binding: &Value,
    uuid: &str,
    baseline_revision: u64,
    document_fingerprint: &str,
) -> Result<SourceIdentity, String> {
    if binding["document_uuid"] != uuid
        || revision(&binding["document_revision"])? != baseline_revision
        || !binding["source_fingerprint"]
            .as_str()
            .is_some_and(is_canonical_nonzero_sha256)
        || !binding["mesh_fingerprint"]
            .as_str()
            .is_some_and(is_canonical_nonzero_sha256)
    {
        return Err("baseline source binding does not match its document revision".into());
    }
    if binding.get("source_document_fingerprint").is_some_and(|value| {
        value.as_str() != Some(document_fingerprint)
            || !value.as_str().is_some_and(is_canonical_nonzero_sha256)
    }) {
        return Err("baseline source binding has a different document fingerprint".into());
    }
    revision(&binding["object_id"])?;
    decode_source(&binding["source"])
}

fn mapping_status(a: Option<&SceneSourceBinding>, b: Option<&SceneSourceBinding>) -> &'static str {
    match (a.is_some(), b.is_some()) {
        (true, true) => "BOTH_TYPED_SOURCES_MAPPED",
        (true, false) => "SOURCE_B_MISSING",
        (false, true) => "SOURCE_A_MISSING",
        (false, false) => "BOTH_TYPED_SOURCES_MISSING",
    }
}

fn compare_baseline_item(
    row: &Value,
    conditional_inventory: bool,
    uuid: &str,
    baseline_revision: u64,
    baseline_document_fingerprint: &str,
    baseline_scene_fingerprint: &str,
    manifest: &SceneManifest,
    by_source: &BTreeMap<SourceIdentity, &SceneSourceBinding>,
    findings: &BTreeMap<String, (usize, &ClashFinding)>,
    issues: &BTreeSet<ObjectId>,
    actual_joints_by_pair: &BTreeMap<String, BTreeSet<String>>,
    joint_participation_by_pair: &BTreeMap<String, Vec<Value>>,
    current_admissions: &BTreeMap<ObjectId, Value>,
    seen: &mut BTreeSet<String>,
    clearance_m: f64,
    tolerance_m: f64,
) -> Result<Value, String> {
    let a = baseline_binding_source(
        &row["source_a"], uuid, baseline_revision, baseline_document_fingerprint,
    )?;
    let b = baseline_binding_source(
        &row["source_b"], uuid, baseline_revision, baseline_document_fingerprint,
    )?;
    let pair = source_pair_key(&a, &b)?;
    let id = baseline_id(uuid, baseline_revision, &pair);
    let original_physical = row["physical_geometry"]
        .as_str()
        .ok_or("baseline physical classification missing")?;
    let raw_classification = row["raw_finding"]["classification"]
        .as_str()
        .ok_or("baseline raw classification missing")?;
    let valid_class = if conditional_inventory {
        let underlying = row["raw_finding"]["underlying_classification"].as_str();
        raw_classification == "intentional_joint"
            && ((original_physical == "PENETRATION" && underlying == Some("penetration"))
                || (original_physical == "TOUCHING" && underlying == Some("touching")))
    } else {
        original_physical == "PENETRATION" && raw_classification == "penetration"
    };
    let source_a_object_id = revision(&row["source_a"]["object_id"])?;
    let source_b_object_id = revision(&row["source_b"]["object_id"])?;
    let raw_source_fingerprint_matches = row["raw_finding"]
        .get("source_fingerprint")
        .map_or(true, |value| value.as_str() == Some(baseline_scene_fingerprint));
    if !seen.insert(pair.clone())
        || row["collision_id"].as_str() != Some(id.as_str())
        || row["source_pair_key"].as_str() != Some(pair.as_str())
        || row["source_document_uuid"].as_str() != Some(uuid)
        || revision(&row["baseline_revision"])? != baseline_revision
        || row["source_document_fingerprint"].as_str() != Some(baseline_document_fingerprint)
        || !row["source_document_fingerprint"]
            .as_str()
            .is_some_and(is_canonical_nonzero_sha256)
        || row["scene_fingerprint"].as_str() != Some(baseline_scene_fingerprint)
        || !row["scene_fingerprint"]
            .as_str()
            .is_some_and(is_canonical_nonzero_sha256)
        || revision(&row["raw_finding"]["object_a"])? != source_a_object_id
        || revision(&row["raw_finding"]["object_b"])? != source_b_object_id
        || !raw_source_fingerprint_matches
        || !valid_class
    {
        return Err("invalid, duplicate or misbound baseline collision identity/classification".into());
    }

    let current_a = by_source.get(&a).copied();
    let current_b = by_source.get(&b).copied();
    let current_admission_a = current_source_geometry_admission_for(current_a, current_admissions);
    let current_admission_b = current_source_geometry_admission_for(current_b, current_admissions);
    let current_geometry_status =
        pair_source_geometry_status(&current_admission_a, &current_admission_b);
    let baseline_admission_a = row
        .get("source_geometry_admission_a")
        .cloned()
        .unwrap_or_else(|| unknown_source_geometry_admission(
            "HISTORICAL_BASELINE_DID_NOT_RECORD_SOURCE_GEOMETRY_ADMISSION",
        ));
    let baseline_admission_b = row
        .get("source_geometry_admission_b")
        .cloned()
        .unwrap_or_else(|| unknown_source_geometry_admission(
            "HISTORICAL_BASELINE_DID_NOT_RECORD_SOURCE_GEOMETRY_ADMISSION",
        ));
    let baseline_geometry_status = if baseline_admission_a["source_geometry_verification_status"]
        == "UNKNOWN"
        || baseline_admission_b["source_geometry_verification_status"] == "UNKNOWN"
    {
        "UNKNOWN"
    } else {
        pair_source_geometry_status(&baseline_admission_a, &baseline_admission_b)
    };
    let finding_entry = findings.get(&pair).copied();
    let finding = finding_entry.map(|(_, finding)| finding);
    let mut physical = PhysicalGeometry::Unverified;
    let mut lower_bound = None;
    let mut method = "SOURCE_ABSENT_EXCLUDED_OR_UNVERIFIED";
    if let (Some(ca), Some(cb)) = (current_a, current_b) {
        if let Some((_, current_finding)) = finding_entry {
            physical = physical_class(current_finding);
            method = "CURRENT_NARROWPHASE_EXACT_SOURCE_PAIR";
        } else if matches!(ca.clash, cad_scene_core::ClashInclusion::Included)
            && matches!(cb.clash, cad_scene_core::ClashInclusion::Included)
            && !issues.contains(&ca.object_id)
            && !issues.contains(&cb.object_id)
        {
            let a_bounds = ca.world_bounds;
            let b_bounds = cb.world_bounds;
            let gap = [
                (a_bounds.min.x - b_bounds.max.x).max(b_bounds.min.x - a_bounds.max.x).max(0.0),
                (a_bounds.min.y - b_bounds.max.y).max(b_bounds.min.y - a_bounds.max.y).max(0.0),
                (a_bounds.min.z - b_bounds.max.z).max(b_bounds.min.z - a_bounds.max.z).max(0.0),
            ];
            if gap.iter().any(|g| *g > clearance_m + tolerance_m) {
                physical = PhysicalGeometry::Separated;
                lower_bound = Some(gap.iter().map(|x| x * x).sum::<f64>().sqrt());
                method = "DISJOINT_CURRENT_WORLD_BOUNDS_WITHIN_DIAGNOSTIC_MESH_SCOPE_NOT_MERE_CANDIDATE_ABSENCE";
            }
        }
    }
    let changed = current_a.zip(current_b).is_some_and(|(ca, cb)| {
        row["source_a"]["mesh_fingerprint"] != ca.mesh_fingerprint
            || row["source_b"]["mesh_fingerprint"] != cb.mesh_fingerprint
    });
    let penetration_removed = original_physical == "PENETRATION"
        && matches!(physical, PhysicalGeometry::Separated | PhysicalGeometry::Clearance | PhysicalGeometry::Touching);
    let contact_no_longer_penetrating = matches!(
        physical,
        PhysicalGeometry::Separated | PhysicalGeometry::Clearance | PhysicalGeometry::Touching
    );
    let classification_changed = serde_json::to_value(physical)
        .map_err(|error| error.to_string())?
        .as_str()
        .is_some_and(|current| current != original_physical);
    let current_physical_change = if original_physical == "PENETRATION" {
        contact_no_longer_penetrating
    } else {
        original_physical == "TOUCHING" && matches!(physical, PhysicalGeometry::Separated | PhysicalGeometry::Clearance)
    };
    // A changed, nonpenetrating pair is only an unverified disposition; it is never an accepted repair.
    let disposition = if current_geometry_status != "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE" {
        "INSUFFICIENT_GEOMETRY"
    } else if current_physical_change && changed {
        "UNVERIFIED_CONNECTION"
    } else {
        "UNRESOLVED"
    };
    let check_outcome = if current_geometry_status != "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE"
        || physical == PhysicalGeometry::Unverified
    {
        CheckOutcome::InsufficientGeometry
    } else if disposition == "UNVERIFIED_CONNECTION" {
        CheckOutcome::ConnectionNotVerified
    } else {
        CheckOutcome::UnresolvedClash
    };
    let current_joint_ids = actual_joints_by_pair
        .get(&pair)
        .map(|ids| ids.iter().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    let current_joint_participation = joint_participation_by_pair
        .get(&pair)
        .cloned()
        .unwrap_or_default();
    Ok(json!({
        "baseline_item_kind":if conditional_inventory {"CONDITIONAL_JOINT_INVENTORY"} else {"DIRECT_PENETRATION_CASE"},
        "collision_id":id,
        "baseline_collision_id":id,
        "source_pair_key":pair,
        "baseline_revision":baseline_revision.to_string(),
        "current_revision":manifest.document_revision.to_string(),
        "original":row,
        "current_source_a":current_a,
        "current_source_b":current_b,
        "current_mapping_status":mapping_status(current_a,current_b),
        "current_scene_source_mapping":{"a":current_a,"b":current_b},
        "physical_geometry_scope":PHYSICAL_GEOMETRY_SCOPE,
        "source_geometry_admission_a":current_admission_a,
        "source_geometry_admission_b":current_admission_b,
        "source_geometry_verification_status":current_geometry_status,
        "baseline_source_geometry_admission_a":baseline_admission_a,
        "baseline_source_geometry_admission_b":baseline_admission_b,
        "baseline_source_geometry_verification_status":baseline_geometry_status,
        "current_document_joint_ids":current_joint_ids,
        "actual_document_joint_participation":current_joint_participation,
        "original_physical_geometry":original_physical,
        "physical_geometry":physical,
        "raw_current_finding":finding,
        "pair_check_method":method,
        "world_bounds_distance_lower_bound_m":lower_bound,
        "geometry_changed":changed,
        "physical_classification_changed":classification_changed,
        "penetration_removed":penetration_removed,
        "diagnostic_penetration_removed":penetration_removed,
        "disposition_status":disposition,
        "check_outcome":check_outcome,
        "resulting_collision_id":baseline_id(uuid,manifest.document_revision,&pair),
        "construction_review":"REQUIRES_INDEPENDENT_KM_REVIEW_OF_GEOMETRY_AND_LOAD_PATH",
        "load_path_status":"NOT_VERIFIED",
        "engineering_verification_status":"STRUCTURAL_CAPACITY_NOT_VERIFIED"
    }))
}

fn actual_joint_ids_by_pair(current: &Value) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let declarations = current["actual_contact_declarations"]
        .as_array()
        .ok_or("current actual Document joint contact inventory missing")?;
    let current_uuid = current["source_document_uuid"]
        .as_str()
        .ok_or("current Document UUID missing for joint contact inventory")?;
    let current_revision = revision(&current["source_revision"])?;
    let mut by_pair = BTreeMap::<String, BTreeSet<String>>::new();
    for declaration in declarations {
        if declaration["source_document_uuid"] != current_uuid
            || revision(&declaration["document_revision"])? != current_revision
        {
            return Err("current Document joint contact source/revision mismatch".into());
        }
        let Some(pair) = declaration["source_pair_key"].as_str() else {
            if declaration["source_pair_resolution"]
                != "CURRENT_BUILDING_ID_UNAVAILABLE_FOR_COMPONENT"
            {
                return Err("unresolved current contact has an unexpected resolution status".into());
            }
            continue;
        };
        if declaration["source_pair_resolution"] != "RESOLVED_TYPED_SOURCE_PAIR" {
            return Err("resolved current contact has no typed source pair".into());
        }
        let from = decode_source(&declaration["source_from"])?;
        let to = decode_source(&declaration["source_to"])?;
        if source_pair_key(&from, &to)? != pair {
            return Err("current contact source pair key mismatch".into());
        }
        let joint_id = declaration["actual_document_joint_id"]
            .as_str()
            .ok_or("current Document joint ID missing")?;
        let numeric_id = revision(&Value::String(joint_id.to_owned()))?;
        if numeric_id == 0 || numeric_id.to_string() != joint_id {
            return Err("current Document joint ID is noncanonical".into());
        }
        by_pair.entry(pair.to_owned()).or_default().insert(joint_id.to_owned());
    }
    Ok(by_pair)
}

fn actual_joint_participation_by_pair(
    current: &Value,
) -> Result<BTreeMap<String, Vec<Value>>, String> {
    let associations = current["actual_document_joint_participation"]
        .as_array()
        .ok_or("current actual Document joint participation inventory missing")?;
    if associations.len() > MAX_JOINT_PARTICIPATION_ASSOCIATIONS {
        return Err("current Document joint participation inventory exceeds its limit".into());
    }
    // This also validates the direct-contact inventory's document binding and typed pairs.
    let _ = actual_joint_ids_by_pair(current)?;
    let contacts = current["actual_contact_declarations"]
        .as_array()
        .ok_or("current actual Document joint contact inventory missing")?;
    let current_uuid = current["source_document_uuid"]
        .as_str()
        .ok_or("current Document UUID missing for joint participation inventory")?;
    let current_revision = revision(&current["source_revision"])?;
    let mut direct_by_joint = BTreeMap::<String, BTreeSet<String>>::new();
    for contact in contacts {
        let (Some(pair), Some(joint_id)) = (
            contact["source_pair_key"].as_str(),
            contact["actual_document_joint_id"].as_str(),
        ) else {
            continue;
        };
        direct_by_joint
            .entry(joint_id.to_owned())
            .or_default()
            .insert(pair.to_owned());
    }

    let mut seen = BTreeSet::<(String, String)>::new();
    let mut by_pair = BTreeMap::<String, Vec<Value>>::new();
    for association in associations {
        if association["source_document_uuid"] != current_uuid
            || revision(&association["document_revision"])? != current_revision
            || association["relationship"] != "BOTH_MEMBERS_IN_JOINT_NOT_DIRECT_CONTACT"
            || association["association_basis"] != "CURRENT_DOCUMENT_JOINT_DEFINITION_MEMBERS"
            || association["does_not_override_physical_classification"] != true
            || association["joint_family"].as_str().is_none()
        {
            return Err("current Document joint participation source/relationship mismatch".into());
        }
        let source_a = decode_source(&association["source_a"])?;
        let source_b = decode_source(&association["source_b"])?;
        if !matches!(
            (&source_a, &source_b),
            (
                SourceIdentity::Structural { kind: StructuralSourceKind::Member, .. },
                SourceIdentity::Structural { kind: StructuralSourceKind::Member, .. }
            )
        ) {
            return Err("joint participation pair must contain two typed structural members".into());
        }
        let pair = source_pair_key(&source_a, &source_b)?;
        if association["source_pair_key"] != pair {
            return Err("current joint participation source pair key mismatch".into());
        }
        let joint_id = association["actual_document_joint_id"]
            .as_str()
            .ok_or("current Document joint participation ID missing")?;
        let numeric_id = revision(&Value::String(joint_id.to_owned()))?;
        if numeric_id == 0 || numeric_id.to_string() != joint_id {
            return Err("current Document joint participation ID is noncanonical".into());
        }
        if direct_by_joint
            .get(joint_id)
            .is_some_and(|pairs| pairs.contains(&pair))
        {
            return Err("direct contact was incorrectly labeled as contextual participation".into());
        }
        if !seen.insert((pair.clone(), joint_id.to_owned())) {
            return Err("duplicate current Document joint participation pair".into());
        }
        by_pair.entry(pair).or_default().push(association.clone());
    }
    Ok(by_pair)
}

/// Recheck every direct penetration case and every conditional inventory pair.
/// Baseline IDs are retained unchanged; current absence is never treated as repair.
pub fn compare_baseline(
    baseline: &Value,
    current: &Value,
    manifest: &SceneManifest,
    report: &ClashReport,
    clearance_m: f64,
    tolerance_m: f64,
) -> Result<Value, String> {
    let uuid = baseline["source_document_uuid"].as_str().ok_or("baseline UUID missing")?;
    let baseline_revision = revision(&baseline["source_revision"])?;
    let baseline_document_fingerprint = baseline["source_document_fingerprint"]
        .as_str().ok_or("baseline document fingerprint missing")?;
    let baseline_scene_fingerprint = baseline["scene_fingerprint"]
        .as_str().ok_or("baseline scene fingerprint missing")?;
    if uuid != manifest.document_uuid
        || current["source_document_uuid"] != uuid
        || revision(&current["source_revision"])? != manifest.document_revision
        || report.source_fingerprint != manifest.scene_fingerprint
        || current["scene_fingerprint"] != manifest.scene_fingerprint
        || baseline_revision > manifest.document_revision
        || !is_canonical_nonzero_sha256(baseline_document_fingerprint)
        || !is_canonical_nonzero_sha256(baseline_scene_fingerprint)
    {
        return Err("baseline/current source identities or revisions do not match".into());
    }
    if !report.complete {
        return Err("current clash report is incomplete; baseline pairs cannot be dispositioned".into());
    }
    if !clearance_m.is_finite()
        || !tolerance_m.is_finite()
        || clearance_m < 0.0
        || tolerance_m <= 0.0
    {
        return Err("invalid disposition tolerances".into());
    }
    let rows = baseline["rows"].as_array().ok_or("baseline rows missing")?;
    let conditional_rows = baseline["conditional_joint_inventory"]
        .as_array().ok_or("baseline conditional joint inventory missing")?;
    if rows.len() > 100_000
        || baseline["unexempted_penetration_count"].as_u64() != Some(rows.len() as u64)
        || conditional_rows.len() > 100_000
        || baseline["conditional_joint_count"].as_u64() != Some(conditional_rows.len() as u64)
    {
        return Err("baseline direct/conditional inventory count mismatch".into());
    }
    let current_contacts = current["actual_contact_declarations"]
        .as_array().ok_or("current actual Document joint contact inventory missing")?;
    let current_joint_participation = current["actual_document_joint_participation"]
        .as_array().ok_or("current actual Document joint participation inventory missing")?;
    let mut by_source = BTreeMap::<SourceIdentity, &SceneSourceBinding>::new();
    for (id, binding) in &manifest.objects {
        if *id != binding.object_id
            || binding.document_uuid != manifest.document_uuid
            || binding.document_revision != manifest.document_revision
        {
            return Err("current per-object source binding mismatch".into());
        }
        if by_source.insert(binding.source.clone(), binding).is_some() {
            return Err("ambiguous current source identity".into());
        }
    }
    let findings = findings_by_source_pair(manifest, report)?;
    let actual_joints = actual_joint_ids_by_pair(current)?;
    let joint_participation = actual_joint_participation_by_pair(current)?;
    let current_admissions = current_source_geometry_admissions_by_object_id(current, manifest)?;
    let issues: BTreeSet<_> = report.object_issues.iter().map(|issue| issue.object_id).collect();
    let mut seen = BTreeSet::new();
    let mut dispositions = Vec::with_capacity(rows.len());
    for row in rows {
        dispositions.push(compare_baseline_item(
            row,
            false,
            uuid,
            baseline_revision,
            baseline_document_fingerprint,
            baseline_scene_fingerprint,
            manifest,
            &by_source,
            &findings,
            &issues,
            &actual_joints,
            &joint_participation,
            &current_admissions,
            &mut seen,
            clearance_m,
            tolerance_m,
        )?);
    }
    let mut conditional_dispositions = Vec::with_capacity(conditional_rows.len());
    for row in conditional_rows {
        conditional_dispositions.push(compare_baseline_item(
            row,
            true,
            uuid,
            baseline_revision,
            baseline_document_fingerprint,
            baseline_scene_fingerprint,
            manifest,
            &by_source,
            &findings,
            &issues,
            &actual_joints,
            &joint_participation,
            &current_admissions,
            &mut seen,
            clearance_m,
            tolerance_m,
        )?);
    }
    Ok(json!({
        "schema_version":1,
        "source_document_uuid":uuid,
        "baseline_revision":baseline_revision.to_string(),
        "current_revision":manifest.document_revision.to_string(),
        "baseline_document_fingerprint":baseline_document_fingerprint,
        "current_document_fingerprint":current["source_document_fingerprint"],
        "baseline_scene_fingerprint":baseline["scene_fingerprint"],
        "current_scene_fingerprint":manifest.scene_fingerprint,
        "physical_geometry_scope":PHYSICAL_GEOMETRY_SCOPE,
        "source_geometry_admissions_by_object_id":current["source_geometry_admissions_by_object_id"].clone(),
        "baseline_collision_ids_carried_unchanged":true,
        "baseline_count":rows.len(),
        "dispositions":dispositions,
        "conditional_inventory_count":conditional_rows.len(),
        "conditional_joint_inventory":baseline["conditional_joint_inventory"].clone(),
        "conditional_dispositions":conditional_dispositions,
        "baseline_raw_physical_counts":baseline["raw_physical_counts"].clone(),
        "actual_contact_declaration_count":current_contacts.len(),
        "actual_contact_declarations":current["actual_contact_declarations"].clone(),
        "actual_document_joint_participation_count":current_joint_participation.len(),
        "actual_document_joint_participation":current["actual_document_joint_participation"].clone(),
        "actual_document_joint_participation_semantics":"Joint member co-participation only; not a direct contact, measured physical finding, load path or capacity determination",
        "engineering_approval":false,
        "load_path_status":"NOT_VERIFIED",
        "connection_capacity_status":"NOT_VERIFIED",
        "new_scene_must_be_checked_in_full":true,
        "complete_current_report":"clashes.json"
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    use ai_revit_core::{Command, Document, StructuralConfiguratorCommand};
    use cad_command_core::apply_batches;
    use cad_scene_core::{ClashInclusion, SceneObjectRole};
    use km_joint_core::{ComponentKey, ConnectedMemberRef};
    use structural_configurator::{
        PhysicalProfileAdmission, PhysicalProfileAdmissionScope,
        PhysicalProfileDimensionSource, PhysicalProfileShape,
    };
    use viewer_core::{Aabb, Vec3};

    fn fixture_fingerprint(label: &str) -> String {
        crate::sha256(label.as_bytes())
    }

    fn binding(
        object_id: ObjectId,
        element_id: u64,
        uuid: &str,
        revision: u64,
    ) -> SceneSourceBinding {
        SceneSourceBinding {
            object_id,
            source: SourceIdentity::Structural {
                building_id: SemanticId::new("building-current").unwrap(),
                kind: StructuralSourceKind::Member,
                semantic_id: SemanticId::new(&format!("member-{element_id}")).unwrap(),
            },
            related_sources: Vec::new(),
            document_uuid: uuid.to_owned(),
            document_revision: revision,
            source_operation_id: None,
            source_fingerprint: fixture_fingerprint(&format!("source-{element_id}")),
            mesh_fingerprint: fixture_fingerprint(&format!("mesh-{element_id}")),
            triangle_count: 12,
            world_bounds: Aabb::new(Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0)),
            visible: true,
            sections: BTreeSet::new(),
            role: SceneObjectRole::ModelGeometry,
            clash: ClashInclusion::Included,
        }
    }

    fn admitted_fixture_record(binding: &SceneSourceBinding, uuid: &str, revision: u64) -> Value {
        json!({
            "object_id":binding.object_id.to_string(),
            "document_uuid":uuid,
            "document_revision":revision.to_string(),
            "source_identity":binding.source,
            "source_geometry_verification_status":"ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE",
            "physical_geometry_scope":PHYSICAL_GEOMETRY_SCOPE,
            "source_geometry_quality":{
                "representation":"idealized_profile_triangle_mesh_not_brep",
                "physical_steel_profile_admission":"EXPLICIT_GEOMETRY_ONLY_ADMISSION",
                "engineering_capacity":"NOT_VERIFIED",
                "exact_source_solid_equivalence":false
            },
            "bim_brep_equivalence_verified":false,
            "engineering_capacity":"NOT_VERIFIED"
        })
    }

    fn sample_member_admission(with_admission: bool) -> Value {
        let mut request = crate::sample::demo_request("before").unwrap();
        if with_admission {
            for batch in &mut request.batches {
                for command in &mut batch.commands {
                    if let Command::StructuralConfigurator(
                        StructuralConfiguratorCommand::UpdateBuildingAndRegenerate { building, .. },
                    ) = command
                    {
                        for profile in &mut building.profiles {
                            if let Some(visual) = profile.visualization.as_ref() {
                                profile.physical_admission = Some(PhysicalProfileAdmission {
                                    shape: PhysicalProfileShape::IdealizedIWithoutFillets,
                                    dimension_source: PhysicalProfileDimensionSource::ExistingVisualization,
                                    dimensions_fingerprint:
                                        structural_configurator::physical_profile_dimensions_fingerprint(visual),
                                    provenance: profile.provenance.clone(),
                                    scope: PhysicalProfileAdmissionScope::GeometryOnly,
                                });
                            }
                        }
                    }
                }
            }
        }
        let original = Document::new("SYNTHETIC direct diagnostic").unwrap();
        let document = apply_batches(&original, &request.batches, false).unwrap().document;
        let state = document.structural_configurator().current().unwrap();
        let member = state.generated.members.values().next().unwrap();
        let source = SourceIdentity::Structural {
            building_id: state.building.id.clone(),
            kind: StructuralSourceKind::Member,
            semantic_id: member.id.clone(),
        };
        source_geometry_admission(&document, &source)
    }

    fn moved_current_binding(
        object_id: ObjectId,
        element_id: u64,
        uuid: &str,
        revision: u64,
    ) -> SceneSourceBinding {
        let mut binding = binding(object_id, element_id, uuid, revision);
        let x = element_id as f64 * 10.0;
        binding.mesh_fingerprint = fixture_fingerprint(&format!("current-mesh-{element_id}"));
        binding.world_bounds = Aabb::new(
            Vec3::new(x, 0.0, 0.0),
            Vec3::new(x + 1.0, 1.0, 1.0),
        );
        binding
    }

    fn baseline_row(
        a: &SceneSourceBinding,
        b: &SceneSourceBinding,
        uuid: &str,
        baseline_revision: u64,
        physical: &str,
        raw_classification: &str,
        underlying: Option<&str>,
    ) -> Value {
        let pair = source_pair_key(&a.source, &b.source).unwrap();
        json!({
            "collision_id":baseline_id(uuid,baseline_revision,&pair),
            "source_pair_key":pair,
            "source_document_uuid":uuid,
            "baseline_revision":baseline_revision,
            "source_document_fingerprint":fixture_fingerprint("baseline-document-fingerprint"),
            "scene_fingerprint":fixture_fingerprint("baseline-scene-fingerprint"),
            "source_a":a,
            "source_b":b,
            "physical_geometry":physical,
            "raw_finding":{
                "object_a":a.object_id,
                "object_b":b.object_id,
                "source_fingerprint":fixture_fingerprint("baseline-scene-fingerprint"),
                "classification":raw_classification,
                "underlying_classification":underlying
            }
        })
    }

    #[test]
    fn source_pair_identity_is_order_independent_and_ledger_origin_is_revision_bound() {
        let a = SourceIdentity::Bim {
            element_id: ai_revit_core::ElementId::new(7),
        };
        let b = SourceIdentity::Bim {
            element_id: ai_revit_core::ElementId::new(9),
        };
        let key = source_pair_key(&a, &b).unwrap();
        assert_eq!(
            key,
            "4dc3997cbc4d78c0081a27a7d5f88620da70e24d7788f894f8edea1da1ddf0af"
        );
        assert_eq!(key, source_pair_key(&b, &a).unwrap());
        assert_ne!(baseline_id("doc", 3, &key), baseline_id("doc", 4, &key));
    }

    #[test]
    fn baseline_receipt_requires_canonical_document_and_matching_scene_fingerprints() {
        let scene_fingerprint = fixture_fingerprint("receipt-scene");
        let audit = json!({
            "source_document_fingerprint":fixture_fingerprint("receipt-document"),
            "scene_fingerprint":scene_fingerprint
        });
        let receipt = json!({"scene_fingerprint":scene_fingerprint});
        assert!(validate_baseline_receipt_scene_binding(&audit, &receipt).is_ok());
        let mut rebound_receipt = receipt.clone();
        rebound_receipt["scene_fingerprint"] = json!(fixture_fingerprint("different-scene"));
        assert!(validate_baseline_receipt_scene_binding(&audit, &rebound_receipt).is_err());
        let mut noncanonical = audit.clone();
        noncanonical["scene_fingerprint"] = json!("A".repeat(64));
        assert!(validate_baseline_receipt_scene_binding(&noncanonical, &receipt).is_err());
    }

    #[test]
    fn source_geometry_admission_requires_explicit_validated_profile_or_component_recipe() {
        let unadmitted = sample_member_admission(false);
        assert_eq!(unadmitted["source_geometry_verification_status"], "INSUFFICIENT_GEOMETRY");
        assert_eq!(
            unadmitted["source_geometry_quality"]["physical_steel_profile_admission"],
            "NOT_ADMITTED_DISPLAY_DIMENSIONS"
        );
        assert_eq!(unadmitted["bim_brep_equivalence_verified"], false);
        assert_eq!(unadmitted["engineering_capacity"], "NOT_VERIFIED");

        let admitted = sample_member_admission(true);
        assert_eq!(
            admitted["source_geometry_verification_status"],
            "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE"
        );
        assert_eq!(admitted["physical_geometry_scope"], PHYSICAL_GEOMETRY_SCOPE);
        assert_eq!(admitted["bim_brep_equivalence_verified"], false);
        assert_eq!(admitted["engineering_capacity"], "NOT_VERIFIED");

        let non_member = SourceIdentity::Bim {
            element_id: ai_revit_core::ElementId::new(44),
        };
        let quality = json!({
            "representation":"idealized_profile_triangle_mesh_not_brep",
            "physical_steel_profile_admission":"EXPLICIT_GEOMETRY_ONLY_ADMISSION"
        });
        assert_eq!(source_geometry_verification_status(&non_member, &quality), "INSUFFICIENT_GEOMETRY");
        let component = SourceIdentity::JointComponent {
            building_id: SemanticId::new("building-current").unwrap(),
            component_id: JointComponentId::new(
                JointId::new(17).unwrap(),
                ComponentKey::new("gusset").unwrap(),
            ),
        };
        assert_eq!(
            source_geometry_verification_status(
                &component,
                &json!({
                    "representation":"constructed_joint_prism_triangle_mesh_not_brep",
                    "physical_steel_profile_admission":"NOT_APPLICABLE_COMPONENT_RECIPE",
                    "exact_source_solid_equivalence":false,
                    "engineering_capacity":"NOT_VERIFIED"
                })
            ),
            "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE"
        );
    }

    #[test]
    fn actual_contact_endpoints_resolve_to_current_typed_member_and_component_sources() {
        let building_id = SemanticId::new("building-current").unwrap();
        let member_id = SemanticId::new("member-1").unwrap();
        let member = ContactEndpoint::Member {
            member: ConnectedMemberRef {
                building_id: building_id.clone(),
                member_id: member_id.clone(),
            },
        };
        let joint_id = JointId::new(17).unwrap();
        assert_eq!(
            contact_endpoint_source(&member, Some(&building_id), joint_id),
            Some(SourceIdentity::Structural {
                building_id: building_id.clone(),
                kind: StructuralSourceKind::Member,
                semantic_id: member_id,
            })
        );

        let key = ComponentKey::new("gusset").unwrap();
        let component = ContactEndpoint::Component { key: key.clone() };
        assert_eq!(
            contact_endpoint_source(&component, Some(&building_id), joint_id),
            Some(SourceIdentity::JointComponent {
                building_id,
                component_id: JointComponentId::new(joint_id, key),
            })
        );
        assert_eq!(contact_endpoint_source(&component, None, joint_id), None);
    }

    #[test]
    fn current_joint_pair_mapping_is_source_revision_bound() {
        let building_id = SemanticId::new("building-current").unwrap();
        let member_source = SourceIdentity::Structural {
            building_id: building_id.clone(),
            kind: StructuralSourceKind::Member,
            semantic_id: SemanticId::new("member-1").unwrap(),
        };
        let component_source = SourceIdentity::JointComponent {
            building_id,
            component_id: JointComponentId::new(
                JointId::new(17).unwrap(),
                ComponentKey::new("gusset").unwrap(),
            ),
        };
        let second_member_source = SourceIdentity::Structural {
            building_id: SemanticId::new("building-current").unwrap(),
            kind: StructuralSourceKind::Member,
            semantic_id: SemanticId::new("member-2").unwrap(),
        };
        let third_member_source = SourceIdentity::Structural {
            building_id: SemanticId::new("building-current").unwrap(),
            kind: StructuralSourceKind::Member,
            semantic_id: SemanticId::new("member-3").unwrap(),
        };
        let pair = source_pair_key(&member_source, &component_source).unwrap();
        let direct_member_pair = source_pair_key(&member_source, &second_member_source).unwrap();
        let member_participation_pair = source_pair_key(&member_source, &third_member_source).unwrap();
        let current = json!({
            "source_document_uuid":"11111111-1111-4111-8111-111111111111",
            "source_revision":"4",
            "actual_contact_declarations":[{
                "source_document_uuid":"11111111-1111-4111-8111-111111111111",
                "document_revision":"4",
                "source_pair_key":pair,
                "source_pair_resolution":"RESOLVED_TYPED_SOURCE_PAIR",
                "source_from":member_source,
                "source_to":component_source,
                "actual_document_joint_id":"17"
            },{
                "source_document_uuid":"11111111-1111-4111-8111-111111111111",
                "document_revision":"4",
                "source_pair_key":direct_member_pair,
                "source_pair_resolution":"RESOLVED_TYPED_SOURCE_PAIR",
                "source_from":member_source,
                "source_to":second_member_source,
                "actual_document_joint_id":"17"
            }],
            "actual_document_joint_participation":[{
                "source_document_uuid":"11111111-1111-4111-8111-111111111111",
                "document_revision":"4",
                "actual_document_joint_id":"17",
                "joint_family":"KM01",
                "source_pair_key":member_participation_pair,
                "source_a":member_source,
                "source_b":third_member_source,
                "relationship":"BOTH_MEMBERS_IN_JOINT_NOT_DIRECT_CONTACT",
                "association_basis":"CURRENT_DOCUMENT_JOINT_DEFINITION_MEMBERS",
                "does_not_override_physical_classification":true
            }]
        });
        let mapped = actual_joint_ids_by_pair(&current).unwrap();
        assert_eq!(mapped[&pair], BTreeSet::from(["17".to_owned()]));
        assert_eq!(mapped[&direct_member_pair], BTreeSet::from(["17".to_owned()]));
        assert!(!mapped.contains_key(&member_participation_pair));
        let participation = actual_joint_participation_by_pair(&current).unwrap();
        assert_eq!(participation[&member_participation_pair].len(), 1);
        assert_eq!(
            participation[&member_participation_pair][0]["relationship"],
            "BOTH_MEMBERS_IN_JOINT_NOT_DIRECT_CONTACT"
        );
        assert!(!participation.contains_key(&direct_member_pair));

        let mut mislabeled_direct_pair = current.clone();
        mislabeled_direct_pair["actual_document_joint_participation"][0]["source_pair_key"] =
            json!(direct_member_pair);
        mislabeled_direct_pair["actual_document_joint_participation"][0]["source_b"] =
            json!(second_member_source);
        assert!(actual_joint_participation_by_pair(&mislabeled_direct_pair).is_err());

        let mut stale = current.clone();
        stale["actual_contact_declarations"][0]["document_revision"] = json!("3");
        assert!(actual_joint_ids_by_pair(&stale).is_err());
        stale = current.clone();
        stale["actual_document_joint_participation"][0]["document_revision"] = json!("3");
        assert!(actual_joint_participation_by_pair(&stale).is_err());
    }

    #[test]
    fn baseline_dispositions_carry_all_direct_and_conditional_ids_with_current_mappings() {
        const UUID: &str = "11111111-1111-4111-8111-111111111111";
        const BASELINE_REVISION: u64 = 3;
        const CURRENT_REVISION: u64 = 4;
        let mut objects = BTreeMap::new();
        let mut direct_rows = Vec::new();
        let mut conditional_rows = Vec::new();
        let mut current_participation = Vec::new();
        let mut next_id = 1u64;

        for _ in 0..68 {
            let mut a = binding(next_id, next_id, UUID, BASELINE_REVISION);
            let mut b = binding(next_id + 1, next_id + 1, UUID, BASELINE_REVISION);
            if next_id == 1 {
                a.source = SourceIdentity::Structural {
                    building_id: SemanticId::new("building-current").unwrap(),
                    kind: StructuralSourceKind::Member,
                    semantic_id: SemanticId::new("column-1").unwrap(),
                };
                b.source = SourceIdentity::Structural {
                    building_id: SemanticId::new("building-current").unwrap(),
                    kind: StructuralSourceKind::Member,
                    semantic_id: SemanticId::new("rafter-1").unwrap(),
                };
                let pair = source_pair_key(&a.source, &b.source).unwrap();
                current_participation.push(json!({
                    "source_document_uuid":UUID,
                    "document_revision":CURRENT_REVISION.to_string(),
                    "actual_document_joint_id":"17",
                    "joint_family":"KM05",
                    "source_pair_key":pair,
                    "source_a":a.source,
                    "source_b":b.source,
                    "relationship":"BOTH_MEMBERS_IN_JOINT_NOT_DIRECT_CONTACT",
                    "association_basis":"CURRENT_DOCUMENT_JOINT_DEFINITION_MEMBERS",
                    "does_not_override_physical_classification":true
                }));
            }
            let mut current_a = moved_current_binding(a.object_id, next_id, UUID, CURRENT_REVISION);
            let mut current_b = moved_current_binding(b.object_id, next_id + 1, UUID, CURRENT_REVISION);
            current_a.source = a.source.clone();
            current_b.source = b.source.clone();
            objects.insert(a.object_id, current_a);
            objects.insert(b.object_id, current_b);
            direct_rows.push(baseline_row(
                &a, &b, UUID, BASELINE_REVISION, "PENETRATION", "penetration", None,
            ));
            next_id += 2;
        }
        for index in 0..137 {
            let a = binding(next_id, next_id, UUID, BASELINE_REVISION);
            let b = binding(next_id + 1, next_id + 1, UUID, BASELINE_REVISION);
            objects.insert(a.object_id, moved_current_binding(a.object_id, next_id, UUID, CURRENT_REVISION));
            objects.insert(b.object_id, moved_current_binding(b.object_id, next_id + 1, UUID, CURRENT_REVISION));
            let (physical, underlying) = if index < 115 {
                ("PENETRATION", "penetration")
            } else {
                ("TOUCHING", "touching")
            };
            conditional_rows.push(baseline_row(
                &a,
                &b,
                UUID,
                BASELINE_REVISION,
                physical,
                "intentional_joint",
                Some(underlying),
            ));
            next_id += 2;
        }

        let baseline = json!({
            "source_document_uuid":UUID,
            "source_revision":BASELINE_REVISION,
            "source_document_fingerprint":fixture_fingerprint("baseline-document-fingerprint"),
            "scene_fingerprint":fixture_fingerprint("baseline-scene-fingerprint"),
            "unexempted_penetration_count":68,
            "conditional_joint_count":137,
            "rows":direct_rows,
            "conditional_joint_inventory":conditional_rows
        });
        let manifest = SceneManifest {
            schema_version: 1,
            document_uuid: UUID.to_owned(),
            document_revision: CURRENT_REVISION,
            coordinate_system: "m/Z-up".to_owned(),
            objects,
            building_bounds: None,
            overall_bounds: None,
            section_bounds: BTreeMap::new(),
            foundation_bounds: BTreeMap::new(),
            issues: Vec::new(),
            scene_fingerprint: fixture_fingerprint("current-scene-fingerprint"),
        };
        let report = ClashReport {
            engine_version: "test".to_owned(),
            source_fingerprint: manifest.scene_fingerprint.clone(),
            input_fingerprint: "test-input".to_owned(),
            complete: true,
            findings: Vec::new(),
            object_issues: Vec::new(),
            stats: Default::default(),
            limitations: Vec::new(),
        };
        let current = json!({
            "source_document_uuid":UUID,
            "source_revision":CURRENT_REVISION,
            "source_document_fingerprint":fixture_fingerprint("current-document-fingerprint"),
            "scene_fingerprint":fixture_fingerprint("current-scene-fingerprint"),
            "source_geometry_admissions_by_object_id":manifest.objects.iter().map(|(object_id,binding)|
                (object_id.to_string(),admitted_fixture_record(binding,UUID,CURRENT_REVISION))
            ).collect::<serde_json::Map<String,Value>>(),
            "actual_contact_declarations":[],
            "actual_document_joint_participation":current_participation
        });

        let compared = compare_baseline(
            &baseline, &current, &manifest, &report, 0.03, 1.0e-6,
        ).unwrap();
        assert_eq!(compared["baseline_count"], 68);
        assert_eq!(compared["conditional_inventory_count"], 137);
        assert_eq!(compared["dispositions"].as_array().unwrap().len(), 68);
        assert_eq!(compared["conditional_dispositions"].as_array().unwrap().len(), 137);
        assert_eq!(compared["conditional_joint_inventory"], baseline["conditional_joint_inventory"]);

        for (index, (baseline_row, disposition)) in baseline["rows"].as_array().unwrap()
            .iter().zip(compared["dispositions"].as_array().unwrap())
            .enumerate()
        {
            assert_eq!(disposition["collision_id"], baseline_row["collision_id"]);
            assert_eq!(disposition["baseline_collision_id"], baseline_row["collision_id"]);
            assert_eq!(disposition["current_mapping_status"], "BOTH_TYPED_SOURCES_MAPPED");
            assert_eq!(disposition["physical_geometry"], "SEPARATED");
            assert_eq!(disposition["source_geometry_verification_status"], "ADMITTED_IDEALIZED_PROFILE_MESH_SCOPE");
            assert_eq!(disposition["baseline_source_geometry_verification_status"], "UNKNOWN");
            assert_eq!(disposition["disposition_status"], "UNVERIFIED_CONNECTION");
            assert_eq!(disposition["check_outcome"], "CONNECTION_NOT_VERIFIED");
            assert_eq!(disposition["geometry_changed"], true);
            assert_eq!(disposition["load_path_status"], "NOT_VERIFIED");
            assert_eq!(disposition["engineering_verification_status"], "STRUCTURAL_CAPACITY_NOT_VERIFIED");
            assert_eq!(
                disposition["actual_document_joint_participation"].as_array().unwrap().len(),
                if index == 0 { 1 } else { 0 }
            );
        }
        assert_eq!(compared["dispositions"][0]["current_document_joint_ids"].as_array().unwrap().len(), 0);
        let participant = &compared["dispositions"][0]["actual_document_joint_participation"][0];
        assert_eq!(participant["actual_document_joint_id"], "17");
        assert_eq!(participant["joint_family"], "KM05");
        assert_eq!(
            participant["relationship"],
            "BOTH_MEMBERS_IN_JOINT_NOT_DIRECT_CONTACT"
        );
        let conditional = compared["conditional_dispositions"].as_array().unwrap();
        for (index, (baseline_row, disposition)) in baseline["conditional_joint_inventory"].as_array().unwrap()
            .iter().zip(conditional)
            .enumerate()
        {
            assert_eq!(disposition["collision_id"], baseline_row["collision_id"]);
            assert_eq!(disposition["baseline_collision_id"], baseline_row["collision_id"]);
            assert_eq!(disposition["current_mapping_status"], "BOTH_TYPED_SOURCES_MAPPED");
            assert_eq!(disposition["physical_geometry"], "SEPARATED");
            assert_eq!(disposition["disposition_status"], "UNVERIFIED_CONNECTION");
            assert_eq!(disposition["check_outcome"], "CONNECTION_NOT_VERIFIED");
            assert_eq!(disposition["penetration_removed"], index < 115);
            assert_eq!(disposition["load_path_status"], "NOT_VERIFIED");
        }
        assert_eq!(conditional[115]["original_physical_geometry"], "TOUCHING");
        assert_eq!(conditional[136]["original_physical_geometry"], "TOUCHING");

        let mut missing_admissions = current.clone();
        missing_admissions
            .as_object_mut()
            .unwrap()
            .remove("source_geometry_admissions_by_object_id");
        let insufficient = compare_baseline(
            &baseline, &missing_admissions, &manifest, &report, 0.03, 1.0e-6,
        )
        .unwrap();
        for disposition in insufficient["dispositions"].as_array().unwrap() {
            assert_eq!(disposition["physical_geometry"], "SEPARATED");
            assert_eq!(disposition["penetration_removed"], true);
            assert_eq!(disposition["source_geometry_verification_status"], "INSUFFICIENT_GEOMETRY");
            assert_eq!(disposition["baseline_source_geometry_verification_status"], "UNKNOWN");
            assert_eq!(disposition["disposition_status"], "INSUFFICIENT_GEOMETRY");
            assert_eq!(disposition["check_outcome"], "INSUFFICIENT_GEOMETRY");
        }

        let mut wrong_raw_object = baseline.clone();
        wrong_raw_object["rows"][0]["raw_finding"]["object_a"] = json!("999999");
        assert!(compare_baseline(
            &wrong_raw_object, &current, &manifest, &report, 0.03, 1.0e-6,
        )
        .is_err());

        let mut malformed_source_hash = baseline.clone();
        malformed_source_hash["rows"][0]["source_a"]["source_fingerprint"] =
            json!("A".repeat(64));
        assert!(compare_baseline(
            &malformed_source_hash, &current, &manifest, &report, 0.03, 1.0e-6,
        )
        .is_err());

        let mut wrong_row_scene = baseline.clone();
        wrong_row_scene["rows"][0]["scene_fingerprint"] =
            json!(fixture_fingerprint("other-scene"));
        assert!(compare_baseline(
            &wrong_row_scene, &current, &manifest, &report, 0.03, 1.0e-6,
        )
        .is_err());

        let mut wrong_raw_fingerprint = baseline.clone();
        wrong_raw_fingerprint["rows"][0]["raw_finding"]["source_fingerprint"] =
            json!(fixture_fingerprint("other-scene"));
        assert!(compare_baseline(
            &wrong_raw_fingerprint, &current, &manifest, &report, 0.03, 1.0e-6,
        )
        .is_err());
    }
}
