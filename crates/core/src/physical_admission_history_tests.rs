use crate::*;
use structural_configurator::{
    BuildingConfig, FixtureKind, PhysicalProfileAdmission, PhysicalProfileAdmissionScope,
    PhysicalProfileDimensionSource, PhysicalProfileShape, ProfileVisual, Provenance,
    physical_profile_dimensions_fingerprint,
};

fn commit_commands(
    document: &mut Document,
    command_id: &str,
    commands: Vec<Command>,
) -> CommitReceipt {
    let mut transaction = document.begin_transaction(command_id, document.revision());
    for command in commands {
        transaction.push(command);
    }
    document.commit(transaction).unwrap()
}

fn update_building(building: BuildingConfig) -> Command {
    Command::StructuralConfigurator(StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
        building,
        foundation_groups: Vec::new(),
    })
}

fn admitted_building() -> (BuildingConfig, Provenance) {
    let mut building = structural_configurator::fixture(FixtureKind::IndependentJoint);
    let profile = &mut building.profiles[0];
    let source_provenance = profile.provenance.clone();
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
        dimensions_fingerprint: physical_profile_dimensions_fingerprint(&visual),
        provenance: source_provenance.clone(),
        scope: PhysicalProfileAdmissionScope::GeometryOnly,
    });
    (building, source_provenance)
}

fn document_with_legacy_payload(payload_json: String) -> Document {
    let mut document = Document::new("Legacy receipt payload classification").unwrap();
    commit_commands(
        &mut document,
        "legacy-receipt-stub",
        vec![Command::CreateLevel {
            name: "Unrelated receipt".into(),
            elevation_m: 0.0,
            height_m: None,
        }],
    );
    let stored = document.command_receipts.values_mut().next().unwrap();
    stored.payload_json = payload_json;
    stored.recorded_commands = None;
    document
}

#[test]
fn unrelated_bim_property_names_do_not_promote_physical_admission_history() {
    let mut document = Document::new("BIM property names are not structural evidence").unwrap();
    let mut commands: Vec<_> = [
        PropertyDef::new("physical_admission", "Physical admission", PropertyType::Text),
        PropertyDef::new("visualization", "Visualization", PropertyType::Text),
        PropertyDef::new(
            "area_m2",
            "Area",
            PropertyType::Number {
                unit: Unit::SquareMeter,
            },
        ),
    ]
    .into_iter()
    .map(|definition| Command::DefineProperty {
        class_id: BUILTIN_WALL_CLASS_ID.into(),
        definition,
    })
    .collect();
    commands.push(Command::CreateElement {
        name: "Ordinary wall with similarly named properties".into(),
        class_id: BUILTIN_WALL_CLASS_ID.into(),
        kind: ElementKind::Wall(WallSpec {
            start: Point2::new(0.0, 0.0),
            end: Point2::new(2.0, 0.0),
            base_elevation_m: 0.0,
            height_m: 3.0,
            thickness_m: 0.2,
        }),
        properties: BTreeMap::from([
            (
                PropertyId::from("physical_admission"),
                PropertyValue::Text("ordinary project property".into()),
            ),
            (
                PropertyId::from("visualization"),
                PropertyValue::Text("ordinary display note".into()),
            ),
            (
                PropertyId::from("area_m2"),
                PropertyValue::Number {
                    value: 6.0,
                    unit: Unit::SquareMeter,
                },
            ),
        ]),
    });
    let receipt = commit_commands(&mut document, "bim-property-decoys", commands);

    let element = document.element(receipt.created_elements[0]).unwrap();
    for key in ["physical_admission", "visualization", "area_m2"] {
        assert!(element.properties.contains_key(&PropertyId::from(key)));
    }
    assert!(document.structural_configurator().is_empty());
    assert!(!document.has_physical_admission_history());
    assert_eq!(
        document.physical_mass_binding_status(),
        PhysicalMassBindingStatus::AnalyticalFrameOnly
    );
    let native: serde_json::Value =
        serde_json::from_str(&document.to_json_string().unwrap()).unwrap();
    assert_eq!(native["format_version"], 2);
}

