//! Synthetic authoring templates for three restricted KM joint families.
//!
//! These functions only assemble existing `km_joint_core` recipe DTOs from a
//! configured Document's actual generated member/node identities and profile
//! admissions. They add no geometry kernel and do not build or attest meshes;
//! Core's `preview_joint_command` / `compile_joint_geometry` remains the sole
//! body-construction path. Every recipe is marked synthetic and its declared
//! contacts remain unverified.

use ai_revit_core::Document;
use km_joint_core::{
    ComponentKey, ConnectedMemberRef, ContactEndpoint, DeclaredContact,
    JointComponentDefinition, JointDefinition, JointFamily, JointFrameBinding,
    JointGeometryScope, JointParameters, MemberEnd, MemberEndRef, MemberPreparation,
    PlatePrism, PlaneRecipe,
};
use std::collections::{BTreeMap, BTreeSet};
use structural_configurator::{
    BuildingConfig, GeneratedBuilding, GeneratedMember, GeneratedNode, MemberProfile,
    MemberRole, Provenance, RoofKind, SectionConfig,
};

const SECTION_A_ID: &str = "A";
const COORDINATE_TOLERANCE_M: f64 = 1.0e-6;
const FACE_ALIGNMENT_TOLERANCE: f64 = 1.0e-5;
const EAVE_PLATE_HALF_SPAN_MM: f64 = 180.0;
const EAVE_PLATE_HALF_HEIGHT_MM: f64 = 250.0;
const RIDGE_PLATE_HALF_WIDTH_MM: f64 = 200.0;
const RIDGE_PLATE_HALF_HEIGHT_MM: f64 = 250.0;
// Research-only envelope allowance, not a designed edge distance or capacity.
const GUSSET_ENVELOPE_MARGIN_MM: f64 = 100.0;

#[derive(Clone, Copy, Debug)]
struct SiteAxes {
    span: [f64; 2],
    transverse: [f64; 2],
    u_min: f64,
    u_max: f64,
    v_min: f64,
    v_max: f64,
}

#[derive(Clone, Debug)]
struct SharedPair {
    first: MemberEndRef,
    second: MemberEndRef,
    node_id: structural_configurator::SemanticId,
}

#[derive(Clone, Copy, Debug)]
struct MemberFrame {
    origin: [f64; 3],
    u: [f64; 3],
    v: [f64; 3],
    e: [f64; 3],
}

/// Produces KM05 brace/gusset, KM07 eave/column, and KM08 ridge recipes.
///
/// The selected sites are source-bound to section A's actual generated
/// endpoints: KM08 at the minimum-span ridge, KM05 at the minimum-span brace
/// and mid-length eave, and KM07 at the minimum-span outer eave. Heights come
/// from the current A roof configuration and are matched to generated nodes,
/// so an absolute base elevation such as 99.8 m and a later A eave update to
/// 8 m above that base are followed without hard-coded world-Z coordinates.
/// Missing, ambiguous, non-A-only, or unadmitted sources fail with a diagnostic
/// instead of yielding a partial set of templates.
pub fn template_definitions(document: &Document) -> Result<Vec<JointDefinition>, String> {
    let configured = document
        .structural_configurator()
        .current()
        .ok_or("KM templates require a current configured building")?;
    let building = &configured.building;
    let generated = &configured.generated;
    structural_configurator::validate_generated_binding(building, generated)
        .map_err(|error| format!("configured source binding is invalid: {error}"))?;

    let section = building
        .sections
        .iter()
        .find(|section| section.id.as_str() == SECTION_A_ID)
        .ok_or("KM templates require configured section A")?;
    if section.roof.kind != RoofKind::Gable {
        return Err("KM templates require section A to have a supported gable roof".into());
    }
    let base_z = section.roof.base_abs_m;
    let eave_z = section.roof.eave_abs_m;
    let ridge_z = section.roof.ridge_abs_m;
    if ![base_z, eave_z, ridge_z].iter().all(|value| value.is_finite())
        || eave_z <= base_z
        || ridge_z <= eave_z
    {
        return Err("section A base/eave/ridge elevations are invalid for KM templates".into());
    }

    let axes = actual_site_axes(building, section, generated)?;
    if axes.v_max - axes.v_min <= 2.0 * COORDINATE_TOLERANCE_M
        || axes.u_max - axes.u_min <= 2.0 * COORDINATE_TOLERANCE_M
    {
        return Err("section A generated node bounds are too small to locate distinct KM sites".into());
    }
    let v_mid = (axes.v_min + axes.v_max) * 0.5;
    let u_mid = (axes.u_min + axes.u_max) * 0.5;

    let ridge_pair = unique_same_role_pair(
        generated,
        &section.id,
        &building.id,
        MemberRole::Rafter,
        |node| {
            near(node.position_m[2], ridge_z)
                && near(project_xy(node.position_m, axes.span), u_mid)
                && near(project_xy(node.position_m, axes.transverse), axes.v_min)
        },
        "KM08 A-only ridge at the first generated frame",
    )?;
    let (ridge_left, ridge_right) = order_rafters_across_ridge(generated, &ridge_pair, axes.span)?;

    let eave_pair = unique_role_pair(
        generated,
        &section.id,
        &building.id,
        MemberRole::Column,
        MemberRole::Rafter,
        |node| {
            near(node.position_m[2], eave_z)
                && near(project_xy(node.position_m, axes.span), axes.u_min)
                && near(project_xy(node.position_m, axes.transverse), axes.v_max)
        },
        "KM07 A-only outer eave at the last generated frame",
    )?;
    let (eave_column, eave_rafter) = (eave_pair.first.clone(), eave_pair.second.clone());

    let brace_pair = unique_role_pair(
        generated,
        &section.id,
        &building.id,
        MemberRole::Brace,
        MemberRole::Column,
        |node| {
            near(node.position_m[2], eave_z)
                && near(project_xy(node.position_m, axes.span), axes.u_min)
                && near(project_xy(node.position_m, axes.transverse), v_mid)
        },
        "KM05 A-only outer brace at the middle eave frame",
    )?;
    let (brace, brace_column) = (brace_pair.first.clone(), brace_pair.second.clone());
    verify_brace_reaches_configured_base(generated, &brace_pair, base_z)?;

    ensure_distinct_sites(generated, [&ridge_pair, &eave_pair, &brace_pair])?;
    ensure_distinct_preparation_ends([
        &ridge_left,
        &ridge_right,
        &eave_column,
        &eave_rafter,
        &brace,
        &brace_column,
    ])?;
    for member_ref in [
        &ridge_left,
        &ridge_right,
        &eave_column,
        &eave_rafter,
        &brace,
        &brace_column,
    ] {
        require_admitted_profile(generated, &member_ref.member.member_id)?;
    }

    let km05 = km05_gusset_definition(
        generated,
        axes,
        &brace,
        &brace_column,
        &brace_pair,
    )?;
    let km07 = km07_eave_definition(
        generated,
        axes,
        &eave_column,
        &eave_rafter,
    )?;
    let km08 = km08_ridge_definition(
        generated,
        axes,
        &ridge_left,
        &ridge_right,
    )?;
    Ok(vec![km05, km07, km08])
}

fn actual_site_axes(
    building: &BuildingConfig,
    section: &SectionConfig,
    generated: &GeneratedBuilding,
) -> Result<SiteAxes, String> {
    let local_span = normalize2(section.grid.span_direction)
        .ok_or("section A span direction is invalid")?;
    let local_transverse = [-local_span[1], local_span[0]];
    let (sin, cos) = building.transform.rotation_rad.sin_cos();
    let rotate = |direction: [f64; 2]| {
        [
            cos * direction[0] - sin * direction[1],
            sin * direction[0] + cos * direction[1],
        ]
    };
    let span = rotate(local_span);
    let transverse = rotate(local_transverse);

    let positions = generated
        .nodes
        .values()
        .filter(|node| node.owners.contains(&section.id))
        .map(|node| node.position_m)
        .filter(|point| point.iter().all(|value| value.is_finite()))
        .collect::<Vec<_>>();
    if positions.is_empty() {
        return Err("section A has no finite generated node coordinates".into());
    }
    let mut u_min = f64::INFINITY;
    let mut u_max = f64::NEG_INFINITY;
    let mut v_min = f64::INFINITY;
    let mut v_max = f64::NEG_INFINITY;
    for position in positions {
        let u = project_xy(position, span);
        let v = project_xy(position, transverse);
        u_min = u_min.min(u);
        u_max = u_max.max(u);
        v_min = v_min.min(v);
        v_max = v_max.max(v);
    }
    Ok(SiteAxes {
        span,
        transverse,
        u_min,
        u_max,
        v_min,
        v_max,
    })
}

