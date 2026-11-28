use engineering_adapters::AdapterError;
use engineering_adapters::foundation_transfer::{
    FoundationReactionView, LEGACY_GLOBAL_FRAME_ID, legacy_global_frame,
    transfer_foundation_reactions,
};
use engineering_contracts::actions::{
    ActionSide, Force3, FoundationId, InterfaceIdentity, Moment3, SupportAction,
};
use engineering_contracts::coordinates::{CoordinateFrame, FrameId, ReferencePoint3};
use engineering_contracts::source_identity::LoadSourceIdentity;
use engineering_contracts::validation::ContractError;
use foundation_core::{FoundationError, LocatedStructuralReaction, PressureLoad};

const IDENTITY_AXES: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn frame(provenance: &str) -> CoordinateFrame {
    legacy_global_frame(provenance).expect("canonical legacy global frame")
}

fn point(frame: &CoordinateFrame, coordinates_m: [f64; 3]) -> ReferencePoint3 {
    ReferencePoint3::try_from_m(frame.clone(), coordinates_m).expect("finite reference point")
}

#[allow(clippy::too_many_arguments)]
fn support_action(
    support_id: &str,
    foundation_id: Option<&str>,
    side: ActionSide,
    frame: CoordinateFrame,
    application_m: [f64; 3],
    moment_reference_m: [f64; 3],
    force_kn: [f64; 3],
    moment_knm: [f64; 3],
) -> SupportAction {
    let interface = match foundation_id {
        Some(foundation_id) => InterfaceIdentity::try_new("structure-1", support_id, foundation_id)
            .expect("valid bound interface"),
        None => InterfaceIdentity::try_unbound("structure-1", support_id)
            .expect("valid unbound interface"),
    };
    let source = LoadSourceIdentity::try_new(
        "legacy-structural-reactions",
        format!("structural-support:{support_id}"),
    )
    .expect("valid source identity");
    SupportAction::try_new(
        interface,
        side,
        frame.clone(),
        point(&frame, application_m),
        point(&frame, moment_reference_m),
        Force3::try_from_kn(force_kn).expect("finite force"),
        Moment3::try_from_knm(moment_knm).expect("finite moment"),
        source,
    )
    .expect("valid support action")
}

fn view<'a>(action: &'a SupportAction) -> FoundationReactionView<'a> {
    FoundationReactionView::try_new(action, action.source().key())
        .expect("valid legacy reaction view")
}

fn target(foundation_id: &str) -> FoundationId {
    FoundationId::try_new(foundation_id).expect("valid contract foundation identity")
}

fn bits3(values: [f64; 3]) -> [u64; 3] {
    values.map(f64::to_bits)
}

fn bits6(values: [f64; 6]) -> [u64; 6] {
    values.map(f64::to_bits)
}

fn pressure_bits(load: &PressureLoad) -> [u64; 6] {
    bits6([
        load.n_kn,
        load.mx_pressure_knm,
        load.my_pressure_knm,
        load.fx_kn,
        load.fy_kn,
        load.mz_knm,
    ])
}

fn assert_component_bits(component: &foundation_core::LoadComponent, expected: [f64; 6]) {
    assert_eq!(
        bits6([
            component.n_kn,
            component.mx_pressure_knm,
            component.my_pressure_knm,
            component.fx_kn,
            component.fy_kn,
            component.mz_knm,
        ]),
        bits6(expected),
    );
}

fn assert_original_bits(
    reaction: &LocatedStructuralReaction,
    location_m: [f64; 3],
    external_force_kn: [f64; 3],
    external_free_moment_knm: [f64; 3],
) {
    assert_eq!(bits3(reaction.location_m), bits3(location_m));
    assert_eq!(bits3(reaction.external_force_kn), bits3(external_force_kn));
    assert_eq!(
        bits3(reaction.external_free_moment_knm),
        bits3(external_free_moment_knm),
    );
}

