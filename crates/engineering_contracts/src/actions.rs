//! Six-component actions, with separate application and moment-reference points.
//!
//! These operations require the same explicitly declared right-handed frame;
//! they do not transform between coordinate systems or integrate legacy DTOs.

use crate::coordinates::{CoordinateFrame, ReferencePoint3};
use crate::source_identity::LoadSourceIdentity;
use crate::units::{ForceKn, MomentKnm};
use crate::validation::{ContractError, checked_text};

/// A validated identity for one declared foundation, distinct from a group name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FoundationId(String);

impl FoundationId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(value.into(), "foundation identity")?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Preserve an existing positive canonical decimal foundation identity.
    ///
    /// This explicit compatibility constructor retains the entire legacy text;
    /// it does not parse an integer, truncate, hash or rename it. The generic
    /// `try_new` text limit is unchanged. The caller still owns transport and
    /// document payload bounds, and this declaration does not prove ownership.
    pub fn try_legacy_positive_decimal(value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        if value.is_empty() || value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(ContractError::InvalidOwnership(
                "legacy foundation identity must be a positive canonical decimal string",
            ));
        }
        Ok(Self(value))
    }
}

/// An explicitly identified interface. Its declaration is not physical proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterfaceIdentity {
    structure: String,
    support: String,
    foundation: Option<FoundationId>,
}

impl InterfaceIdentity {
    /// All three names must refer to the same declared physical interface.
    pub fn try_new(
        structure: impl Into<String>,
        support: impl Into<String>,
        foundation: impl Into<String>,
    ) -> Result<Self, ContractError> {
        Ok(Self {
            structure: checked_text(structure.into(), "structure identity")?,
            support: checked_text(support.into(), "support identity")?,
            foundation: Some(FoundationId::try_new(foundation)?),
        })
    }

    /// Preserve a support reaction whose foundation has not been identified.
    pub fn try_unbound(
        structure: impl Into<String>,
        support: impl Into<String>,
    ) -> Result<Self, ContractError> {
        Ok(Self {
            structure: checked_text(structure.into(), "structure identity")?,
            support: checked_text(support.into(), "support identity")?,
            foundation: None,
        })
    }

    /// Bind a previously checked typed foundation without reinterpreting its
    /// identity text through the generic constructor. In particular this keeps
    /// a full legacy canonical decimal identity across an immutable adapter.
    pub fn try_with_foundation_id(
        structure: impl Into<String>,
        support: impl Into<String>,
        foundation: FoundationId,
    ) -> Result<Self, ContractError> {
        Ok(Self {
            structure: checked_text(structure.into(), "structure identity")?,
            support: checked_text(support.into(), "support identity")?,
            foundation: Some(foundation),
        })
    }

    pub fn structure(&self) -> &str {
        &self.structure
    }
    pub fn support(&self) -> &str {
        &self.support
    }
    pub fn foundation(&self) -> Option<&FoundationId> {
        self.foundation.as_ref()
    }
}

#[cfg(test)]
mod legacy_foundation_identity_tests {
    use super::*;

    #[test]
    fn explicit_decimal_compatibility_preserves_full_id_and_generic_limit() {
        let raw = "1".repeat(1025);
        assert!(FoundationId::try_new(raw.clone()).is_err());
        let id = FoundationId::try_legacy_positive_decimal(raw.clone()).unwrap();
        assert_eq!(id.as_str(), raw);
        let interface =
            InterfaceIdentity::try_with_foundation_id("structure", "support", id).unwrap();
        assert_eq!(interface.foundation().unwrap().as_str(), raw);
        assert!(FoundationId::try_new("F-1").is_ok());
        assert!(FoundationId::try_new("1".repeat(1024)).is_ok());
    }