fn unique_role_pair(
    generated: &GeneratedBuilding,
    section_id: &structural_configurator::SemanticId,
    building_id: &structural_configurator::SemanticId,
    first_role: MemberRole,
    second_role: MemberRole,
    matches_node: impl Fn(&GeneratedNode) -> bool,
    label: &str,
) -> Result<SharedPair, String> {
    let first = a_only_members(generated, section_id, first_role);
    let second = a_only_members(generated, section_id, second_role);
    let mut matches = Vec::new();
    for a in &first {
        for b in &second {
            if a.id == b.id {
                continue;
            }
            for (a_end, a_node) in member_ends(a) {
                for (b_end, b_node) in member_ends(b) {
                    if a_node != b_node {
                        continue;
                    }
                    let node = generated
                        .nodes
                        .get(a_node)
                        .ok_or_else(|| format!("{label}: generated endpoint node is absent"))?;
                    if matches_node(node) {
                        matches.push(SharedPair {
                            first: member_end_ref(building_id, a, a_end),
                            second: member_end_ref(building_id, b, b_end),
                            node_id: a_node.clone(),
                        });
                    }
                }
            }
        }
    }
    take_unique(matches, label)
}

fn unique_same_role_pair(
    generated: &GeneratedBuilding,
    section_id: &structural_configurator::SemanticId,
    building_id: &structural_configurator::SemanticId,
    role: MemberRole,
    matches_node: impl Fn(&GeneratedNode) -> bool,
    label: &str,
) -> Result<SharedPair, String> {
    let members = a_only_members(generated, section_id, role);
    let mut matches = Vec::new();
    for first_index in 0..members.len() {
        for second_index in (first_index + 1)..members.len() {
            let first = members[first_index];
            let second = members[second_index];
            for (first_end, first_node) in member_ends(first) {
                for (second_end, second_node) in member_ends(second) {
                    if first_node != second_node {
                        continue;
                    }
                    let node = generated
                        .nodes
                        .get(first_node)
                        .ok_or_else(|| format!("{label}: generated endpoint node is absent"))?;
                    if matches_node(node) {
                        matches.push(SharedPair {
                            first: member_end_ref(building_id, first, first_end),
                            second: member_end_ref(building_id, second, second_end),
                            node_id: first_node.clone(),
                        });
                    }
                }
            }
        }
    }
    take_unique(matches, label)
}

fn take_unique(mut matches: Vec<SharedPair>, label: &str) -> Result<SharedPair, String> {
    if matches.len() != 1 {
        return Err(format!(
            "{label}: expected one shared generated node, found {}",
            matches.len()
        ));
    }
    Ok(matches.remove(0))
}

fn a_only_members<'a>(
    generated: &'a GeneratedBuilding,
    section_id: &structural_configurator::SemanticId,
    role: MemberRole,
) -> Vec<&'a GeneratedMember> {
    generated
        .members
        .values()
        .filter(|member| {
            member.role == role
                && member.owners.len() == 1
                && member.owners.contains(section_id)
        })
        .collect()
}

fn member_ends(
    member: &GeneratedMember,
) -> [(MemberEnd, &structural_configurator::SemanticId); 2] {
    [
        (MemberEnd::Start, &member.start),
        (MemberEnd::End, &member.end),
    ]
}

fn member_end_ref(
    building_id: &structural_configurator::SemanticId,
    member: &GeneratedMember,
    end: MemberEnd,
) -> MemberEndRef {
    MemberEndRef {
        member: ConnectedMemberRef {
            building_id: building_id.clone(),
            member_id: member.id.clone(),
        },
        end,
    }
}

fn order_rafters_across_ridge(
    generated: &GeneratedBuilding,
    pair: &SharedPair,
    span: [f64; 2],
) -> Result<(MemberEndRef, MemberEndRef), String> {
    let first_member = generated
        .members
        .get(&pair.first.member.member_id)
        .ok_or("KM08 first rafter is absent from the current source")?;
    let second_member = generated
        .members
        .get(&pair.second.member.member_id)
        .ok_or("KM08 second rafter is absent from the current source")?;
    let first_other = other_endpoint(first_member, &pair.node_id)
        .ok_or("KM08 first rafter has no distinct eave endpoint")?;
    let second_other = other_endpoint(second_member, &pair.node_id)
        .ok_or("KM08 second rafter has no distinct eave endpoint")?;
    let first_node = generated
        .nodes
        .get(first_other)
        .ok_or("KM08 first rafter eave node is absent")?;
    let second_node = generated
        .nodes
        .get(second_other)
        .ok_or("KM08 second rafter eave node is absent")?;
    let first_u = project_xy(first_node.position_m, span);
    let second_u = project_xy(second_node.position_m, span);
    if near(first_u, second_u) {
        return Err("KM08 ridge rafters do not occupy opposite generated roof slopes".into());
    }
    if first_u < second_u {
        Ok((pair.first.clone(), pair.second.clone()))
    } else {
        Ok((pair.second.clone(), pair.first.clone()))
    }
}

fn other_endpoint<'a>(
    member: &'a GeneratedMember,
    shared_node: &structural_configurator::SemanticId,
) -> Option<&'a structural_configurator::SemanticId> {
    if &member.start == shared_node {
        Some(&member.end)
    } else if &member.end == shared_node {
        Some(&member.start)
    } else {
        None
    }
}

fn verify_brace_reaches_configured_base(
    generated: &GeneratedBuilding,
    pair: &SharedPair,
    base_z: f64,
) -> Result<(), String> {
    let brace = generated
        .members
        .get(&pair.first.member.member_id)
        .ok_or("KM05 brace is absent from the current source")?;
    let base_node_id = other_endpoint(brace, &pair.node_id)
        .ok_or("KM05 brace has no distinct generated base endpoint")?;
    let base_node = generated
        .nodes
        .get(base_node_id)
        .ok_or("KM05 brace base node is absent from the current source")?;
    if !near(base_node.position_m[2], base_z) {
        return Err(format!(
            "KM05 A-only brace does not reach section A's configured base elevation {:.6} m",
            base_z
        ));
    }
    Ok(())
}

fn ensure_distinct_sites(
    generated: &GeneratedBuilding,
    pairs: [&SharedPair; 3],
) -> Result<(), String> {
    let mut ids = BTreeSet::new();
    for pair in pairs {
        if !ids.insert(pair.node_id.clone()) {
            return Err("KM05/KM07/KM08 templates resolved to a shared site; refusing conflicting preparations".into());
        }
        if !generated.nodes.contains_key(&pair.node_id) {
            return Err("template site node is absent from the current generated source".into());
        }
    }
    Ok(())
}

fn require_admitted_profile<'a>(
    generated: &'a GeneratedBuilding,
    member_id: &structural_configurator::SemanticId,
) -> Result<(&'a MemberProfile, &'a structural_configurator::ProfileVisual), String> {
    let member = generated
        .members
        .get(member_id)
        .ok_or_else(|| format!("template member {member_id} is absent"))?;
    let profile = generated
        .profiles
        .iter()
        .find(|profile| profile.id == member.profile_id)
        .ok_or_else(|| format!("template member {} has no current profile", member.id))?;
    if profile.physical_admission.is_none() {
        return Err(format!(
            "template member {} uses profile {} without explicit physical-profile admission",
            member.id, profile.id
        ));
    }
    structural_configurator::validate_physical_profile_admission(profile)
        .map_err(|error| format!("template member {} profile admission is invalid: {error}", member.id))?;
    let visual = profile
        .visualization
        .as_ref()
        .ok_or_else(|| format!("template profile {} has no admitted visualization dimensions", profile.id))?;
    Ok((profile, visual))
}