#[test]
fn typed_physical_admission_history_survives_undo_redo_removal_and_replay() {
    let mut document = Document::new("Typed physical admission history").unwrap();
    let (building, source_provenance) = admitted_building();
    let admission = building.profiles[0]
        .physical_admission
        .clone()
        .expect("fixture admission");
    assert_eq!(admission.provenance, source_provenance);
    assert_eq!(building.profiles[0].provenance, source_provenance);

    commit_commands(
        &mut document,
        "admit-synthetic-profile",
        vec![update_building(building)],
    );
    assert!(document.has_physical_admission_history());
    assert_eq!(
        document.physical_mass_binding_status(),
        PhysicalMassBindingStatus::NotVerifiedForPhysicalAssembly
    );

    document.undo().unwrap().unwrap();
    assert!(document.structural_configurator().is_empty());
    assert!(document.has_physical_admission_history());
    assert_eq!(
        document.physical_mass_binding_status(),
        PhysicalMassBindingStatus::NotVerifiedForPhysicalAssembly
    );

    document.redo().unwrap().unwrap();
    let restored = &document
        .structural_configurator()
        .current()
        .unwrap()
        .building
        .profiles[0];
    assert_eq!(restored.physical_admission.as_ref(), Some(&admission));
    assert_eq!(restored.provenance, source_provenance);
    assert!(document.has_physical_admission_history());

    let (mut without_admission, foundation_groups) = {
        let current = document.structural_configurator().current().unwrap();
        (
            current.building.clone(),
            current.foundation_groups.values().cloned().collect(),
        )
    };
    without_admission.profiles[0].physical_admission = None;
    commit_commands(
        &mut document,
        "remove-current-admission",
        vec![Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                building: without_admission,
                foundation_groups,
            },
        )],
    );
    let current = &document
        .structural_configurator()
        .current()
        .unwrap()
        .building
        .profiles[0];
    assert!(current.physical_admission.is_none());
    assert_eq!(current.provenance, source_provenance);
    assert!(document.has_physical_admission_history());

    let replayed = document.replay_revision(document.revision()).unwrap();
    let replayed_profile = &replayed
        .structural_configurator()
        .current()
        .unwrap()
        .building
        .profiles[0];
    assert!(replayed_profile.physical_admission.is_none());
    assert_eq!(replayed_profile.provenance, source_provenance);
    assert!(replayed.has_physical_admission_history());
    assert_eq!(
        replayed.physical_mass_binding_status(),
        PhysicalMassBindingStatus::NotVerifiedForPhysicalAssembly
    );
}

#[test]
fn legacy_receipts_require_a_decoded_configurator_tag_and_admission_shape() {
    let (building, _) = admitted_building();
    let payload = serde_json::to_string(&vec![update_building(building)]).unwrap();
    let escaped_tag = payload.replace(
        "\"structural_configurator\"",
        "\"\\u0073tructural_configurator\"",
    );
    assert_ne!(escaped_tag, payload);
    let decoded: Vec<Command> = serde_json::from_str(&escaped_tag).unwrap();
    assert!(matches!(
        decoded.first(),
        Some(Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate { .. }
        ))
    ));
    let admitted = document_with_legacy_payload(escaped_tag);
    assert!(admitted.has_physical_admission_history());
    assert_eq!(
        admitted.physical_mass_binding_status(),
        PhysicalMassBindingStatus::NotVerifiedForPhysicalAssembly
    );

    let mut bim_payload = serde_json::to_value(vec![Command::CreateElement {
        name: "BIM command with metadata markers".into(),
        class_id: BUILTIN_WALL_CLASS_ID.into(),
        kind: ElementKind::Wall(WallSpec {
            start: Point2::new(0.0, 0.0),
            end: Point2::new(2.0, 0.0),
            base_elevation_m: 0.0,
            height_m: 3.0,
            thickness_m: 0.2,
        }),
        properties: BTreeMap::new(),
    }])
    .unwrap();
    bim_payload[0]["create_element"]["metadata"] = serde_json::json!({
        "physical_admission": {"scope": "geometry_only"},
        "visualization": {"width_m": 0.2},
        "area_m2": 6.0,
    });
    let bim_payload = serde_json::to_string(&bim_payload).unwrap();
    let decoded: Vec<Command> = serde_json::from_str(&bim_payload).unwrap();
    assert!(matches!(decoded.first(), Some(Command::CreateElement { .. })));
    let unrelated = document_with_legacy_payload(bim_payload);
    assert!(!unrelated.has_physical_admission_history());
    assert_eq!(
        unrelated.physical_mass_binding_status(),
        PhysicalMassBindingStatus::AnalyticalFrameOnly
    );
}