#[test]
fn legacy_global_frame_is_the_exact_zero_origin_identity_self_anchor() {
    let provenance = "synthetic legacy frame declaration";
    let frame = legacy_global_frame(provenance).expect("canonical frame");

    assert_eq!(frame.id().get(), LEGACY_GLOBAL_FRAME_ID);
    assert_eq!(frame.anchor().get(), LEGACY_GLOBAL_FRAME_ID);
    assert_eq!(frame.origin_m(), Some([0.0; 3]));
    assert_eq!(frame.axes(), IDENTITY_AXES);
    assert_eq!(frame.provenance(), provenance);
    assert!(matches!(
        legacy_global_frame(""),
        Err(AdapterError::Contract(ContractError::EmptyText(_)))
    ));
}

#[test]
fn six_component_transfer_matches_independent_global_frame_oracle_and_is_reversible() {
    // Support-on-structure input: F=[2,-3,10], M=[5,7,-11] at P=[12,25,3].
    // Reverse all six components, then evaluate at C=[10,20,1] using the legacy
    // M+r×F convention: N=10, Mx_pressure=61, My_pressure=9, Fx=-2, Fy=3, Mz=27.
    let frame = frame("fixture-global-frame");
    let action = support_action(
        "S-1",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [12.0, 25.0, 3.0],
        [12.0, 25.0, 3.0],
        [2.0, -3.0, 10.0],
        [5.0, 7.0, -11.0],
    );
    let legacy_id = action.source().key().to_owned();
    let reaction_view = FoundationReactionView::try_new(&action, &legacy_id)
        .expect("valid support-on-structure reaction");
    assert_eq!(reaction_view.action(), &action);
    assert_eq!(reaction_view.legacy_source_id(), legacy_id.as_str());

    let base = point(&frame, [10.0, 20.0, 1.0]);
    let transfer = transfer_foundation_reactions(&[reaction_view], &target("F-1"), &base)
        .expect("one complete reaction transfers");
    let load = transfer.pressure_load();
    assert_eq!(
        pressure_bits(load),
        bits6([10.0, 61.0, 9.0, -2.0, 3.0, 27.0])
    );
    assert_eq!(transfer.support_actions(), &[action.clone()]);
    assert_eq!(transfer.base_reference().coordinates_m(), [10.0, 20.0, 1.0]);

    assert_eq!(transfer.external_actions().len(), 1);
    let external = &transfer.external_actions()[0];
    assert_eq!(external.side(), ActionSide::StructureOnFoundation);
    assert_eq!(external.interface(), action.interface());
    assert_eq!(external.application_point(), action.application_point());
    assert_eq!(external.moment_reference(), action.moment_reference());
    assert_eq!(external.frame(), action.frame());
    assert_eq!(external.force().components_kn(), [-2.0, 3.0, -10.0]);
    assert_eq!(external.moment().components_knm(), [-5.0, -7.0, 11.0]);
    assert_eq!(external.source(), action.source());
    assert_eq!(external.opposite_side().unwrap(), action);

    assert_eq!(load.components.len(), 1);
    assert_eq!(load.components[0].source_id, legacy_id);
    assert_component_bits(&load.components[0], [10.0, 61.0, 9.0, -2.0, 3.0, 27.0]);
    assert_eq!(load.original_structural_reactions.len(), 1);
    let original = &load.original_structural_reactions[0];
    assert_eq!(original.source_id, legacy_id);
    assert_original_bits(
        original,
        [2.0, 5.0, 2.0],
        [-2.0, 3.0, -10.0],
        [-5.0, -7.0, 11.0],
    );

    let legacy = foundation_core::load_from_structural_reactions(vec![LocatedStructuralReaction {
        source_id: legacy_id,
        location_m: [2.0, 5.0, 2.0],
        external_force_kn: [-2.0, 3.0, -10.0],
        external_free_moment_knm: [-5.0, -7.0, 11.0],
    }])
    .unwrap();
    // Includes component kinds/descriptions, journals and their order, in
    // addition to the independent numerical/binary assertions above.
    assert_eq!(load, &legacy);

    let saved = (*load).clone();
    assert_eq!(transfer.into_pressure_load(), saved);
}