fn km05_gusset_definition(
    generated: &GeneratedBuilding,
    site_axes: SiteAxes,
    brace: &MemberEndRef,
    column: &MemberEndRef,
    pair: &SharedPair,
) -> Result<JointDefinition, String> {
    let column_member = generated
        .members
        .get(&column.member.member_id)
        .ok_or("KM05 column is absent from the current source")?;
    let brace_member = generated
        .members
        .get(&brace.member.member_id)
        .ok_or("KM05 brace is absent from the current source")?;
    let (_, column_visual) = require_admitted_profile(generated, &column.member.member_id)?;
    let (_, brace_visual) = require_admitted_profile(generated, &brace.member.member_id)?;
    let brace_node_id = other_endpoint(brace_member, &pair.node_id)
        .ok_or("KM05 brace endpoint does not match its selected shared site")?;
    let site = node_for_end(generated, brace)?;
    if site.id != pair.node_id || node_for_end(generated, column)?.id != pair.node_id {
        return Err("KM05 brace and support no longer share the selected generated node".into());
    }
    let far = generated
        .nodes
        .get(brace_node_id)
        .ok_or("KM05 brace base node is absent")?;
    let column_frame = member_frame(generated, column)?;
    let brace_delta = sub3(far.position_m, site.position_m);
    let transverse = transverse_3d(site_axes);
    let side_projection = dot3(brace_delta, transverse);
    let side_sign = scalar_sign(side_projection, "KM05 retained brace transverse direction")?;
    let side_world = scale3(transverse, side_sign);
    aligned_sign(side_world, column_frame.v, "KM05 column face toward retained brace")?;
    let thickness_mm = 10.0;
    let outer_face = add3(
        site.position_m,
        scale3(side_world, column_visual.depth_m * 0.5 + thickness_mm * 0.001),
    );
    let toward_brace = dot3(brace_delta, side_world);
    if toward_brace <= COORDINATE_TOLERANCE_M {
        return Err("KM05 brace retained leg does not reach the selected column face".into());
    }
    let cut_fraction = (column_visual.depth_m * 0.5 + thickness_mm * 0.001) / toward_brace;
    if !(0.0..=1.0).contains(&cut_fraction) {
        return Err("KM05 brace end plane falls outside its generated blank".into());
    }
    let cut_center = add3(site.position_m, scale3(brace_delta, cut_fraction));
    let brace_frame = member_frame(generated, brace)?;
    let span = span_3d(site_axes);
    let vertical = [0.0, 0.0, 1.0];
    let along_span_half_mm = cut_profile_half(brace_visual, brace_frame, transverse, span)? * 1000.0;
    let vertical_half_mm = cut_profile_half(brace_visual, brace_frame, transverse, vertical)? * 1000.0;
    let plate_u = scale3(span, side_sign);
    let cut_u_mm = dot3(sub3(cut_center, site.position_m), plate_u) * 1000.0;
    let cut_z_mm = (cut_center[2] - site.position_m[2]) * 1000.0;
    // Envelope the actual affine plane section, plus the column face up to
    // its endpoint. A rectangle avoids narrowing the envelope at either end.
    // The explicit synthetic 100 mm allowance also covers the retained demo's
    // subsequent A eave edit from 7 m to 8 m without rewriting saved recipes.
    let bottom_z_mm = (cut_z_mm - vertical_half_mm).min(0.0) - GUSSET_ENVELOPE_MARGIN_MM;
    let top_z_mm = (cut_z_mm + vertical_half_mm).max(0.0) + GUSSET_ENVELOPE_MARGIN_MM;
    let half_span_mm = (column_visual.width_m * 500.0)
        .max(cut_u_mm.abs() + along_span_half_mm) + GUSSET_ENVELOPE_MARGIN_MM;
    let polygon_mm = vec![
        [-half_span_mm, bottom_z_mm],
        [half_span_mm, bottom_z_mm],
        [half_span_mm, top_z_mm],
        [-half_span_mm, top_z_mm],
    ];
    let key = ComponentKey::new("km05_gusset").map_err(|error| error.to_string())?;
    let provenance = synthetic_provenance(
        "SYNTHETIC KM05 authoring template only; 10 mm hole-free gusset prism with affine cut-section envelope and research-only 100 mm margin; brace/support contacts and adequacy are not verified",
    );
    let prism = plate_prism_from_world(
        generated,
        column,
        outer_face,
        [plate_u, vertical, scale3(side_world, -1.0)],
        polygon_mm,
        thickness_mm,
        column_member.material_id.clone(),
        provenance.clone(),
    )?;
    let prep_brace = preparation_at_world_plane(
        generated,
        brace,
        column,
        outer_face,
        transverse,
        0.0,
        "SYNTHETIC KM05 brace end cut on the gusset outer-face plane",
    )?;
    let prep_column = preparation_at_world_plane(
        generated,
        column,
        column,
        site.position_m,
        vertical,
        0.0,
        "SYNTHETIC KM05 unchanged horizontal column-end trim",
    )?;
    let contacts = vec![
        contact(&brace.member, &key),
        contact(&column.member, &key),
    ];
    Ok(definition(
        JointFamily::Km05,
        JointGeometryScope::Km05GussetPlanar,
        [brace.member.clone(), column.member.clone()],
        key,
        JointComponentDefinition::Gusset { prism },
        vec![prep_brace, prep_column],
        contacts,
        provenance,
    ))
}

fn km07_eave_definition(
    generated: &GeneratedBuilding,
    site_axes: SiteAxes,
    column: &MemberEndRef,
    rafter: &MemberEndRef,
) -> Result<JointDefinition, String> {
    let column_member = generated
        .members
        .get(&column.member.member_id)
        .ok_or("KM07 column is absent from the current source")?;
    let (_, visual) = require_admitted_profile(generated, &column.member.member_id)?;
    require_admitted_profile(generated, &rafter.member.member_id)?;
    let frame = member_frame(generated, column)?;
    let site = node_for_end(generated, column)?;
    if node_for_end(generated, rafter)?.id != site.id {
        return Err("KM07 column and rafter do not share the selected generated eave node".into());
    }
    let rafter_member = generated
        .members
        .get(&rafter.member.member_id)
        .ok_or("KM07 rafter is absent from the current source")?;
    let rafter_far_id = other_endpoint(rafter_member, &site.id)
        .ok_or("KM07 rafter does not share the selected eave node")?;
    let rafter_far = generated
        .nodes
        .get(rafter_far_id)
        .ok_or("KM07 rafter retained-leg endpoint is absent")?;
    let span = span_3d(site_axes);
    let retained_projection = dot3(sub3(rafter_far.position_m, site.position_m), span);
    let face_sign = scalar_sign(retained_projection, "KM07 retained rafter span direction")?;
    let plate_normal = scale3(span, face_sign);
    aligned_sign(plate_normal, frame.u, "KM07 column face toward retained rafter")?;
    let thickness_mm = 10.0;
    let key = ComponentKey::new("km07_eave_plate").map_err(|error| error.to_string())?;
    let provenance = synthetic_provenance(
        "SYNTHETIC KM07 authoring template only; 10 mm hole-free eave plate with source-bound planar end trims; declared contacts and capacity are not verified",
    );
    let plate_inner_face = add3(
        site.position_m,
        scale3(plate_normal, visual.width_m * 0.5),
    );
    let plate_outer_face = add3(
        plate_inner_face,
        scale3(plate_normal, thickness_mm * 0.001),
    );
    let transverse = transverse_3d(site_axes);
    let vertical = [0.0, 0.0, 1.0];
    let prism = plate_prism_from_world(
        generated,
        column,
        plate_inner_face,
        [scale3(transverse, face_sign), vertical, plate_normal],
        rectangle(EAVE_PLATE_HALF_SPAN_MM, EAVE_PLATE_HALF_HEIGHT_MM),
        thickness_mm,
        column_member.material_id.clone(),
        provenance.clone(),
    )?;
    let contacts = vec![contact(&column.member, &key), contact(&rafter.member, &key)];
    Ok(definition(
        JointFamily::Km07,
        JointGeometryScope::Km07EavePlanar,
        [column.member.clone(), rafter.member.clone()],
        key,
        JointComponentDefinition::Plate { prism },
        vec![
            preparation_at_world_plane(
                generated,
                column,
                column,
                site.position_m,
                vertical,
                0.0,
                "SYNTHETIC KM07 unchanged horizontal column-end trim",
            )?,
            preparation_at_world_plane(
                generated,
                rafter,
                column,
                plate_outer_face,
                span,
                0.0,
                "SYNTHETIC KM07 rafter end cut to eave-plate outer face",
            )?,
        ],
        contacts,
        provenance,
    ))
}

