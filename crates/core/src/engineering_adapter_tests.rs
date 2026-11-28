//! Root-owned integration parity tests. Legacy remains the active consumer.
use crate::engineering_adapter_bridge::resolve_foundation_input_via_contracts;
use crate::*;

fn six_component_fixture() -> (
    FoundationStructuralInput,
    structural_core::StructuralAnalysisResult,
) {
    let mut input = FoundationStructuralInput::stage1_demo().unwrap();
    input.foundation_reference_point_m = [5.0, 6.0, 1.25];
    input.structural_model.load_cases[1].nodal_loads[0].force_moment =
        [5.0, -4.0, -20.0, 3.0, -2.0, 7.0];
    let result = structural_core::analyze(&input.structural_model, input.analysis_target).unwrap();
    (input, result)
}

fn compare(
    case: &str,
    input: &FoundationStructuralInput,
    result: &structural_core::StructuralAnalysisResult,
) {
    let old = foundation_structural::legacy_resolve_foundation_input(input, result);
    let new = resolve_foundation_input_via_contracts(input, result);
    if let Some(root) = std::env::var_os("AI_REVIT_PHASE2_PARITY_OUTPUT_ROOT") {
        let root = std::path::PathBuf::from(root).canonicalize().unwrap();
        let encode = |result: &Result<Option<foundation_core::RigidMatInput>, CoreError>| {
            match result {
                Ok(value) => serde_json::json!({"status":"Ok", "value":value}),
                Err(CoreError::InvalidDocument(message)) => serde_json::json!({
                    "status":"Err", "code":"InvalidDocument", "message":message,
                    "display":result.as_ref().unwrap_err().to_string(),
                }),
                Err(error) => {
                    serde_json::json!({"status":"Err", "debug":format!("{error:?}"), "display":error.to_string()})
                }
            }
        };
        let old_value = encode(&old);
        let new_value = encode(&new);
        let record = serde_json::json!({
            "case":case, "pid":std::process::id(),
            "source_fingerprint":std::env::var("AI_REVIT_PHASE2_PARITY_SOURCE_FINGERPRINT").unwrap(),
            "input":input, "structural_result":result,
            "foundation_reference_point_f64_bits":input.foundation_reference_point_m.map(f64::to_bits),
            "nonfinite_reproduction":"When JSON represents a nonfinite coordinate as null, reconstruct it from its recorded IEEE754 bits",
            "legacy":old_value, "adapter":new_value,
            "exact_serialized_match":serde_json::to_vec(&old_value).unwrap()==serde_json::to_vec(&new_value).unwrap(),
            "scope":"Core-owned extraction parity; no normative or site acceptance",
        });
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(format!("{case}.json")))
            .unwrap();
        std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(&record).unwrap()).unwrap();
    }
    match (old, new) {
        (Ok(old), Ok(new)) => {
            assert_eq!(old, new);
            // Also retain signed zero and every serialized legacy DTO field.
            assert_eq!(
                serde_json::to_vec(&old).unwrap(),
                serde_json::to_vec(&new).unwrap()
            );
        }
        (Err(old), Err(new)) => assert_eq!(old.to_string(), new.to_string()),
        other => panic!("old/new mismatch: {other:?}"),
    }
}

#[test]
fn phase2_gate21_shadow_matches_all_six_components_and_legacy_dto_bytes() {
    let (input, result) = six_component_fixture();
    let before_input = serde_json::to_vec(&input).unwrap();
    let before_result = serde_json::to_vec(&result).unwrap();
    compare("all-six-offset", &input, &result);
    let transferred = resolve_foundation_input_via_contracts(&input, &result)
        .unwrap()
        .unwrap();
    let load = transferred.load;
    assert!(load.fx_kn != 0.0 && load.fy_kn != 0.0 && load.mz_knm != 0.0);
    assert_eq!(
        load.original_structural_reactions.len(),
        result.reactions.len()
    );
    assert_eq!(serde_json::to_vec(&input).unwrap(), before_input);
    assert_eq!(serde_json::to_vec(&result).unwrap(), before_result);
}

#[test]
fn phase2_gate21_shadow_preserves_none_and_manual_admission() {
    let (mut input, mut result) = six_component_fixture();
    result.input_fingerprint = "deliberately invalid; early branches must not validate".into();
    input.foundation = None;
    compare("none-preserves-admission", &input, &result);
    input.foundation = Some(foundation_core::RigidMatInput::default());
    input.foundation_load_source = FoundationLoadSource::ManualSynthetic;
    compare("manual-preserves-admission", &input, &result);
}

#[test]
fn phase2_gate21_shadow_preserves_binding_refusal_and_immutable_inputs() {
    let (input, result) = six_component_fixture();
    let mut bad_results = Vec::new();
    let mut bad = result.clone();
    bad.reactions.pop();
    bad_results.push(bad);
    let mut bad = result.clone();
    bad.reactions.push(bad.reactions[0].clone());
    bad_results.push(bad);
    let mut bad = result.clone();
    bad.input_fingerprint = "f".repeat(64);
    bad_results.push(bad);
    let mut bad = result.clone();
    bad.reactions[0].position_m[0] += 0.5;
    bad_results.push(bad);
    let before = serde_json::to_vec(&input).unwrap();
    for (index, bad) in bad_results.into_iter().enumerate() {
        assert!(resolve_foundation_input(&input, &bad).is_err());
        compare(&format!("binding-negative-{index}"), &input, &bad);
        assert_eq!(serde_json::to_vec(&input).unwrap(), before);
    }
}

