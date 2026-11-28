//! Allocation-free ordered payload equality; no hash/sort/tolerance shortcut.
use structural_core::StructuralModel;

fn seq<T>(a: &[T], b: &[T], same: impl Fn(&T, &T) -> bool) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}
fn array<const N: usize>(a: &[f64; N], b: &[f64; N]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
}
fn optional<const N: usize>(a: &Option<[f64; N]>, b: &Option<[f64; N]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => array(a, b),
        _ => false,
    }
}
fn offsets(a: &Option<[[f64; 3]; 2]>, b: &Option<[[f64; 3]; 2]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => array(&a[0], &b[0]) && array(&a[1], &b[1]),
        _ => false,
    }
}

pub(super) fn same_model(a: &StructuralModel, b: &StructuralModel) -> bool {
    a.space == b.space
        && seq(&a.nodes, &b.nodes, |a, b| {
            a.id == b.id && array(&a.position_m, &b.position_m)
        })
        && seq(&a.materials, &b.materials, |a, b| {
            a.id == b.id
                && a.name == b.name
                && array(
                    &[
                        a.elastic_modulus_kn_m2,
                        a.shear_modulus_kn_m2,
                        a.weight_density_kn_m3,
                    ],
                    &[
                        b.elastic_modulus_kn_m2,
                        b.shear_modulus_kn_m2,
                        b.weight_density_kn_m3,
                    ],
                )
        })
        && seq(&a.sections, &b.sections, |a, b| {
            a.id == b.id
                && a.name == b.name
                && array(
                    &[a.area_m2, a.iy_m4, a.iz_m4, a.torsional_constant_m4],
                    &[b.area_m2, b.iy_m4, b.iz_m4, b.torsional_constant_m4],
                )
        })
        && seq(&a.members, &b.members, |a, b| {
            a.id == b.id
                && a.start == b.start
                && a.end == b.end
                && a.material == b.material
                && a.section == b.section
                && a.formulation == b.formulation
                && optional(&a.local_y_reference, &b.local_y_reference)
                && a.end_releases == b.end_releases
                && offsets(&a.rigid_offset_m, &b.rigid_offset_m)
        })
        && seq(&a.supports, &b.supports, |a, b| {
            a.node == b.node && a.restrained == b.restrained
        })
        && seq(&a.load_cases, &b.load_cases, |a, b| {
            a.id == b.id
                && a.name == b.name
                && a.kind == b.kind
                && a.normative_status == b.normative_status
                && a.provenance == b.provenance
                && seq(&a.nodal_loads, &b.nodal_loads, |a, b| {
                    a.node == b.node
                        && a.source_id == b.source_id
                        && array(&a.force_moment, &b.force_moment)
                })
                && seq(&a.uniform_member_loads, &b.uniform_member_loads, |a, b| {
                    a.member == b.member
                        && a.source_id == b.source_id
                        && array(&a.local_force_kn_m, &b.local_force_kn_m)
                })
                && seq(&a.self_weight, &b.self_weight, |a, b| {
                    a.source_id == b.source_id && a.members == b.members
                })
        })
        && seq(&a.combinations, &b.combinations, |a, b| {
            a.id == b.id
                && a.name == b.name
                && a.normative_status == b.normative_status
                && a.provenance == b.provenance
                && seq(&a.terms, &b.terms, |a, b| {
                    a.case == b.case
                        && a.coefficient.to_bits() == b.coefficient.to_bits()
                        && a.provenance == b.provenance
                })
        })
}