#[test]
fn support_view_rejects_wrong_side_unbound_action_reference_and_source_key() {
    let frame = frame("input-validation-frame");
    let side = support_action(
        "S-side",
        Some("F-1"),
        ActionSide::StructureOnFoundation,
        frame.clone(),
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
    );
    assert!(matches!(
        FoundationReactionView::try_new(&side, side.source().key()),
        Err(AdapterError::InvalidInput(_))
    ));

    let unbound = support_action(
        "S-unbound",
        None,
        ActionSide::SupportOnStructure,
        frame.clone(),
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
    );
    assert!(matches!(
        FoundationReactionView::try_new(&unbound, unbound.source().key()),
        Err(AdapterError::InvalidInput(_))
    ));

    let different_reference = support_action(
        "S-reference",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [1.0, 2.0, 3.0],
        [1.0, 2.0, 4.0],
        [0.0; 3],
        [0.0; 3],
    );
    assert!(matches!(
        FoundationReactionView::try_new(&different_reference, different_reference.source().key()),
        Err(AdapterError::InvalidInput(_))
    ));

    let wrong_source = support_action(
        "S-source",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame,
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
    );
    assert!(matches!(
        FoundationReactionView::try_new(&wrong_source, "another-source"),
        Err(AdapterError::InvalidInput(_))
    ));
}

#[test]
fn nonfinite_values_are_rejected_at_typed_contract_construction() {
    assert!(matches!(
        Force3::try_from_kn([f64::NAN, 0.0, 0.0]),
        Err(ContractError::NonFinite("ForceKn"))
    ));
    assert!(matches!(
        Moment3::try_from_knm([0.0, f64::INFINITY, 0.0]),
        Err(ContractError::NonFinite("MomentKnm"))
    ));

    let frame = frame("finite-contract-construction");
    assert!(matches!(
        ReferencePoint3::try_from_m(frame, [0.0, 0.0, f64::NEG_INFINITY]),
        Err(ContractError::NonFinite(_))
    ));
}