#[test]
fn phase2_gate21_shadow_keeps_existing_self_weight_policy_errors() {
    let (mut input, result) = six_component_fixture();
    input.foundation.as_mut().unwrap().self_weight_policy =
        foundation_core::SelfWeightPolicy::IncludedInComponent {
            source_id: "absent-from-the-transferred-ledger".into(),
        };
    assert!(resolve_foundation_input(&input, &result).is_err());
    compare("missing-self-weight-component", &input, &result);
}

#[test]
fn phase2_gate21_shadow_preserves_long_legacy_foundation_identity() {
    let (mut input, result) = six_component_fixture();
    for length in [1024, 1025, 4096] {
        let raw = "1".repeat(length);
        input.foundation.as_mut().unwrap().foundation_id =
            foundation_core::FoundationId::new(&raw).unwrap();
        compare(&format!("legacy-foundation-id-{length}"), &input, &result);
        let transferred = resolve_foundation_input_via_contracts(&input, &result)
            .unwrap()
            .unwrap();
        assert_eq!(transferred.foundation_id.as_str(), raw);
    }
}

#[test]
fn phase2_gate21_shadow_preserves_nonfinite_reference_refusal_priority() {
    let (mut input, result) = six_component_fixture();
    for (name, value) in [
        ("nan", f64::NAN),
        ("plus-inf", f64::INFINITY),
        ("minus-inf", f64::NEG_INFINITY),
    ] {
        input.foundation_reference_point_m = [value, 6.0, 1.25];
        compare(&format!("nonfinite-reference-{name}"), &input, &result);
        let original = input
            .foundation
            .as_ref()
            .unwrap()
            .self_weight_policy
            .clone();
        input.foundation.as_mut().unwrap().self_weight_policy =
            foundation_core::SelfWeightPolicy::IncludedInComponent {
                source_id: "also-missing-weight-component".into(),
            };
        compare(
            &format!("nonfinite-reference-{name}-and-bad-weight"),
            &input,
            &result,
        );
        input.foundation.as_mut().unwrap().self_weight_policy = original;
    }
    let mut bad_binding = result;
    bad_binding.input_fingerprint = "invalid-binding-must-refuse-before-reference".into();
    compare(
        "bad-binding-before-nonfinite-reference",
        &input,
        &bad_binding,
    );
}

#[test]
fn phase2_gate21_shadow_preserves_all_successful_self_weight_ledgers() {
    let mut input = FoundationStructuralInput::stage1_demo().unwrap();
    let model = &mut input.structural_model;
    let base_node = structural_core::StructuralNodeId::new(1).unwrap();
    let tip_node = structural_core::StructuralNodeId::new(5).unwrap();
    model
        .nodes
        .retain(|n| n.id == base_node || n.id == tip_node);
    model
        .members
        .retain(|m| m.start == base_node && m.end == tip_node);
    model.supports.retain(|s| s.node == base_node);
    model.load_cases.truncate(1);
    model.load_cases[0].self_weight[0].members = model.members.iter().map(|m| m.id).collect();
    model.combinations.clear();
    input.analysis_target = structural_core::AnalysisTarget::Case(model.load_cases[0].id);
    input.foundation_reference_point_m = [0.0; 3];
    input.foundation.as_mut().unwrap().mesh = foundation_core::MeshSpec { nx: 4, ny: 4 };
    let bare_model = input.structural_model.clone();
    for mode in ["include-once", "already-included", "excluded"] {
        input.structural_model = bare_model.clone();
        if mode == "already-included" {
            // A separate analytical unit fixture puts the explicit synthetic
            // raft weight at this one central support. It is not a real house
            // reaction distribution, a climate load or a normative case.
            input.structural_model.load_cases[0]
                .nodal_loads
                .push(structural_core::NodalLoad {
                    node: base_node,
                    force_moment: [0.0, 0.0, -900.0, 0.0, 0.0, 0.0],
                    source_id: "explicit-synthetic-centred-raft-weight-900kn".into(),
                });
        }
        input.foundation.as_mut().unwrap().self_weight_policy = match mode {
            "include-once" => foundation_core::SelfWeightPolicy::IncludeOnce {
                source_id: "one-raft-weight".into(),
            },
            "already-included" => foundation_core::SelfWeightPolicy::IncludedInComponent {
                source_id: "structural-support:1".into(),
            },
            _ => foundation_core::SelfWeightPolicy::ExcludedExplicitly,
        };
        let result =
            structural_core::analyze(&input.structural_model, input.analysis_target).unwrap();
        compare(&format!("self-weight-policy-{mode}"), &input, &result);
        let old = foundation_structural::legacy_resolve_foundation_input(&input, &result)
            .unwrap()
            .unwrap();
        let new = resolve_foundation_input_via_contracts(&input, &result)
            .unwrap()
            .unwrap();
        let old_result = foundation_core::solve(&old).unwrap();
        let new_result = foundation_core::solve(&new).unwrap();
        assert_eq!(
            serde_json::to_vec(&old_result).unwrap(),
            serde_json::to_vec(&new_result).unwrap()
        );
        assert_eq!(old_result.self_weight_ledger.foundation_weight_kn, 900.0);
        assert_eq!(
            old_result.self_weight_ledger.foundation_weight_added_kn,
            if mode == "include-once" { 900.0 } else { 0.0 }
        );
        if let Some(root) = std::env::var_os("AI_REVIT_PHASE2_PARITY_OUTPUT_ROOT") {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(
                    std::path::PathBuf::from(root)
                        .join(format!("self-weight-full-result-{mode}.json")),
                )
                .unwrap();
            let record = serde_json::json!({"case":mode,"legacy":old_result,"adapter":new_result,
                "source_fingerprint":std::env::var("AI_REVIT_PHASE2_PARITY_SOURCE_FINGERPRINT").unwrap(),
                "scope":"Explicit one-column synthetic numerical ledger fixture; no site or normative approval"});
            std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(&record).unwrap())
                .unwrap();
        }
    }
}