fn km08_ridge_definition(
    generated: &GeneratedBuilding,
    site_axes: SiteAxes,
    left_rafter: &MemberEndRef,
    right_rafter: &MemberEndRef,
) -> Result<JointDefinition, String> {
    let left_member = generated
        .members
        .get(&left_rafter.member.member_id)
        .ok_or("KM08 left rafter is absent from the current source")?;
    require_admitted_profile(generated, &left_rafter.member.member_id)?;
    require_admitted_profile(generated, &right_rafter.member.member_id)?;
    let left_frame = member_frame(generated, left_rafter)?;
    let right_frame = member_frame(generated, right_rafter)?;
    let span = span_3d(site_axes);
    if dot3(span, left_frame.e).abs() < 0.05 || dot3(span, right_frame.e).abs() < 0.05 {
        return Err("KM08 rafter axes are not transverse to the central ridge-plate faces".into());
    }
    let ridge_node = node_for_end(generated, left_rafter)?;
    if node_for_end(generated, right_rafter)?.id != ridge_node.id {
        return Err("KM08 rafters do not share the selected generated ridge node".into());
    }
    // This deliberately narrow candidate admits only the A-only purlin whose
    // actual START is the shared ridge and whose retained axis is +transverse.
    // It does not modify the analytical endpoint or the KM05 beam conflict.
    let transverse = transverse_3d(site_axes);
    let vertical = [0.0, 0.0, 1.0];
    let purlins = generated.members.values().filter(|member| {
        member.role == MemberRole::Purlin && member.start == ridge_node.id
            && member.owners.len() == 1
            && member.owners.iter().any(|owner| owner.as_str() == SECTION_A_ID)
    }).collect::<Vec<_>>();
    if purlins.len() != 1 {
        return Err(format!("KM08 requires exactly one A-only positive-transverse purlin START at the actual ridge; found {}", purlins.len()));
    }
    let purlin_member = purlins[0];
    let purlin = member_end_ref(&generated.id, purlin_member, MemberEnd::Start);
    let purlin_frame = member_frame(generated, &purlin)?;
    let purlin_axes = [purlin_frame.u, purlin_frame.v, purlin_frame.e];
    let expected_axes = [scale3(span, -1.0), vertical, transverse];
    if purlin_axes.iter().zip(expected_axes).any(|(actual, expected)| {
        (0..3).any(|axis| (actual[axis] - expected[axis]).abs() > 1.0e-9)
    }) {
        return Err("KM08 purlin-endplate candidate does not support this purlin frame rotation or reversed axis".into());
    }
    let (_, purlin_visual) = require_admitted_profile(generated, &purlin.member.member_id)?;
    let thickness_mm = 20.0;
    let key = ComponentKey::new("km08_ridge_plate").map_err(|error| error.to_string())?;
    let provenance = synthetic_provenance(
        "SYNTHETIC KM08 authoring template only; 20 mm hole-free ridge plate and explicit 70 mm rafter-end overrun; contacts and adequacy are not verified",
    );
    let half_thickness_m = thickness_mm * 0.0005;
    let left_face = sub3(ridge_node.position_m, scale3(span, half_thickness_m));
    let right_face = add3(ridge_node.position_m, scale3(span, half_thickness_m));
    let prism = plate_prism_from_world(
        generated,
        left_rafter,
        left_face,
        [transverse, vertical, span],
        rectangle(RIDGE_PLATE_HALF_WIDTH_MM, RIDGE_PLATE_HALF_HEIGHT_MM),
        thickness_mm,
        left_member.material_id.clone(),
        provenance.clone(),
    )?;
    let end_key = ComponentKey::new("km08_purlin_end_plate").map_err(|error| error.to_string())?;
    let end_thickness_mm = 10.0;
    let end_inner_face = add3(ridge_node.position_m, scale3(transverse, RIDGE_PLATE_HALF_WIDTH_MM * 0.001));
    let end_outer_face = add3(end_inner_face, scale3(transverse, end_thickness_mm * 0.001));
    let end_prism = plate_prism_from_world(
        generated,
        left_rafter,
        end_inner_face,
        [scale3(span, -1.0), vertical, transverse],
        rectangle(purlin_visual.width_m * 500.0, purlin_visual.depth_m * 500.0),
        end_thickness_mm,
        purlin_member.material_id.clone(),
        synthetic_provenance("SYNTHETIC KM08 geometry-only purlin-endplate candidate; admitted purlin outline, 10 mm thickness and shared ridge anchor; forces, welds and capacity NOT_VERIFIED"),
    )?;
    let contacts = vec![
        contact(&left_rafter.member, &key),
        contact(&right_rafter.member, &key),
        contact(&purlin.member, &end_key),
        DeclaredContact {
            from: ContactEndpoint::Component { key: end_key.clone() },
            to: ContactEndpoint::Component { key: key.clone() },
        },
    ];
    let mut result = definition(
        JointFamily::Km08,
        JointGeometryScope::Km08RidgePlanar,
        [left_rafter.member.clone(), right_rafter.member.clone(), purlin.member.clone()],
        key,
        JointComponentDefinition::Plate { prism },
        vec![
            preparation_at_world_plane(
                generated,
                left_rafter,
                left_rafter,
                left_face,
                span,
                70.0,
                "SYNTHETIC KM08 rafter tip cut to its central-plate face; 70 mm blank allowance only",
            )?,
            preparation_at_world_plane(
                generated,
                right_rafter,
                left_rafter,
                right_face,
                span,
                70.0,
                "SYNTHETIC KM08 rafter tip cut to its central-plate face; 70 mm blank allowance only",
            )?,
            preparation_at_world_plane(
                generated,
                &purlin,
                left_rafter,
                end_outer_face,
                transverse,
                0.0,
                "SYNTHETIC KM08 purlin START trim to separate 10 mm endplate outer face; original analytical endpoint unchanged",
            )?,
        ],
        contacts,
        provenance,
    );
    result.parameters.components.insert(end_key, JointComponentDefinition::Plate { prism: end_prism });
    Ok(result)
}

fn definition(
    family: JointFamily,
    scope: JointGeometryScope,
    members: impl IntoIterator<Item = ConnectedMemberRef>,
    key: ComponentKey,
    component: JointComponentDefinition,
    preparations: Vec<MemberPreparation>,
    contacts: Vec<DeclaredContact>,
    provenance: Provenance,
) -> JointDefinition {
    JointDefinition {
        family,
        scope,
        members: members.into_iter().collect(),
        parameters: JointParameters {
            components: BTreeMap::from([(key, component)]),
        },
        preparations,
        contacts,
        provenance,
    }
}

