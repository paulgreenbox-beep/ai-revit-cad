use crate::validation::ContractError;

fn validate_signed_finite(value: f64, field: &'static str) -> Result<f64, ContractError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(ContractError::NonFinite(field))
    }
}

fn validate_nonnegative_finite(value: f64, field: &'static str) -> Result<f64, ContractError> {
    validate_signed_finite(value, field)?;
    if value < 0.0 {
        Err(ContractError::OutOfRange(field))
    } else {
        Ok(value)
    }
}

fn validate_positive_finite(value: f64, field: &'static str) -> Result<f64, ContractError> {
    validate_signed_finite(value, field)?;
    if value <= 0.0 {
        Err(ContractError::OutOfRange(field))
    } else {
        Ok(value)
    }
}

macro_rules! define_signed_unit {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct $name(f64);

        impl $name {
            pub fn try_new(value: f64) -> Result<Self, ContractError> {
                validate_signed_finite(value, stringify!($name)).map(Self)
            }

            pub const fn get(self) -> f64 {
                self.0
            }
        }
    };
}

macro_rules! define_nonnegative_unit {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct $name(f64);

        impl $name {
            pub fn try_new(value: f64) -> Result<Self, ContractError> {
                validate_nonnegative_finite(value, stringify!($name)).map(Self)
            }

            pub const fn get(self) -> f64 {
                self.0
            }
        }
    };
}

define_signed_unit!(LengthM);
define_signed_unit!(DisplacementM);
define_signed_unit!(AngleRad);
define_signed_unit!(ForceKn);
define_signed_unit!(MomentKnm);
define_signed_unit!(PressureKpa);

define_nonnegative_unit!(MassKg);
define_nonnegative_unit!(MassDensityKgPerM3);
define_nonnegative_unit!(WeightDensityKnPerM3);
define_nonnegative_unit!(WinklerModulusKnPerM3);
define_nonnegative_unit!(DiscreteSpringKnPerM);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AccelerationMPerS2(f64);

impl AccelerationMPerS2 {
    pub fn try_new(value: f64) -> Result<Self, ContractError> {
        validate_positive_finite(value, "AccelerationMPerS2").map(Self)
    }

    pub const fn get(self) -> f64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GravitySpecification {
    acceleration: AccelerationMPerS2,
    provenance: String,
}

impl GravitySpecification {
    pub fn try_new(
        acceleration: AccelerationMPerS2,
        provenance: impl Into<String>,
    ) -> Result<Self, ContractError> {
        let provenance = crate::validation::checked_text(provenance.into(), "gravity provenance")?;

        Ok(Self {
            acceleration,
            provenance,
        })
    }

    pub const fn acceleration(&self) -> AccelerationMPerS2 {
        self.acceleration
    }

    pub fn provenance(&self) -> &str {
        &self.provenance
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComputedWeight {
    mass: MassKg,
    gravity: GravitySpecification,
    kn: ForceKn,
}

impl ComputedWeight {
    pub fn from_mass(mass: MassKg, gravity: GravitySpecification) -> Result<Self, ContractError> {
        let newtons = mass.get() * gravity.acceleration().get();
        if !newtons.is_finite() {
            return Err(ContractError::Overflow("mass times gravity"));
        }

        let kn_value = newtons / 1000.0;
        if !kn_value.is_finite() {
            return Err(ContractError::Overflow("computed weight in kN"));
        }

        Ok(Self {
            mass,
            gravity,
            kn: ForceKn::try_new(kn_value)?,
        })
    }

    pub const fn mass(&self) -> MassKg {
        self.mass
    }

    pub fn gravity(&self) -> &GravitySpecification {
        &self.gravity
    }

    pub const fn kn(&self) -> f64 {
        self.kn.get()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComputedWeightDensity {
    mass_density: MassDensityKgPerM3,
    gravity: GravitySpecification,
    kn_per_m3: WeightDensityKnPerM3,
}

impl ComputedWeightDensity {
    pub fn from_mass_density(
        mass_density: MassDensityKgPerM3,
        gravity: GravitySpecification,
    ) -> Result<Self, ContractError> {
        let newtons_per_m3 = mass_density.get() * gravity.acceleration().get();
        if !newtons_per_m3.is_finite() {
            return Err(ContractError::Overflow("mass density times gravity"));
        }

        let kn_per_m3_value = newtons_per_m3 / 1000.0;
        if !kn_per_m3_value.is_finite() {
            return Err(ContractError::Overflow("computed weight density in kN/m^3"));
        }

        Ok(Self {
            mass_density,
            gravity,
            kn_per_m3: WeightDensityKnPerM3::try_new(kn_per_m3_value)?,
        })
    }

    pub const fn mass_density(&self) -> MassDensityKgPerM3 {
        self.mass_density
    }

    pub fn gravity(&self) -> &GravitySpecification {
        &self.gravity
    }

    pub const fn kn_per_m3(&self) -> f64 {
        self.kn_per_m3.get()
    }
}