    #[test]
    fn legacy_decimal_compatibility_rejects_noncanonical_identity_text() {
        for invalid in ["", "0", "00", "01", "-1", "+1", " 1", "1 ", "1a", "١"] {
            assert!(
                FoundationId::try_legacy_positive_decimal(invalid).is_err(),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn long_legacy_identity_survives_opposite_action_without_substitution() {
        use crate::coordinates::FrameId;
        let raw = "9".repeat(4096);
        let id = FoundationId::try_legacy_positive_decimal(raw.clone()).unwrap();
        let frame_id = FrameId::try_new("legacy-identity-test").unwrap();
        let frame = CoordinateFrame::try_new(
            frame_id.clone(),
            frame_id,
            [0.0; 3],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "Explicit synthetic frame; no physical acceptance",
        )
        .unwrap();
        let point = ReferencePoint3::try_from_m(frame.clone(), [0.0; 3]).unwrap();
        let action = SupportAction::try_new(
            InterfaceIdentity::try_with_foundation_id("structure", "support", id).unwrap(),
            ActionSide::SupportOnStructure,
            frame,
            point.clone(),
            point,
            Force3::try_from_kn([1.0, 2.0, 3.0]).unwrap(),
            Moment3::try_from_knm([4.0, 5.0, 6.0]).unwrap(),
            LoadSourceIdentity::try_new("test", "support").unwrap(),
        )
        .unwrap();
        let opposite = action.opposite_side().unwrap();
        assert_eq!(opposite.interface().foundation().unwrap().as_str(), raw);
        assert_eq!(opposite.opposite_side().unwrap(), action);
    }
}

/// Opposite actions at one explicitly declared support/foundation interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionSide {
    SupportOnStructure,
    StructureOnFoundation,
}

impl ActionSide {
    fn opposite(self) -> Self {
        match self {
            Self::SupportOnStructure => Self::StructureOnFoundation,
            Self::StructureOnFoundation => Self::SupportOnStructure,
        }
    }
}

/// Three force components in kN; units are not interchangeable with moments.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Force3([ForceKn; 3]);

impl Force3 {
    pub fn try_new(values: [ForceKn; 3]) -> Result<Self, ContractError> {
        for value in &values {
            if !value.get().is_finite() {
                return Err(ContractError::NonFinite("force"));
            }
        }
        Ok(Self(values))
    }

    pub fn try_from_kn(values: [f64; 3]) -> Result<Self, ContractError> {
        Self::try_new([
            ForceKn::try_new(values[0])?,
            ForceKn::try_new(values[1])?,
            ForceKn::try_new(values[2])?,
        ])
    }

    pub fn components_kn(&self) -> [f64; 3] {
        [self.0[0].get(), self.0[1].get(), self.0[2].get()]
    }
}

/// Three moment components in kN m, about an explicit reference point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment3([MomentKnm; 3]);

impl Moment3 {
    pub fn try_new(values: [MomentKnm; 3]) -> Result<Self, ContractError> {
        for value in &values {
            if !value.get().is_finite() {
                return Err(ContractError::NonFinite("moment"));
            }
        }
        Ok(Self(values))
    }

    pub fn try_from_knm(values: [f64; 3]) -> Result<Self, ContractError> {
        Self::try_new([
            MomentKnm::try_new(values[0])?,
            MomentKnm::try_new(values[1])?,
            MomentKnm::try_new(values[2])?,
        ])
    }

    pub fn components_knm(&self) -> [f64; 3] {
        [self.0[0].get(), self.0[1].get(), self.0[2].get()]
    }
}

/// One declared physical action. A constructor checks representation, not provenance.
#[derive(Clone, Debug, PartialEq)]
pub struct SupportAction {
    interface: InterfaceIdentity,
    side: ActionSide,
    frame: CoordinateFrame,
    application_point: ReferencePoint3,
    moment_reference: ReferencePoint3,
    force: Force3,
    moment: Moment3,
    source: LoadSourceIdentity,
}

impl SupportAction {
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        interface: InterfaceIdentity,
        side: ActionSide,
        frame: CoordinateFrame,
        application_point: ReferencePoint3,
        moment_reference: ReferencePoint3,
        force: Force3,
        moment: Moment3,
        source: LoadSourceIdentity,
    ) -> Result<Self, ContractError> {
        if side == ActionSide::StructureOnFoundation && interface.foundation().is_none() {
            return Err(ContractError::InvalidOwnership(
                "StructureOnFoundation requires a declared foundation identity",
            ));
        }
        if application_point.frame() != &frame || moment_reference.frame() != &frame {
            return Err(ContractError::FrameMismatch);
        }
        Ok(Self {
            interface,
            side,
            frame,
            application_point,
            moment_reference,
            force,
            moment,
            source,
        })
    }

    pub fn interface(&self) -> &InterfaceIdentity {
        &self.interface
    }
    pub fn side(&self) -> ActionSide {
        self.side
    }
    pub fn frame(&self) -> &CoordinateFrame {
        &self.frame
    }
    pub fn application_point(&self) -> &ReferencePoint3 {
        &self.application_point
    }
    pub fn moment_reference(&self) -> &ReferencePoint3 {
        &self.moment_reference
    }
    pub fn force(&self) -> Force3 {
        self.force
    }
    pub fn moment(&self) -> Moment3 {
        self.moment
    }
    pub fn source(&self) -> &LoadSourceIdentity {
        &self.source
    }

    /// Reverse all six components at the same declared interface and points.
    /// The caller is responsible for substantiating the interface declaration.
    pub fn opposite_side(&self) -> Result<Self, ContractError> {
        let f = self.force.components_kn();
        let m = self.moment.components_knm();
        Self::try_new(
            self.interface.clone(),
            self.side.opposite(),
            self.frame.clone(),
            self.application_point.clone(),
            self.moment_reference.clone(),
            Force3::try_from_kn([-f[0], -f[1], -f[2]])?,
            Moment3::try_from_knm([-m[0], -m[1], -m[2]])?,
            self.source.clone(),
        )
    }

    /// Re-express the moment about `new_reference` without moving its application.
    /// In the same RH frame, r = old_reference - new_reference and M' = M + r × F.
    pub fn translate_to(&self, new_reference: ReferencePoint3) -> Result<Self, ContractError> {
        if new_reference.frame() != &self.frame {
            return Err(ContractError::FrameMismatch);
        }
        let old = self.moment_reference.coordinates_m();
        let new = new_reference.coordinates_m();
        let mut r = [0.0; 3];
        for i in 0..3 {
            r[i] = checked(old[i] - new[i], "reference difference")?;
        }
        let f = self.force.components_kn();
        let m = self.moment.components_knm();
        let cross = [
            checked(
                checked(r[1] * f[2], "cross product")? - checked(r[2] * f[1], "cross product")?,
                "cross product",
            )?,
            checked(
                checked(r[2] * f[0], "cross product")? - checked(r[0] * f[2], "cross product")?,
                "cross product",
            )?,
            checked(
                checked(r[0] * f[1], "cross product")? - checked(r[1] * f[0], "cross product")?,
                "cross product",
            )?,
        ];
        let translated = [
            checked(m[0] + cross[0], "translated moment")?,
            checked(m[1] + cross[1], "translated moment")?,
            checked(m[2] + cross[2], "translated moment")?,
        ];
        Self::try_new(
            self.interface.clone(),
            self.side,
            self.frame.clone(),
            self.application_point.clone(),
            new_reference,
            self.force,
            Moment3::try_from_knm(translated)?,
            self.source.clone(),
        )
    }
}

fn checked(value: f64, context: &'static str) -> Result<f64, ContractError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(ContractError::Overflow(context))
    }
}