fn preparation_at_world_plane(
    generated: &GeneratedBuilding,
    target: &MemberEndRef,
    frame_anchor: &MemberEndRef,
    point_world: [f64; 3],
    normal_world: [f64; 3],
    overrun_mm: f64,
    note: &str,
) -> Result<MemberPreparation, String> {
    let target_frame = member_frame(generated, target)?;
    let frame = member_frame(generated, frame_anchor)?;
    let member = generated
        .members
        .get(&target.member.member_id)
        .ok_or_else(|| format!("preparation target {} is absent", target.member.member_id))?;
    let normal_world = normalize3(normal_world)
        .ok_or_else(|| format!("{note}: source-bound plane normal is degenerate"))?;
    let denominator = dot3(normal_world, target_frame.e);
    if !denominator.is_finite() || denominator.abs() < 1.0e-6 {
        return Err(format!(
            "{note}: requested plane is parallel to the member axis; off-axis body construction is unsupported"
        ));
    }
    let start = generated
        .nodes
        .get(&member.start)
        .ok_or_else(|| format!("preparation target {} has no start node", member.id))?;
    let end = generated
        .nodes
        .get(&member.end)
        .ok_or_else(|| format!("preparation target {} has no end node", member.id))?;
    let length = (dot3(sub3(end.position_m, start.position_m), sub3(end.position_m, start.position_m))).sqrt();
    let center_station = dot3(normal_world, sub3(point_world, start.position_m)) / denominator;
    let allowance_m = overrun_mm * 0.001;
    if !length.is_finite()
        || !center_station.is_finite()
        || center_station < -allowance_m - COORDINATE_TOLERANCE_M
        || center_station > length + allowance_m + COORDINATE_TOLERANCE_M
    {
        return Err(format!(
            "{note}: centerline cut falls outside the generated blank and its explicit allowance"
        ));
    }
    let point_local = point_to_local_mm(frame, point_world);
    let normal_local = direction_to_local(frame, normal_world);
    if point_local.iter().chain(normal_local.iter()).any(|value| !value.is_finite()) {
        return Err(format!("{note}: local plane binding is non-finite"));
    }
    Ok(MemberPreparation {
        target: target.clone(),
        plane: PlaneRecipe {
            frame: JointFrameBinding {
                anchor: frame_anchor.clone(),
            },
            point_mm: point_local,
            normal: normal_local,
        },
        clearance_mm: 0.0,
        overrun_mm,
        provenance: synthetic_provenance(note),
    })
}

fn plate_prism_from_world(
    generated: &GeneratedBuilding,
    anchor: &MemberEndRef,
    origin_world: [f64; 3],
    axes_world: [[f64; 3]; 3],
    polygon_mm: Vec<[f64; 2]>,
    thickness_mm: f64,
    material_id: structural_configurator::SemanticId,
    provenance: Provenance,
) -> Result<PlatePrism, String> {
    validate_world_axes(axes_world)?;
    let frame = member_frame(generated, anchor)?;
    let axes_local = axes_world.map(|axis| direction_to_local(frame, axis));
    Ok(PlatePrism {
        frame: JointFrameBinding {
            anchor: anchor.clone(),
        },
        axes_local,
        origin_mm: point_to_local_mm(frame, origin_world),
        polygon_mm,
        thickness_mm,
        material_id,
        provenance,
    })
}

fn point_to_local_mm(frame: MemberFrame, point_world: [f64; 3]) -> [f64; 3] {
    let delta = sub3(point_world, frame.origin);
    [
        dot3(delta, frame.u) * 1000.0,
        dot3(delta, frame.v) * 1000.0,
        dot3(delta, frame.e) * 1000.0,
    ]
}

fn direction_to_local(frame: MemberFrame, direction_world: [f64; 3]) -> [f64; 3] {
    [
        dot3(direction_world, frame.u),
        dot3(direction_world, frame.v),
        dot3(direction_world, frame.e),
    ]
}

fn validate_world_axes(axes: [[f64; 3]; 3]) -> Result<(), String> {
    if axes.iter().flatten().any(|value| !value.is_finite())
        || axes
            .iter()
            .any(|axis| (dot3(*axis, *axis) - 1.0).abs() > FACE_ALIGNMENT_TOLERANCE)
        || dot3(axes[0], axes[1]).abs() > FACE_ALIGNMENT_TOLERANCE
        || dot3(axes[0], axes[2]).abs() > FACE_ALIGNMENT_TOLERANCE
        || dot3(axes[1], axes[2]).abs() > FACE_ALIGNMENT_TOLERANCE
        || dot3(cross3(axes[0], axes[1]), axes[2]) < 1.0 - FACE_ALIGNMENT_TOLERANCE
    {
        return Err("template plate axes are not a right-handed orthonormal world frame".into());
    }
    Ok(())
}

fn contact(member: &ConnectedMemberRef, component: &ComponentKey) -> DeclaredContact {
    DeclaredContact {
        from: ContactEndpoint::Member {
            member: member.clone(),
        },
        to: ContactEndpoint::Component {
            key: component.clone(),
        },
    }
}

fn synthetic_provenance(note: &str) -> Provenance {
    Provenance::Synthetic { note: note.into() }
}

fn rectangle(half_u_mm: f64, half_v_mm: f64) -> Vec<[f64; 2]> {
    vec![
        [-half_u_mm, -half_v_mm],
        [half_u_mm, -half_v_mm],
        [half_u_mm, half_v_mm],
        [-half_u_mm, half_v_mm],
    ]
}

fn node_for_end<'a>(
    generated: &'a GeneratedBuilding,
    anchor: &MemberEndRef,
) -> Result<&'a GeneratedNode, String> {
    let member = generated
        .members
        .get(&anchor.member.member_id)
        .ok_or_else(|| format!("joint endpoint member {} is absent", anchor.member.member_id))?;
    let node_id = match anchor.end {
        MemberEnd::Start => &member.start,
        MemberEnd::End => &member.end,
    };
    generated
        .nodes
        .get(node_id)
        .ok_or_else(|| format!("joint endpoint node {node_id} is absent"))
}

fn member_frame(
    generated: &GeneratedBuilding,
    anchor: &MemberEndRef,
) -> Result<MemberFrame, String> {
    let member = generated
        .members
        .get(&anchor.member.member_id)
        .ok_or_else(|| format!("joint anchor member {} is absent", anchor.member.member_id))?;
    let start = generated
        .nodes
        .get(&member.start)
        .ok_or_else(|| format!("joint anchor {} has no start node", member.id))?;
    let end = generated
        .nodes
        .get(&member.end)
        .ok_or_else(|| format!("joint anchor {} has no end node", member.id))?;
    let e = normalize3(sub3(end.position_m, start.position_m))
        .ok_or_else(|| format!("joint anchor {} has a degenerate axis", member.id))?;
    let reference = member.local_y_reference;
    let projected = sub3(reference, scale3(e, dot3(reference, e)));
    let v = normalize3(projected)
        .ok_or_else(|| format!("joint anchor {} has a degenerate local-Y reference", member.id))?;
    let u = normalize3(cross3(v, e))
        .ok_or_else(|| format!("joint anchor {} has a degenerate frame", member.id))?;
    let origin = match anchor.end {
        MemberEnd::Start => start.position_m,
        MemberEnd::End => end.position_m,
    };
    Ok(MemberFrame { origin, u, v, e })
}

fn ensure_distinct_preparation_ends(
    anchors: [&MemberEndRef; 6],
) -> Result<(), String> {
    let mut distinct = BTreeSet::<MemberEndRef>::new();
    for anchor in anchors {
        if !distinct.insert((*anchor).clone()) {
            return Err(format!(
                "template preparations would conflict at {} {:?}",
                anchor.member.member_id, anchor.end
            ));
        }
    }
    Ok(())
}

fn span_3d(axes: SiteAxes) -> [f64; 3] {
    [axes.span[0], axes.span[1], 0.0]
}

fn transverse_3d(axes: SiteAxes) -> [f64; 3] {
    [axes.transverse[0], axes.transverse[1], 0.0]
}

fn scalar_sign(value: f64, label: &str) -> Result<f64, String> {
    if !value.is_finite() || value.abs() <= COORDINATE_TOLERANCE_M {
        return Err(format!("{label}: source direction is ambiguous"));
    }
    Ok(if value < 0.0 { -1.0 } else { 1.0 })
}

/// Support of the I-section's affine intersection with a transverse plane.
/// Each transverse offset r reaches the plane at r' = r-e*(n.r)/(n.e).
/// The outer flange corners attain the extrema of this linear functional;
/// only an authoring envelope is computed here, never a physical mesh.
fn cut_profile_half(
    profile: &structural_configurator::ProfileVisual,
    frame: MemberFrame,
    plane_normal: [f64; 3],
    world_axis: [f64; 3],
) -> Result<f64, String> {
    let denominator = dot3(plane_normal, frame.e);
    if !denominator.is_finite() || denominator.abs() < 1.0e-6 {
        return Err("KM05 cut-envelope plane is parallel to the brace axis".into());
    }
    let intersect = |axis| sub3(axis, scale3(frame.e, dot3(plane_normal, axis) / denominator));
    let half = profile.width_m * 0.5 * dot3(intersect(frame.u), world_axis).abs()
        + profile.depth_m * 0.5 * dot3(intersect(frame.v), world_axis).abs();
    if !half.is_finite() {
        return Err("KM05 affine cut envelope is non-finite".into());
    }
    Ok(half)
}

