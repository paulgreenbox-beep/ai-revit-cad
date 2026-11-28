use crate::*;
use structural_configurator::{
    ConfiguratorError, FixtureKind, GridSpacing, InterfaceLoadPathStatus, SemanticId,
};

fn sparse_grid(building: &mut structural_configurator::BuildingConfig) {
    for section in &mut building.sections {
        section.grid.column_stations = GridSpacing::Uniform { pitch_m: 100.0 };
        section.grid.frame_stations = GridSpacing::Uniform { pitch_m: 100.0 };
        section.grid.purlin_pitch_m = 100.0;
        section.grid.wall_girt_pitch_m = 100.0;
    }
}

fn configured_document(
    building: structural_configurator::BuildingConfig,
    command_id: &str,
) -> Document {
    let mut document = Document::new("Implicit interface readiness fixture").unwrap();
    let command = Command::StructuralConfigurator(
        StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
            building,
            foundation_groups: Vec::new(),
        },
    );
    let transaction = document
        .begin_transaction(command_id, document.revision())
        .with(command);
    document.commit(transaction).unwrap();
    document
}

fn touching_with_isolated_section() -> (
    structural_configurator::BuildingConfig,
    SemanticId,
    SemanticId,
    SemanticId,
) {
    let mut building = structural_configurator::fixture(FixtureKind::IndependentJoint);
    let section_a = building.sections[0].id.clone();
    let section_b = building.sections[1].id.clone();
    building.interfaces.clear();
    building.allow_disconnected_analysis = true;
    sparse_grid(&mut building);

    let mut isolated = building.sections[0].clone();
    let section_c = SemanticId::new("C").unwrap();
    isolated.id = section_c.clone();
    for (index, corner) in isolated.corners.iter_mut().enumerate() {
        corner.id = SemanticId::new(format!("c{index}")).unwrap();
        corner.xy_m[0] += 20.0;
    }
    building.sections.push(isolated);
    (building, section_a, section_b, section_c)
}

fn assert_adapter_interface_error<T>(
    result: Result<T, ConfiguratorError>,
    interface_id: &SemanticId,
) where
    T: std::fmt::Debug,
{
    match result {
        Err(ConfiguratorError::InterfaceLoadPathNotVerified { interface_ids }) => {
            assert_eq!(interface_ids, vec![interface_id.to_string()]);
        }
        other => panic!("expected the exact unverified interface error, got {other:?}"),
    }
}

#[test]
fn implicit_touching_interface_blocks_only_affected_readiness_scopes() {
    let (building, section_a, section_b, section_c) = touching_with_isolated_section();
    let expected_id = SemanticId::new(format!(
        "building/{}/interface/implicit/{section_a}/{section_b}",
        building.id
    ))
    .unwrap();
    let document = configured_document(building, "implicit-touching");
    let source = document.structural_configurator().current().unwrap();
    source.validate().unwrap();
    assert!(source.building.allow_disconnected_analysis);
    assert!(source.generated.nodes.len() < structural_core::MAX_NODES);
    assert!(source.generated.members.len() < structural_core::MAX_MEMBERS);

    assert_eq!(source.generated.interfaces.len(), 1);
    let implicit = &source.generated.interfaces[0];
    assert_eq!(implicit.id, expected_id);
    assert_eq!(implicit.section_a, section_a);
    assert_eq!(implicit.section_b, section_b);
    assert_eq!(
        implicit.status,
        InterfaceLoadPathStatus::InterfaceLoadPathNotVerified
    );
    let blocked = ConfiguratorAnalysisReadiness::InterfaceLoadPathNotVerified {
        interface_ids: vec![expected_id.clone()],
    };

    for seed in [&section_a, &section_b] {
        let request = ConfiguratorAnalysisRequest::ConnectedComponent {
            seed_section_id: seed.clone(),
        };
        assert_eq!(
            configured_analysis_readiness(source, &request).unwrap(),
            blocked
        );
        let scope = structural_configurator::ConnectedAnalysisScope {
            section_ids: BTreeSet::from([seed.clone()]),
        };
        assert_adapter_interface_error(
            structural_configurator::to_structural_model_for_scope(&source.generated, &scope),
            &expected_id,
        );
    }

    assert_eq!(
        configured_analysis_readiness(
            source,
            &ConfiguratorAnalysisRequest::WholeBuilding
        )
        .unwrap(),
        blocked
    );
    assert_adapter_interface_error(
        structural_configurator::to_structural_model(&source.generated),
        &expected_id,
    );

    match configured_analysis_readiness(
        source,
        &ConfiguratorAnalysisRequest::ConnectedComponent {
            seed_section_id: section_c.clone(),
        },
    )
    .unwrap()
    {
        ConfiguratorAnalysisReadiness::Ready {
            scope,
            nodes,
            members,
        } => {
            assert_eq!(scope.section_ids, BTreeSet::from([section_c.clone()]));
            assert!(nodes > 0 && nodes < structural_core::MAX_NODES);
            assert!(members > 0 && members < structural_core::MAX_MEMBERS);
        }
        other => panic!("isolated section should remain ready, got {other:?}"),
    }
    let isolated_scope = structural_configurator::ConnectedAnalysisScope {
        section_ids: BTreeSet::from([section_c]),
    };
    assert!(structural_configurator::to_structural_model_for_scope(
        &source.generated,
        &isolated_scope
    )
    .is_ok());

    let mut forged = source.clone();
    forged.generated.interfaces[0].status = InterfaceLoadPathStatus::IndependentWithJoint;
    assert!(forged.validate().is_err());
}

#[test]
fn explicit_interface_readiness_remains_typed_and_deduplicated() {
    let mut independent = structural_configurator::fixture(FixtureKind::IndependentJoint);
    sparse_grid(&mut independent);
    let independent_document = configured_document(independent, "explicit-independent-joint");
    let source = independent_document
        .structural_configurator()
        .current()
        .unwrap();
    source.validate().unwrap();
    assert!(matches!(
        configured_analysis_readiness(source, &ConfiguratorAnalysisRequest::WholeBuilding)
            .unwrap(),
        ConfiguratorAnalysisReadiness::Ready { .. }
    ));
    assert!(structural_configurator::to_structural_model(&source.generated).is_ok());

    let mut geometry_only = structural_configurator::fixture(FixtureKind::GeometryOnly);
    sparse_grid(&mut geometry_only);
    let authored_id = geometry_only.interfaces[0].id.clone();
    let geometry_document = configured_document(geometry_only, "explicit-geometry-contact");
    let source = geometry_document
        .structural_configurator()
        .current()
        .unwrap();
    source.validate().unwrap();
    let expected = ConfiguratorAnalysisReadiness::InterfaceLoadPathNotVerified {
        interface_ids: vec![authored_id.clone()],
    };
    assert_eq!(
        configured_analysis_readiness(source, &ConfiguratorAnalysisRequest::WholeBuilding)
            .unwrap(),
        expected
    );
    assert_adapter_interface_error(
        structural_configurator::to_structural_model(&source.generated),
        &authored_id,
    );
}