/// An aggregate may have no single physical application point.
#[derive(Clone, Debug, PartialEq)]
pub enum ApplicationPoint {
    Known(ReferencePoint3),
    Unknown,
    NotApplicable,
}

/// A declared resultant with an explicit point status; it is not a replacement
/// for the original actions or their ownership/provenance ledger.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultantAction {
    side: ActionSide,
    target_foundation: Option<FoundationId>,
    frame: CoordinateFrame,
    application_point: ApplicationPoint,
    moment_reference: ReferencePoint3,
    force: Force3,
    moment: Moment3,
    sources: Vec<LoadSourceIdentity>,
}

impl ResultantAction {
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        side: ActionSide,
        target_foundation: Option<FoundationId>,
        frame: CoordinateFrame,
        application_point: ApplicationPoint,
        moment_reference: ReferencePoint3,
        force: Force3,
        moment: Moment3,
        sources: Vec<LoadSourceIdentity>,
    ) -> Result<Self, ContractError> {
        if side == ActionSide::StructureOnFoundation && target_foundation.is_none() {
            return Err(ContractError::InvalidOwnership(
                "StructureOnFoundation resultant requires a declared foundation target",
            ));
        }
        if moment_reference.frame() != &frame {
            return Err(ContractError::FrameMismatch);
        }
        if let ApplicationPoint::Known(point) = &application_point {
            if point.frame() != &frame {
                return Err(ContractError::FrameMismatch);
            }
        }
        if sources.is_empty() {
            return Err(ContractError::UnknownCoverage);
        }
        for (index, source) in sources.iter().enumerate() {
            if sources[..index].contains(source) {
                return Err(ContractError::Duplicate("resultant source"));
            }
        }
        Ok(Self {
            side,
            target_foundation,
            frame,
            application_point,
            moment_reference,
            force,
            moment,
            sources,
        })
    }

    pub fn side(&self) -> ActionSide {
        self.side
    }
    pub fn target_foundation(&self) -> Option<&FoundationId> {
        self.target_foundation.as_ref()
    }
    /// Check only the declared target identity; this does not authenticate the
    /// physical interface or determine an unknown application point.
    pub fn require_matching_foundation(
        &self,
        expected: &FoundationId,
    ) -> Result<(), ContractError> {
        match self.target_foundation() {
            Some(actual) if actual == expected => Ok(()),
            _ => Err(ContractError::InvalidOwnership(
                "resultant foundation target is unknown or differs from expected",
            )),
        }
    }
    pub fn frame(&self) -> &CoordinateFrame {
        &self.frame
    }
    pub fn application_point(&self) -> &ApplicationPoint {
        &self.application_point
    }
    pub fn moment_reference(&self) -> &ReferencePoint3 {
        &self.moment_reference
    }
    pub fn force(&self) -> Force3 {
        self.force
    }
    pub fn moment(&self) -> Moment3 {
        self.moment
    }
    pub fn sources(&self) -> &[LoadSourceIdentity] {
        &self.sources
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinates::FrameId;

    fn resultant(
        side: ActionSide,
        target_foundation: Option<FoundationId>,
    ) -> Result<ResultantAction, ContractError> {
        let frame = CoordinateFrame::try_new(
            FrameId::try_new("world").unwrap(),
            FrameId::try_new("anchor").unwrap(),
            [0.0; 3],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "synthetic frame",
        )
        .unwrap();
        ResultantAction::try_new(
            side,
            target_foundation,
            frame.clone(),
            ApplicationPoint::Unknown,
            ReferencePoint3::try_from_m(frame.clone(), [0.0; 3]).unwrap(),
            Force3::try_from_kn([0.0, 0.0, 10.0]).unwrap(),
            Moment3::try_from_knm([0.0; 3]).unwrap(),
            vec![LoadSourceIdentity::try_new("synthetic", "reaction").unwrap()],
        )
    }

    #[test]
    fn foundation_resultant_can_keep_unknown_application_point() {
        let foundation = FoundationId::try_new("F1").unwrap();
        let action =
            resultant(ActionSide::StructureOnFoundation, Some(foundation.clone())).unwrap();
        assert!(matches!(
            action.application_point(),
            ApplicationPoint::Unknown
        ));
        assert_eq!(action.target_foundation(), Some(&foundation));
        assert!(action.require_matching_foundation(&foundation).is_ok());
    }

    #[test]
    fn foundation_resultant_rejects_missing_target() {
        assert!(resultant(ActionSide::StructureOnFoundation, None).is_err());
    }

    #[test]
    fn matching_foundation_rejects_unknown_or_wrong_target() {
        let target = FoundationId::try_new("F1").unwrap();
        let other = FoundationId::try_new("F2").unwrap();
        let bound = resultant(ActionSide::StructureOnFoundation, Some(target.clone())).unwrap();
        assert!(bound.require_matching_foundation(&other).is_err());
        assert!(bound.require_matching_foundation(&target).is_ok());

        let unbound = resultant(ActionSide::SupportOnStructure, None).unwrap();
        assert!(unbound.require_matching_foundation(&target).is_err());
    }
}
