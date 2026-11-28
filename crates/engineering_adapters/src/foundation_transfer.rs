//! Transfer declared support-on-structure actions to one foundation base.
//!
//! Core must first bind the original result to its model/target and preserve
//! the exact support IDs, positions, six components and reaction order during
//! extraction. It also owns source namespaces, the expected support roster,
//! document currentness and final validation of the unchanged RigidMatInput.
//! This bridge checks representation/conventions, not those external claims.

use crate::AdapterError;
use engineering_contracts::actions::{ActionSide, FoundationId, SupportAction};
use engineering_contracts::coordinates::{CoordinateFrame, FrameId, ReferencePoint3};
use engineering_contracts::validation::ContractError;
use foundation_core::{LocatedStructuralReaction, PressureLoad, load_from_structural_reactions};

/// Explicit declaration of the legacy Structural global right-handed Z-up frame.
/// This name does not authenticate the caller's coordinates or source.
pub const LEGACY_GLOBAL_FRAME_ID: &str = "ai-revit:global-rh-z-up";

const IDENTITY_AXES: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// Declare the supported legacy frame without inventing physical provenance.
/// Use the same complete frame (including caller provenance) for all points.
pub fn legacy_global_frame(provenance: impl Into<String>) -> Result<CoordinateFrame, AdapterError> {
    let id = FrameId::try_new(LEGACY_GLOBAL_FRAME_ID)?;
    Ok(CoordinateFrame::try_new(
        id.clone(),
        id,
        [0.0; 3],
        IDENTITY_AXES,
        provenance,
    )?)
}

/// A borrowed action with its exact legacy component/source ID.
///
/// Construction checks the supported representation; it cannot compare this
/// action with the upstream StructuralReaction. Core must check that round-trip
/// against its bound result, including floating-point bits and physical IDs.
#[derive(Clone, Copy, Debug)]
pub struct FoundationReactionView<'a> {
    action: &'a SupportAction,
    legacy_source_id: &'a str,
}

impl<'a> FoundationReactionView<'a> {
    pub fn try_new(
        action: &'a SupportAction,
        legacy_source_id: &'a str,
    ) -> Result<Self, AdapterError> {
        if action.source().key() != legacy_source_id {
            return Err(AdapterError::InvalidInput(
                "legacy source ID differs from the declared load source key",
            ));
        }
        if action.side() != ActionSide::SupportOnStructure {
            return Err(AdapterError::InvalidInput(
                "foundation transfer requires support-on-structure actions",
            ));
        }
        if action.interface().foundation().is_none() {
            return Err(AdapterError::InvalidInput(
                "foundation transfer requires a declared foundation target",
            ));
        }
        validate_legacy_frame(action.frame())?;
        if action.application_point().frame() != action.frame()
            || action.moment_reference().frame() != action.frame()
        {
            return Err(ContractError::FrameMismatch.into());
        }
        if action.application_point() != action.moment_reference() {
            return Err(AdapterError::InvalidInput(
                "legacy reaction free moment must be referenced at its support point",
            ));
        }
        let finite = action
            .application_point()
            .coordinates_m()
            .into_iter()
            .chain(action.moment_reference().coordinates_m())
            .chain(action.force().components_kn())
            .chain(action.moment().components_knm())
            .all(f64::is_finite);
        if !finite {
            return Err(ContractError::NonFinite("support reaction").into());
        }
        Ok(Self {
            action,
            legacy_source_id,
        })
    }

    pub fn action(&self) -> &'a SupportAction {
        self.action
    }

    pub fn legacy_source_id(&self) -> &'a str {
        self.legacy_source_id
    }
}

/// Retained legacy load and lossless typed actions at their original points.
///
/// Success establishes only representation/convention consistency. It is not
/// a proof of a complete support roster, target authenticity, source binding,
/// currentness, numeric readiness, solver execution or engineering acceptance.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundationReactionTransfer {
    pressure_load: PressureLoad,
    support_actions: Vec<SupportAction>,
    external_actions: Vec<SupportAction>,
    base_reference: ReferencePoint3,
}

impl FoundationReactionTransfer {
    pub fn pressure_load(&self) -> &PressureLoad {
        &self.pressure_load
    }

    pub fn support_actions(&self) -> &[SupportAction] {
        &self.support_actions
    }

    pub fn external_actions(&self) -> &[SupportAction] {
        &self.external_actions
    }

    pub fn base_reference(&self) -> &ReferencePoint3 {
        &self.base_reference
    }

    pub fn into_pressure_load(self) -> PressureLoad {
        self.pressure_load
    }
}

/// Reverse all six components, retaining their original support reference, and
/// pass the original relative locations to the existing Foundation kernel.
///
/// No generic moment translation is performed here: the existing kernel owns
/// `M + r x F`, operation grouping, input order, totals and numerical errors.
/// Empty reaction lists and nonfinite relative differences likewise reach that
/// kernel unchanged. This function adds no self-weight and launches no solver.
pub fn transfer_foundation_reactions(
    reactions: &[FoundationReactionView<'_>],
    target_foundation: &FoundationId,
    base_reference: &ReferencePoint3,
) -> Result<FoundationReactionTransfer, AdapterError> {
    validate_legacy_frame(base_reference.frame())?;
    if !base_reference
        .coordinates_m()
        .into_iter()
        .all(f64::is_finite)
    {
        return Err(ContractError::NonFinite("foundation base reference").into());
    }
    let mut support_actions = Vec::with_capacity(reactions.len());
    let mut external_actions = Vec::with_capacity(reactions.len());
    let mut located = Vec::with_capacity(reactions.len());
    let base = base_reference.coordinates_m();
    for reaction in reactions {
        let action = reaction.action();
        if action.interface().foundation() != Some(target_foundation) {
            return Err(AdapterError::InvalidInput(
                "action foundation target differs from the requested foundation",
            ));
        }
        if action.frame() != base_reference.frame() {
            return Err(ContractError::FrameMismatch.into());
        }
        let external = action.opposite_side()?;
        let point = external.application_point().coordinates_m();
        located.push(LocatedStructuralReaction {
            source_id: reaction.legacy_source_id().to_owned(),
            // Deliberately preserve the legacy subtraction and its error owner.
            location_m: std::array::from_fn(|axis| point[axis] - base[axis]),
            external_force_kn: external.force().components_kn(),
            external_free_moment_knm: external.moment().components_knm(),
        });
        support_actions.push(action.clone());
        external_actions.push(external);
    }
    let pressure_load = load_from_structural_reactions(located)?;
    Ok(FoundationReactionTransfer {
        pressure_load,
        support_actions,
        external_actions,
        base_reference: base_reference.clone(),
    })
}

fn validate_legacy_frame(frame: &CoordinateFrame) -> Result<(), AdapterError> {
    if frame.id().get() != LEGACY_GLOBAL_FRAME_ID
        || frame.anchor().get() != LEGACY_GLOBAL_FRAME_ID
        || frame.origin_m() != Some([0.0; 3])
        || frame.axes() != IDENTITY_AXES
    {
        return Err(ContractError::InvalidFrame.into());
    }
    Ok(())
}