fn aligned_sign(direction: [f64; 3], axis: [f64; 3], label: &str) -> Result<f64, String> {
    let sign = dot3(direction, axis);
    if !sign.is_finite() || sign.abs() < 1.0 - FACE_ALIGNMENT_TOLERANCE {
        return Err(format!(
            "{label}: current member frame is not aligned with the configured outer-face direction"
        ));
    }
    Ok(if sign < 0.0 { -1.0 } else { 1.0 })
}

fn project_xy(position: [f64; 3], direction: [f64; 2]) -> f64 {
    position[0] * direction[0] + position[1] * direction[1]
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= COORDINATE_TOLERANCE_M
}

fn normalize2(v: [f64; 2]) -> Option<[f64; 2]> {
    let length = (v[0] * v[0] + v[1] * v[1]).sqrt();
    (length.is_finite() && length > 1.0e-12).then_some([v[0] / length, v[1] / length])
}

fn normalize3(v: [f64; 3]) -> Option<[f64; 3]> {
    let length = dot3(v, v).sqrt();
    (length.is_finite() && length > 1.0e-12).then_some(scale3(v, 1.0 / length))
}

fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale3(v: [f64; 3], scale: f64) -> [f64; 3] {
    [v[0] * scale, v[1] * scale, v[2] * scale]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_revit_core::{Command, Document, JointGeometryOptions, StructuralConfiguratorCommand};
    use cad_command_core::{CommandBatch, COMMAND_BATCH_VERSION, apply_batches, document_fingerprint};
    use km_joint_core::JointCommand;
    use structural_configurator::{
        PhysicalProfileAdmission, PhysicalProfileAdmissionScope,
        PhysicalProfileDimensionSource, PhysicalProfileShape, ProfileVisual,
        Provenance, RoofHeightUpdate,
    };

    fn admitted_source_document() -> Document {
        let mut commands = ai_revit_core::geo_foundation_demo_commands().unwrap();
        for command in &mut commands {
            if let Command::StructuralConfigurator(
                StructuralConfiguratorCommand::UpdateBuildingAndRegenerate { building, .. },
            ) = command
            {
                for profile in &mut building.profiles {
                    let visual = ProfileVisual {
                        width_m: 0.2,
                        depth_m: 0.3,
                        web_thickness_m: 0.012,
                        flange_thickness_m: 0.02,
                    };
                    profile.visualization = Some(visual.clone());
                    profile.physical_admission = Some(PhysicalProfileAdmission {
                        shape: PhysicalProfileShape::IdealizedIWithoutFillets,
                        dimension_source: PhysicalProfileDimensionSource::ExistingVisualization,
                        dimensions_fingerprint:
                            structural_configurator::physical_profile_dimensions_fingerprint(
                                &visual,
                            ),
                        provenance: profile.provenance.clone(),
                        scope: PhysicalProfileAdmissionScope::GeometryOnly,
                    });
                }
            }
        }
        let original = Document::new("synthetic KM template test source").unwrap();
        let batch = CommandBatch {
            version: COMMAND_BATCH_VERSION,
            command_id: "synthetic-km-template-test-source".into(),
            expected_revision: original.revision(),
            expected_fingerprint: None,
            commands,
        };
        apply_batches(&original, &[batch], false).unwrap().document
    }

    fn update_a_eave(document: &Document, height_above_base_m: f64) -> Document {
        let current = document
            .structural_configurator()
            .current()
            .expect("current configured source");
        let base_z = current
            .building
            .sections
            .iter()
            .find(|section| section.id.as_str() == SECTION_A_ID)
            .unwrap()
            .roof
            .base_abs_m;
        let mut building = current.building.clone();
        structural_configurator::set_section_eave(
            &mut building,
            SECTION_A_ID,
            base_z + height_above_base_m,
            RoofHeightUpdate::PreserveRise,
        )
        .unwrap();
        let command = Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                building,
                foundation_groups: current.foundation_groups.values().cloned().collect(),
            },
        );
        let batch = CommandBatch {
            version: COMMAND_BATCH_VERSION,
            command_id: "synthetic-km-template-test-eave-update".into(),
            expected_revision: document.revision(),
            expected_fingerprint: Some(document_fingerprint(document).unwrap()),
            commands: vec![command],
        };
        apply_batches(document, &[batch], true).unwrap().document
    }

    fn core_stage_templates(document: &Document, definitions: &[JointDefinition]) -> Document {
        let mut staged = document.clone();
        for (index, definition) in definitions.iter().enumerate() {
            let joint = JointCommand::Generate {
                definition: definition.clone(),
            };
            let preview = staged
                .preview_joint_command(
                    &joint,
                    staged.revision(),
                    &JointGeometryOptions::default(),
                )
                .unwrap();
            assert!(!preview.snapshot.components.is_empty());
            let command_id = format!("synthetic-km-template-step-{}", index + 1);
            let batch = CommandBatch {
                version: COMMAND_BATCH_VERSION,
                command_id,
                expected_revision: staged.revision(),
                expected_fingerprint: Some(document_fingerprint(&staged).unwrap()),
                commands: vec![Command::Joints {
                    command: joint,
                    preview_binding: preview.binding,
                }],
            };
            let run = apply_batches(&staged, &[batch], true).unwrap();
            assert_eq!(run.records.len(), 1);
            assert!(!run.records[0].receipt.replayed);
            staged = run.document;
        }
        staged
    }

    fn plane_point_world(
        generated: &GeneratedBuilding,
        preparation: &MemberPreparation,
    ) -> [f64; 3] {
        let frame = member_frame(generated, &preparation.plane.frame.anchor).unwrap();
        add3(
            frame.origin,
            add3(
                scale3(frame.u, preparation.plane.point_mm[0] * 0.001),
                add3(
                    scale3(frame.v, preparation.plane.point_mm[1] * 0.001),
                    scale3(frame.e, preparation.plane.point_mm[2] * 0.001),
                ),
            ),
        )
    }

    fn plate_origin_world(generated: &GeneratedBuilding, prism: &PlatePrism) -> [f64; 3] {
        let frame = member_frame(generated, &prism.frame.anchor).unwrap();
        add3(
            frame.origin,
            add3(
                scale3(frame.u, prism.origin_mm[0] * 0.001),
                add3(
                    scale3(frame.v, prism.origin_mm[1] * 0.001),
                    scale3(frame.e, prism.origin_mm[2] * 0.001),
                ),
            ),
        )
    }

    fn template_prism(definition: &JointDefinition) -> &PlatePrism {
        let key = match definition.family {
            JointFamily::Km05 => "km05_gusset",
            JointFamily::Km07 => "km07_eave_plate",
            JointFamily::Km08 => "km08_ridge_plate",
            _ => panic!("restricted template family expected"),
        };
        component_prism(definition, key)
    }

    fn component_prism<'a>(definition: &'a JointDefinition, key: &str) -> &'a PlatePrism {
        match &definition.parameters.components[&ComponentKey::new(key).unwrap()] {
            JointComponentDefinition::Plate { prism }
            | JointComponentDefinition::Gusset { prism } => prism,
            JointComponentDefinition::Unsupported { .. } => {
                panic!("restricted template does not emit unsupported geometry")
            }
        }
    }

    fn direction_world(frame: MemberFrame, local: [f64; 3]) -> [f64; 3] {
        add3(
            scale3(frame.u, local[0]),
            add3(scale3(frame.v, local[1]), scale3(frame.e, local[2])),
        )
    }

    fn assert_actual_caps_follow_saved_plate_faces(document: &Document) {
        let generated = &document.structural_configurator().current().unwrap().generated;
        let snapshot = document.joint_geometry_snapshot(&JointGeometryOptions::default()).unwrap();
        for joint in document.joints().state().joints.values() {
            let definition = &joint.definition;
            for preparation in &definition.preparations {
                assert_eq!(preparation.plane.frame, template_prism(definition).frame);
                let role = generated.members[&preparation.target.member.member_id].role;
                if role == MemberRole::Column {
                    continue;
                }
                let prism = if role == MemberRole::Purlin {
                    component_prism(definition, "km08_purlin_end_plate")
                } else {
                    template_prism(definition)
                };
                let plate_frame = member_frame(generated, &prism.frame.anchor).unwrap();
                let axes = prism.axes_local.map(|axis| direction_world(plate_frame, axis));
                let origin = plate_origin_world(generated, prism);
                assert_eq!(preparation.plane.frame, prism.frame);
                let point = plane_point_world(generated, preparation);
                let normal = normalize3(direction_world(plate_frame, preparation.plane.normal)).unwrap();
                assert!(dot3(normal, axes[2]).abs() > 1.0 - 1.0e-9);
                let face_coordinate = dot3(sub3(point, origin), axes[2]);
                let thickness = prism.thickness_mm * 0.001;
                assert!(face_coordinate.abs() < 1.0e-8 || (face_coordinate - thickness).abs() < 1.0e-8);
                match definition.family {
                    JointFamily::Km05 => {
                        assert!((point[1] - 5.84).abs() < 1.0e-8);
                        assert!(normal[1].abs() > 1.0 - 1.0e-9);
                    }
                    JointFamily::Km07 => assert!((point[0] - 0.11).abs() < 1.0e-8),
                    JointFamily::Km08 => {
                        if role == MemberRole::Purlin {
                            assert_eq!(preparation.target.end, MemberEnd::Start);
                            assert!((point[1] - 0.21).abs() < 1.0e-8);
                            assert!(normal[1].abs() > 1.0 - 1.0e-9);
                        } else {
                            assert!((point[0] - 2.99).abs() < 1.0e-8 || (point[0] - 3.01).abs() < 1.0e-8);
                        }
                    }
                    _ => panic!("only the three restricted template families are expected"),
                }
                let body = &snapshot.prepared_members.iter()
                    .find(|prepared| prepared.member == preparation.target.member)
                    .expect("committed preparation has an actual body").body;
                let cap = body.vertices_m.iter()
                    .filter(|vertex| dot3(normal, sub3(**vertex, point)).abs() < 1.0e-8)
                    .collect::<Vec<_>>();
                assert!(cap.len() >= 4, "actual cap vertices must exist on the common plate face");
                let cap_triangle_count = body.triangles.iter().filter(|triangle| triangle.iter().all(|index| {
                    dot3(normal, sub3(body.vertices_m[*index as usize], point)).abs() < 1.0e-8
                })).count();
                assert!(cap_triangle_count >= 2, "observed vertices must form an actual triangulated cap");
                for vertex in cap {
                    let relative = sub3(*vertex, origin);
                    let local = [dot3(relative, axes[0]) * 1000.0, dot3(relative, axes[1]) * 1000.0];
                    assert!((dot3(relative, axes[2]) - face_coordinate).abs() < 1.0e-8);
                    // The templates author convex plate polygons; check every
                    // actual cap vertex against every oriented edge halfspace.
                    for i in 0..prism.polygon_mm.len() {
                        let a = prism.polygon_mm[i];
                        let b = prism.polygon_mm[(i + 1) % prism.polygon_mm.len()];
                        let side = (b[0] - a[0]) * (local[1] - a[1])
                            - (b[1] - a[1]) * (local[0] - a[0]);
                        assert!(side >= -1.0e-4, "actual {:?} cap vertex {local:?} lies outside saved plate", definition.family);
                    }
                }
            }
        }
        assert_km08_endplate_candidate(document);
    }

    fn measured_volume(body: &km_joint_core::PhysicalBody) -> f64 {
        let origin = body.vertices_m[0];
        body.triangles.iter().map(|triangle| {
            let [a, b, c] = triangle.map(|index| sub3(body.vertices_m[index as usize], origin));
            dot3(a, cross3(b, c)) / 6.0
        }).sum()
    }

    fn assert_km08_endplate_candidate(document: &Document) {
        let generated = &document.structural_configurator().current().unwrap().generated;
        let snapshot = document.joint_geometry_snapshot(&JointGeometryOptions::default()).unwrap();
        assert_eq!(snapshot.prepared_members.len(), 7);
        assert_eq!(snapshot.components.len(), 4);
        let joint = document.joints().state().joints.values()
            .find(|joint| joint.definition.family == JointFamily::Km08).unwrap();
        let end_key = ComponentKey::new("km08_purlin_end_plate").unwrap();
        let ridge_key = ComponentKey::new("km08_ridge_plate").unwrap();
        let end_id = km_joint_core::JointComponentId::new(joint.id, end_key.clone());
        let ridge_id = km_joint_core::JointComponentId::new(joint.id, ridge_key.clone());
        let end = &snapshot.components[&end_id];
        let ridge = &snapshot.components[&ridge_id];
        let prep = joint.definition.preparations.iter().find(|prep| {
            generated.members[&prep.target.member.member_id].role == MemberRole::Purlin
        }).unwrap();
        let purlin = &generated.members[&prep.target.member.member_id];
        assert_eq!(purlin.start, node_for_end(generated, &prep.plane.frame.anchor).unwrap().id);
        assert!((purlin.length_m - 6.0).abs() < 1.0e-9);
        let body = &snapshot.prepared_members.iter().find(|prepared| prepared.member == prep.target.member).unwrap().body;
        let ridge_z = node_for_end(generated, &prep.target).unwrap().position_m[2];
        assert!((end.bounds_m.min[0] - 2.90).abs() < 1.0e-8);
        assert!((end.bounds_m.max[0] - 3.10).abs() < 1.0e-8);
        assert!((end.bounds_m.min[1] - 0.20).abs() < 1.0e-8);
        assert!((end.bounds_m.max[1] - 0.21).abs() < 1.0e-8);
        assert!((end.bounds_m.min[2] - (ridge_z - 0.15)).abs() < 1.0e-8);
        assert!((end.bounds_m.max[2] - (ridge_z + 0.15)).abs() < 1.0e-8);
        assert!((measured_volume(end) - 0.0006).abs() < 1.0e-10);
        assert!((measured_volume(body) - 0.0643848).abs() < 1.0e-10);
        // Actual separated halfspaces prove that these two new declared pairs
        // have no common interior. Their common boundary remains measurable.
        assert!((ridge.bounds_m.max[1] - end.bounds_m.min[1]).abs() < 1.0e-8);
        assert!((end.bounds_m.max[1] - body.bounds_m.min[1]).abs() < 1.0e-8);
        assert!(ridge.vertices_m.iter().all(|p| p[1] <= 0.20 + 1.0e-8));
        assert!(end.vertices_m.iter().all(|p| p[1] >= 0.20 - 1.0e-8 && p[1] <= 0.21 + 1.0e-8));
        assert!(body.vertices_m.iter().all(|p| p[1] >= 0.21 - 1.0e-8));
        let overlap_x = ridge.bounds_m.max[0].min(end.bounds_m.max[0]) - ridge.bounds_m.min[0].max(end.bounds_m.min[0]);
        let overlap_z = ridge.bounds_m.max[2].min(end.bounds_m.max[2]) - ridge.bounds_m.min[2].max(end.bounds_m.min[2]);
        assert!((overlap_x * overlap_z - 0.006).abs() < 1.0e-10);
        let cap_area: f64 = body.triangles.iter().filter_map(|triangle| {
            let points = triangle.map(|index| body.vertices_m[index as usize]);
            if !points.iter().all(|p| (p[1] - 0.21).abs() < 1.0e-8) { return None; }
            let normal = cross3(sub3(points[1], points[0]), sub3(points[2], points[0]));
            Some(dot3(normal, normal).sqrt() * 0.5)
        }).sum();
        assert!((cap_area - 0.01112).abs() < 1.0e-10);
        assert!(joint.definition.contacts.iter().any(|contact| {
            matches!((&contact.from, &contact.to),
                (ContactEndpoint::Component { key: from }, ContactEndpoint::Component { key: to })
                    if from == &end_key && to == &ridge_key)
        }));
    }

    #[test]
    fn affine_cut_envelope_handles_inclination_rotation_and_reversed_axis() {
        let profile = ProfileVisual {
            width_m: 0.2, depth_m: 0.3, web_thickness_m: 0.012,
            flange_thickness_m: 0.02,
        };
        for height in [7.0_f64, 8.0_f64] {
            for angle in [0.0_f64, 0.73_f64] {
                let (sin, cos) = angle.sin_cos();
                let rotate = |p: [f64; 3]| [cos * p[0] - sin * p[1], sin * p[0] + cos * p[1], p[2]];
                let e = normalize3([0.0, 6.0, height]).unwrap();
                let v = normalize3([0.0, -height, 6.0]).unwrap();
                for sign in [-1.0, 1.0] {
                    let frame = MemberFrame {
                        origin: [0.0; 3], u: rotate(scale3(cross3(v, e), sign)),
                        v: rotate(v), e: rotate(scale3(e, sign)),
                    };
                    let normal = rotate([0.0, 1.0, 0.0]);
                    let half = cut_profile_half(&profile, frame, normal, [0.0, 0.0, 1.0]).unwrap();
                    let expected = 0.15 * (36.0 + height * height).sqrt() / 6.0;
                    assert!((half - expected).abs() < 1.0e-12);
                    assert!((cut_profile_half(&profile, frame, normal, rotate([1.0, 0.0, 0.0])).unwrap() - 0.1).abs() < 1.0e-12);
                }
            }
        }
    }

    #[test]
    fn committed_joint_ids_and_actual_caps_follow_support_faces_after_saved_height_edit() {
        let document = admitted_source_document();
        let definitions = template_definitions(&document).unwrap();
        let stored = core_stage_templates(&document, &definitions);
        // Inspect saved authority, not a newly authored set for the new roof.
        let reopened = Document::from_json_str(&stored.to_json_string().unwrap()).unwrap();
        let old_joints = reopened.joints().state().joints.clone();
        let old_generated = reopened.structural_configurator().current().unwrap().generated.clone();
        assert_eq!(old_joints.len(), 3);
        assert_actual_caps_follow_saved_plate_faces(&reopened);
        let updated = update_a_eave(&reopened, 8.0);
        let reopened_updated = Document::from_json_str(&updated.to_json_string().unwrap()).unwrap();
        assert_eq!(reopened_updated.joints().state().joints, old_joints,
            "height update retains the same joint IDs, anchors and authored parameters");
        assert_actual_caps_follow_saved_plate_faces(&reopened_updated);
        let new_generated = &reopened_updated.structural_configurator().current().unwrap().generated;
        for joint in old_joints.values() {
            for member in &joint.definition.members {
                let old = &old_generated.members[&member.member_id];
                let new = &new_generated.members[&member.member_id];
                assert_eq!(old.start, new.start);
                assert_eq!(old.end, new.end);
                assert_eq!(old.end_releases, new.end_releases);
            }
        }
    }

    fn assert_template_set_compiles(document: &Document) {
        let definitions = template_definitions(document).unwrap();
        assert_eq!(definitions.len(), 3);
        assert_eq!(definitions[0].family, JointFamily::Km05);
        assert_eq!(definitions[1].family, JointFamily::Km07);
        assert_eq!(definitions[2].family, JointFamily::Km08);

        let source_building_id = &document
            .structural_configurator()
            .current()
            .unwrap()
            .building
            .id;
        for definition in &definitions {
            for member in &definition.members {
                assert_eq!(&member.building_id, source_building_id);
            }
            for preparation in &definition.preparations {
                assert_eq!(
                    &preparation.target.member.building_id,
                    source_building_id
                );
                assert_eq!(
                    &preparation.plane.frame.anchor.member.building_id,
                    source_building_id
                );
            }
            for component in definition.parameters.components.values() {
                match component {
                    JointComponentDefinition::Plate { prism }
                    | JointComponentDefinition::Gusset { prism } => {
                        assert_eq!(
                            &prism.frame.anchor.member.building_id,
                            source_building_id
                        );
                    }
                    JointComponentDefinition::Unsupported { .. } => {}
                }
            }
            for contact in &definition.contacts {
                for endpoint in [&contact.from, &contact.to] {
                    if let ContactEndpoint::Member { member } = endpoint {
                        assert_eq!(&member.building_id, source_building_id);
                    }
                }
            }
        }

        assert_eq!(template_prism(&definitions[0]).thickness_mm, 10.0);
        assert_eq!(template_prism(&definitions[1]).thickness_mm, 10.0);

        let mut prepared_ends = BTreeSet::new();
        for definition in &definitions {
            for preparation in &definition.preparations {
                assert!(prepared_ends.insert(preparation.target.clone()));
            }
        }
        let ridge = &definitions[2];
        assert_eq!(ridge.preparations.len(), 3);
        assert_eq!(ridge.parameters.components.len(), 2);
        assert_eq!(ridge.contacts.len(), 4);
        assert_eq!(ridge.preparations.iter().filter(|prep| prep.overrun_mm == 70.0).count(), 2);
        assert_eq!(ridge.preparations.iter().filter(|prep| prep.overrun_mm == 0.0).count(), 1);
        let JointComponentDefinition::Plate { prism: ridge_plate } =
            &ridge.parameters.components[&ComponentKey::new("km08_ridge_plate").unwrap()]
        else {
            panic!("KM08 template uses the existing plate primitive");
        };
        assert_eq!(ridge_plate.thickness_mm, 20.0);

        let generated = &document
            .structural_configurator()
            .current()
            .unwrap()
            .generated;
        let km05_brace_cut = definitions[0]
            .preparations
            .iter()
            .find(|prep| {
                generated.members[&prep.target.member.member_id].role == MemberRole::Brace
            })
            .unwrap();
        let km05_site = node_for_end(generated, &km05_brace_cut.target).unwrap();
        let km05_cut_world = plane_point_world(generated, km05_brace_cut);
        assert!((km05_cut_world[1] - (km05_site.position_m[1] - 0.16)).abs() < 1.0e-6);

        let km07_rafter_cut = definitions[1]
            .preparations
            .iter()
            .find(|prep| {
                generated.members[&prep.target.member.member_id].role == MemberRole::Rafter
            })
            .unwrap();
        let km07_site = node_for_end(generated, &km07_rafter_cut.target).unwrap();
        let km07_cut_world = plane_point_world(generated, km07_rafter_cut);
        assert!((km07_cut_world[0] - (km07_site.position_m[0] + 0.11)).abs() < 1.0e-6);

        let ridge_left_cut = plane_point_world(generated, &ridge.preparations[0]);
        let ridge_right_cut = plane_point_world(generated, &ridge.preparations[1]);
        let ridge_site = node_for_end(generated, &ridge.preparations[0].target).unwrap();
        assert!((ridge_left_cut[0] - (ridge_site.position_m[0] - 0.01)).abs() < 1.0e-6);
        assert!((ridge_right_cut[0] - (ridge_site.position_m[0] + 0.01)).abs() < 1.0e-6);
        assert!((plate_origin_world(generated, ridge_plate)[0] - (ridge_site.position_m[0] - 0.01)).abs() < 1.0e-6);

        let staged = core_stage_templates(document, &definitions);
        assert_eq!(staged.joints().state().joints.len(), 3);
        assert_actual_caps_follow_saved_plate_faces(&staged);
    }

    #[test]
    fn source_bound_templates_compile_at_the_configured_base_and_after_a_height_update() {
        let document = admitted_source_document();
        let current = document.structural_configurator().current().unwrap();
        let a = current
            .building
            .sections
            .iter()
            .find(|section| section.id.as_str() == SECTION_A_ID)
            .unwrap();
        assert!((a.roof.base_abs_m - 99.8).abs() < COORDINATE_TOLERANCE_M);
        assert_template_set_compiles(&document);

        let updated = update_a_eave(&document, 8.0);
        let updated_a = updated
            .structural_configurator()
            .current()
            .unwrap()
            .building
            .sections
            .iter()
            .find(|section| section.id.as_str() == SECTION_A_ID)
            .unwrap()
            .clone();
        assert!((updated_a.roof.eave_abs_m - 107.8).abs() < COORDINATE_TOLERANCE_M);
        assert_template_set_compiles(&updated);
    }
}