#[test]
fn transfer_rejects_target_mismatch_and_noncanonical_frames() {
    let canonical = frame("canonical-source");
    let action = support_action(
        "S-1",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        canonical.clone(),
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
    );
    let reaction_view = view(&action);
    let base = point(&canonical, [0.0; 3]);
    assert!(matches!(
        transfer_foundation_reactions(&[reaction_view], &target("F-2"), &base),
        Err(AdapterError::InvalidInput(_))
    ));

    let wrong_anchor = CoordinateFrame::try_new(
        FrameId::try_new(LEGACY_GLOBAL_FRAME_ID).unwrap(),
        FrameId::try_new("other-anchor").unwrap(),
        [0.0; 3],
        IDENTITY_AXES,
        "unsupported anchor",
    )
    .unwrap();
    let offset_origin = CoordinateFrame::try_new(
        FrameId::try_new("local-offset").unwrap(),
        FrameId::try_new("world").unwrap(),
        [1.0, 0.0, 0.0],
        IDENTITY_AXES,
        "unsupported origin",
    )
    .unwrap();
    let rotated_basis = CoordinateFrame::try_new(
        FrameId::try_new("local-rotated").unwrap(),
        FrameId::try_new("world").unwrap(),
        [0.0; 3],
        [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
        "unsupported basis",
    )
    .unwrap();
    let unknown_origin = CoordinateFrame::try_with_unknown_origin(
        FrameId::try_new("local-unknown-origin").unwrap(),
        FrameId::try_new("world").unwrap(),
        IDENTITY_AXES,
        "unknown origin",
    )
    .unwrap();

    for (support_id, bad_frame) in [
        ("S-anchor", wrong_anchor),
        ("S-origin", offset_origin),
        ("S-basis", rotated_basis),
        ("S-unknown", unknown_origin),
    ] {
        let bad_action = support_action(
            support_id,
            Some("F-1"),
            ActionSide::SupportOnStructure,
            bad_frame,
            [0.0; 3],
            [0.0; 3],
            [0.0; 3],
            [0.0; 3],
        );
        assert!(matches!(
            FoundationReactionView::try_new(&bad_action, bad_action.source().key()),
            Err(AdapterError::Contract(ContractError::InvalidFrame))
        ));
    }
}

#[test]
fn every_action_and_base_must_share_the_full_frame_declaration() {
    let action_frame = frame("frame-provenance-A");
    let base_frame = frame("frame-provenance-B");
    let action = support_action(
        "S-1",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        action_frame,
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
    );
    let reaction_view = view(&action);
    let base = point(&base_frame, [0.0; 3]);

    assert!(matches!(
        transfer_foundation_reactions(&[reaction_view], &target("F-1"), &base),
        Err(AdapterError::Contract(ContractError::FrameMismatch))
    ));
}

#[test]
fn legacy_kernel_errors_are_preserved_for_empty_and_overflowing_inputs() {
    let frame = frame("kernel-error-frame");
    let base = point(&frame, [0.0; 3]);
    assert!(matches!(
        transfer_foundation_reactions(&[], &target("F-1"), &base),
        Err(AdapterError::Foundation(FoundationError::InvalidInput { field, .. }))
            if field == "structural_reactions"
    ));

    // Both points are finite, but their difference overflows. The adapter must
    // preserve the legacy kernel's structural_reaction validation error.
    let overflow_position = support_action(
        "S-lever-overflow",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [0.0, f64::MAX, 0.0],
        [0.0, f64::MAX, 0.0],
        [0.0, 0.0, 1.0],
        [0.0; 3],
    );
    let overflow_view = view(&overflow_position);
    let overflow_base = point(&frame, [0.0, -f64::MAX, 0.0]);
    assert!(matches!(
        transfer_foundation_reactions(&[overflow_view], &target("F-1"), &overflow_base),
        Err(AdapterError::Foundation(FoundationError::InvalidInput { field, .. }))
            if field == "structural_reaction"
    ));

    // Each input remains finite; the legacy ordered total overflows only when
    // the two individually valid reactions are accumulated.
    let first = support_action(
        "S-total-1",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [0.0; 3],
        [0.0; 3],
        [0.0, 0.0, -1.0e308],
        [0.0; 3],
    );
    let second = support_action(
        "S-total-2",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame,
        [0.0; 3],
        [0.0; 3],
        [0.0, 0.0, -1.0e308],
        [0.0; 3],
    );
    let views = [view(&first), view(&second)];
    assert!(matches!(
        transfer_foundation_reactions(&views, &target("F-1"), &base),
        Err(AdapterError::Foundation(FoundationError::NonFinite { stage }))
            if stage == "translated structural reactions"
    ));
}

#[test]
fn signed_zero_and_multireaction_summation_order_match_the_legacy_kernel() {
    let frame = frame("ordered-reactions-frame");
    let base = point(&frame, [0.0; 3]);
    let zero = support_action(
        "S-zero",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
        [0.0; 3],
    );
    let zero_transfer =
        transfer_foundation_reactions(&[view(&zero)], &target("F-1"), &base).unwrap();
    let zero_external = &zero_transfer.external_actions()[0];
    assert_eq!(
        bits3(zero_external.force().components_kn()),
        bits3([-0.0; 3])
    );
    assert_eq!(
        bits3(zero_external.moment().components_knm()),
        bits3([-0.0; 3])
    );
    assert_eq!(
        pressure_bits(zero_transfer.pressure_load()),
        bits6([0.0; 6])
    );
    assert_eq!(zero_transfer.pressure_load().components.len(), 1);
    assert_component_bits(
        &zero_transfer.pressure_load().components[0],
        [0.0, -0.0, 0.0, -0.0, -0.0, 0.0],
    );
    assert_load_original_zero_signs(zero_transfer.pressure_load());

    let first = support_action(
        "S-order-1",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [0.0; 3],
        [0.0; 3],
        [0.0, 0.0, -1.0e16],
        [0.0; 3],
    );
    let middle = support_action(
        "S-order-2",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [0.0; 3],
        [0.0; 3],
        [0.0, 0.0, 1.0],
        [0.0; 3],
    );
    let last = support_action(
        "S-order-3",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame,
        [0.0; 3],
        [0.0; 3],
        [0.0, 0.0, 1.0e16],
        [0.0; 3],
    );

    let ordered = [view(&first), view(&middle), view(&last)];
    let ordered_transfer = transfer_foundation_reactions(&ordered, &target("F-1"), &base).unwrap();
    assert_eq!(
        pressure_bits(ordered_transfer.pressure_load()),
        bits6([0.0; 6])
    );
    assert_eq!(
        ordered_transfer
            .pressure_load()
            .original_structural_reactions
            .iter()
            .map(|reaction| reaction.source_id.as_str())
            .collect::<Vec<_>>(),
        [
            "structural-support:S-order-1",
            "structural-support:S-order-2",
            "structural-support:S-order-3",
        ]
    );

    let reordered = [view(&last), view(&first), view(&middle)];
    let reordered_transfer =
        transfer_foundation_reactions(&reordered, &target("F-1"), &base).unwrap();
    assert_eq!(
        pressure_bits(reordered_transfer.pressure_load()),
        bits6([1.0, 0.0, 0.0, 0.0, 0.0, 0.0])
    );
}

fn assert_load_original_zero_signs(load: &PressureLoad) {
    assert_eq!(
        bits3(load.original_structural_reactions[0].external_force_kn),
        bits3([-0.0; 3])
    );
    assert_eq!(
        bits3(load.original_structural_reactions[0].external_free_moment_knm),
        bits3([-0.0; 3])
    );
    assert_eq!(load.original_structural_reactions[0].location_m, [0.0; 3]);
}

#[test]
fn hg10_preserves_foundation_arithmetic_instead_of_generic_translation() {
    let frame = frame("HG-10 independent cancellation oracle");
    let action = support_action(
        "HG-10",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [0.0, 1.0, -1.0],
        [0.0, 1.0, -1.0],
        [-0.0, -1.0, 1.0e16],
        [-1.0e16, -0.0, -0.0],
    );
    let base = point(&frame, [0.0; 3]);
    let transfer = transfer_foundation_reactions(&[view(&action)], &target("F-1"), &base).unwrap();
    // Already foundation-side r=(0,1,-1), F=(0,1,-1e16), M=(1e16,0,0).
    // Legacy ((1e16 + -1e16) - -1) = 1, then pressure convention negates.
    assert_eq!(
        transfer.pressure_load().mx_pressure_knm.to_bits(),
        (-1.0_f64).to_bits()
    );
    assert_eq!(
        transfer.pressure_load().components[0]
            .mx_pressure_knm
            .to_bits(),
        (-1.0_f64).to_bits()
    );
    // This deliberately shows why the generic regrouped expression is not the
    // numerical producer for this legacy DTO. It is not a new tolerance.
    let generic = transfer.external_actions()[0].translate_to(base).unwrap();
    assert_eq!(
        (-generic.moment().components_knm()[0]).to_bits(),
        (-0.0_f64).to_bits()
    );
    assert_original_bits(
        &transfer.pressure_load().original_structural_reactions[0],
        [0.0, 1.0, -1.0],
        [0.0, 1.0, -1.0e16],
        [1.0e16, 0.0, 0.0],
    );
}

#[test]
fn kernel_input_error_precedes_its_final_total_overflow_check() {
    let frame = frame("legacy kernel refusal priority");
    let base = point(&frame, [-f64::MAX, 0.0, 0.0]);
    let first = support_action(
        "priority-1",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [-f64::MAX, 0.0, 0.0],
        [-f64::MAX, 0.0, 0.0],
        [0.0, 0.0, -1.0e308],
        [0.0; 3],
    );
    let second = support_action(
        "priority-2",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame.clone(),
        [-f64::MAX, 0.0, 0.0],
        [-f64::MAX, 0.0, 0.0],
        [0.0, 0.0, -1.0e308],
        [0.0; 3],
    );
    let bad_lever = support_action(
        "priority-3",
        Some("F-1"),
        ActionSide::SupportOnStructure,
        frame,
        [f64::MAX, 0.0, 0.0],
        [f64::MAX, 0.0, 0.0],
        [0.0; 3],
        [0.0; 3],
    );
    assert!(matches!(
        transfer_foundation_reactions(&[view(&first), view(&second)], &target("F-1"), &base,),
        Err(AdapterError::Foundation(FoundationError::NonFinite { .. }))
    ));
    assert!(matches!(
        transfer_foundation_reactions(
            &[view(&first), view(&second), view(&bad_lever)], &target("F-1"), &base,
        ),
        Err(AdapterError::Foundation(FoundationError::InvalidInput { field, .. }))
            if field == "structural_reaction"
    ));
}
