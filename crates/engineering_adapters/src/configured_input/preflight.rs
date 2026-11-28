//! Cheap admission checks for raw configured sources and owned projection DTOs.
//!
//! These checks run before hashing, cloning, or invoking the existing leaf
//! binding. They bound work; they do not validate source semantics or establish
//! numeric completeness.

use super::{NumericInputError, ProjectionCandidate};
use std::io::{self, Write};
use structural_configurator::{
    BuildingConfig, GeneratedBuilding, GridSpacing, RoofKind, SectionConfig, StructuralSystem,
};

pub(super) const MAX_SOURCE_BYTES: usize = 16 << 20;

const MAX_STORED_ITEMS: usize = 100_000;
const MAX_BINDING_ANCHORS: usize = 512;
const MAX_BINDING_MATERIALS_AND_PROFILES: usize = 4_096;

fn resource(field: &'static str, reason: &'static str) -> NumericInputError {
    NumericInputError::Resource { field, reason }
}

fn check_count(field: &'static str, count: usize, limit: usize) -> Result<(), NumericInputError> {
    if count > limit {
        Err(resource(field, "count_limit_exceeded"))
    } else {
        Ok(())
    }
}

fn add_bounded(
    total: &mut usize,
    count: usize,
    field: &'static str,
) -> Result<(), NumericInputError> {
    let Some(next) = total.checked_add(count) else {
        return Err(resource(field, "count_overflow"));
    };
    if next > MAX_STORED_ITEMS {
        return Err(resource(field, "item_budget_exceeded"));
    }
    *total = next;
    Ok(())
}

/// Check raw source lengths before the existing leaf binding clones/hashes it.
pub(super) fn check_source(
    config: &BuildingConfig,
    generated: &GeneratedBuilding,
) -> Result<(), NumericInputError> {
    check_source_collection_counts(config, generated)?;
    check_serialized("source", |writer| {
        serde_json::to_writer(writer, &(config, generated))
    })?;
    check_source_nested_counts(config)
}

/// Bound all candidate collections before comparing, cloning, or fingerprinting.
pub(super) fn check_candidate(candidate: &ProjectionCandidate) -> Result<(), NumericInputError> {
    let model = &candidate.model;
    check_count(
        "candidate.scope.section_ids",
        candidate.scope.section_ids.len(),
        64,
    )?;
    check_count(
        "candidate.dense_ids.nodes",
        candidate.dense_ids.nodes.len(),
        MAX_STORED_ITEMS,
    )?;
    check_count(
        "candidate.dense_ids.members",
        candidate.dense_ids.members.len(),
        MAX_STORED_ITEMS,
    )?;
    check_count(
        "candidate.dense_ids.materials",
        candidate.dense_ids.materials.len(),
        MAX_STORED_ITEMS,
    )?;
    check_count(
        "candidate.dense_ids.profiles",
        candidate.dense_ids.profiles.len(),
        MAX_STORED_ITEMS,
    )?;

    check_count(
        "candidate.model.nodes",
        model.nodes.len(),
        structural_core::MAX_NODES,
    )?;
    check_count(
        "candidate.model.members",
        model.members.len(),
        structural_core::MAX_MEMBERS,
    )?;
    check_count(
        "candidate.model.materials",
        model.materials.len(),
        structural_core::MAX_MEMBERS,
    )?;
    check_count(
        "candidate.model.sections",
        model.sections.len(),
        structural_core::MAX_MEMBERS,
    )?;
    check_count(
        "candidate.model.supports",
        model.supports.len(),
        structural_core::MAX_NODES,
    )?;
    check_count(
        "candidate.model.load_cases",
        model.load_cases.len(),
        structural_core::MAX_LOAD_CASES,
    )?;
    check_count(
        "candidate.model.combinations",
        model.combinations.len(),
        structural_core::MAX_COMBINATIONS,
    )?;

    for case in &model.load_cases {
        check_count(
            "candidate.model.load_cases.nodal_loads",
            case.nodal_loads.len(),
            structural_core::MAX_NODES * 6,
        )?;
        check_count(
            "candidate.model.load_cases.uniform_member_loads",
            case.uniform_member_loads.len(),
            structural_core::MAX_MEMBERS * 4,
        )?;
        check_count(
            "candidate.model.load_cases.self_weight",
            case.self_weight.len(),
            structural_core::MAX_MEMBERS,
        )?;
        for source in &case.self_weight {
            check_count(
                "candidate.model.load_cases.self_weight.members",
                source.members.len(),
                structural_core::MAX_MEMBERS,
            )?;
        }
    }
    for combination in &model.combinations {
        check_count(
            "candidate.model.combinations.terms",
            combination.terms.len(),
            structural_core::MAX_LOAD_CASES,
        )?;
    }

    check_serialized("candidate", |writer| {
        serde_json::to_writer(
            writer,
            &(
                &candidate.model,
                &candidate.scope,
                &candidate.dense_ids,
                &candidate.target,
            ),
        )
    })
}

fn check_source_collection_counts(
    config: &BuildingConfig,
    generated: &GeneratedBuilding,
) -> Result<(), NumericInputError> {
    // Core's persisted DTO admission caps, excluding the Core-owned groups.
    check_count("config.sections", config.sections.len(), 64)?;
    check_count("generated.outlines", generated.outlines.len(), 64)?;
    check_count(
        "generated.generation_limits",
        generated.generation_limits.len(),
        64,
    )?;
    check_count("config.interfaces", config.interfaces.len(), 256)?;
    check_count("generated.interfaces", generated.interfaces.len(), 256)?;

    // Existing leaf binding caps (binding.rs::preflight).
    check_count(
        "config.materials",
        config.materials.len(),
        MAX_BINDING_MATERIALS_AND_PROFILES,
    )?;
    check_count(
        "config.profiles",
        config.profiles.len(),
        MAX_BINDING_MATERIALS_AND_PROFILES,
    )?;
    check_count(
        "config.foundation_assignments",
        config.foundation_assignments.len(),
        MAX_STORED_ITEMS,
    )?;
    check_count("generated.nodes", generated.nodes.len(), MAX_STORED_ITEMS)?;
    check_count(
        "generated.members",
        generated.members.len(),
        MAX_STORED_ITEMS,
    )?;
    check_count(
        "generated.surfaces",
        generated.surfaces.len(),
        MAX_STORED_ITEMS,
    )?;
    check_count(
        "generated.outlines",
        generated.outlines.len(),
        MAX_STORED_ITEMS,
    )?;
    check_count(
        "generated.interfaces",
        generated.interfaces.len(),
        MAX_STORED_ITEMS,
    )?;
    check_count(
        "generated.materials",
        generated.materials.len(),
        MAX_BINDING_MATERIALS_AND_PROFILES,
    )?;
    check_count(
        "generated.profiles",
        generated.profiles.len(),
        MAX_BINDING_MATERIALS_AND_PROFILES,
    )?;
    check_count(
        "generated.bim_quantities.steel",
        generated.bim_quantities.steel.len(),
        MAX_STORED_ITEMS,
    )?;
    check_count(
        "generated.reaction_routing",
        generated.reaction_routing.len(),
        MAX_STORED_ITEMS,
    )?;

    Ok(())
}

fn check_source_nested_counts(config: &BuildingConfig) -> Result<(), NumericInputError> {
    let mut source_points = 0usize;
    for section in &config.sections {
        check_count("config.sections.corners", section.corners.len(), 256)?;
        add_bounded(
            &mut source_points,
            section.corners.len(),
            "config.source_points",
        )?;

        // The leaf binding checks this O(1)-per-axis catalog budget before it
        // materializes stations for supported sections.
        check_leaf_station_budget(section)?;

        for spacing in [&section.grid.frame_stations, &section.grid.column_stations] {
            if let GridSpacing::Explicit { stations } = spacing {
                check_count("config.grid.stations", stations.len(), MAX_STORED_ITEMS)?;
                add_bounded(&mut source_points, stations.len(), "config.source_points")?;
            }
        }

        if let Some(details) = &section.roof.unsupported_details {
            add_bounded(
                &mut source_points,
                details.corner_tops_abs_m.len(),
                "config.source_points",
            )?;
            for line in details
                .break_lines_m
                .iter()
                .chain(&details.ridge_lines_m)
                .chain(&details.facets_m)
            {
                add_bounded(&mut source_points, line.len(), "config.source_points")?;
            }
        }

        for panel in [&section.roof_panels, &section.wall_panels]
            .into_iter()
            .flatten()
        {
            add_bounded(
                &mut source_points,
                panel.requested_features.len(),
                "config.source_points",
            )?;
        }
    }

    let mut anchors = 0usize;
    for interface in &config.interfaces {
        let Some(next) = anchors.checked_add(interface.anchors.len()) else {
            return Err(resource("config.interfaces.anchors", "count_overflow"));
        };
        if next > MAX_BINDING_ANCHORS {
            return Err(resource(
                "config.interfaces.anchors",
                "anchor_budget_exceeded",
            ));
        }
        anchors = next;
    }

    // Match Core's conservative lower-bound check for rectangular sections,
    // including sections the leaf binding will hold for unsupported geometry.
    check_core_grid_lower_bounds(config)?;
    Ok(())
}

fn check_core_grid_lower_bounds(config: &BuildingConfig) -> Result<(), NumericInputError> {
    for section in &config.sections {
        // Match Core's supported-system/roof guard. Unsupported sources remain
        // persistable with explicit holds and must not gain a new grid refusal.
        if section.structural_system != StructuralSystem::SteelFrame
            || !matches!(
                section.roof.kind,
                RoofKind::Flat | RoofKind::MonoPitch | RoofKind::Gable
            )
        {
            continue;
        }
        let bounds = structural_configurator::geometry::bounds(section);
        if !structural_configurator::geometry::is_rectangle(section, &bounds) {
            continue;
        }
        let columns = core_grid_lower_bound(
            &section.grid.column_stations,
            bounds.u_max - bounds.u_min,
            "config.sections.grid.column_stations",
        )?;
        let frames = core_grid_lower_bound(
            &section.grid.frame_stations,
            bounds.v_max - bounds.v_min,
            "config.sections.grid.frame_stations",
        )?;
        if columns
            .checked_mul(frames)
            .is_none_or(|product| product > MAX_STORED_ITEMS)
        {
            return Err(resource(
                "config.sections.grid",
                "station_product_limit_exceeded",
            ));
        }
    }
    Ok(())
}

fn core_grid_lower_bound(
    spacing: &GridSpacing,
    extent: f64,
    field: &'static str,
) -> Result<usize, NumericInputError> {
    let count = match spacing {
        GridSpacing::Explicit { stations } => stations.len(),
        GridSpacing::Uniform { pitch_m } => {
            // Invalid geometry remains the semantic validator's responsibility.
            if !extent.is_finite() || extent <= 0.0 || !pitch_m.is_finite() || *pitch_m <= 0.0 {
                return Ok(0);
            }
            let ratio = extent / pitch_m;
            if !ratio.is_finite() || ratio > MAX_STORED_ITEMS as f64 {
                return Err(resource(field, "station_axis_limit_exceeded"));
            }
            (ratio.floor() as usize).max(2)
        }
    };
    check_count(field, count, MAX_STORED_ITEMS)?;
    Ok(count)
}

fn check_leaf_station_budget(section: &SectionConfig) -> Result<(), NumericInputError> {
    let bounds = structural_configurator::geometry::bounds(section);
    let shape = structural_configurator::geometry::is_rectangle(section, &bounds)
        || (section.roof.kind == RoofKind::Flat
            && structural_configurator::geometry::is_orthogonal_l(section, &bounds));
    let details_present = section
        .roof
        .unsupported_details
        .as_ref()
        .is_some_and(|details| {
            !details.corner_tops_abs_m.is_empty()
                || !details.break_lines_m.is_empty()
                || !details.ridge_lines_m.is_empty()
                || !details.facets_m.is_empty()
        });
    let supported = shape
        && section.structural_system == StructuralSystem::SteelFrame
        && matches!(
            section.roof.kind,
            RoofKind::Flat | RoofKind::MonoPitch | RoofKind::Gable
        )
        && !details_present;
    if !supported {
        return Ok(());
    }

    let width = bounds.u_max - bounds.u_min;
    let depth = bounds.v_max - bounds.v_min;
    let extra = if structural_configurator::geometry::is_rectangle(section, &bounds) {
        0
    } else {
        section.corners.len()
    };
    let columns = leaf_station_upper_bound(
        &section.grid.column_stations,
        width,
        "config.sections.grid.column_stations",
    )?
    .checked_add(extra)
    .ok_or_else(|| resource("config.sections.grid.column_stations", "count_overflow"))?;
    let frames = leaf_station_upper_bound(
        &section.grid.frame_stations,
        depth,
        "config.sections.grid.frame_stations",
    )?
    .checked_add(extra)
    .ok_or_else(|| resource("config.sections.grid.frame_stations", "count_overflow"))?;
    let purlins = leaf_station_upper_bound(
        &GridSpacing::Uniform {
            pitch_m: section.grid.purlin_pitch_m,
        },
        width,
        "config.sections.grid.purlin_pitch_m",
    )?;
    let roof = columns
        .checked_add(purlins)
        .and_then(|count| count.checked_add(usize::from(section.roof.kind == RoofKind::Gable)))
        .ok_or_else(|| resource("config.sections.grid", "station_count_overflow"))?;
    let Some(product) = roof.checked_mul(frames) else {
        return Err(resource("config.sections.grid", "station_product_overflow"));
    };
    if product > MAX_STORED_ITEMS / 2 {
        return Err(resource(
            "config.sections.grid",
            "station_product_limit_exceeded",
        ));
    }
    Ok(())
}

fn leaf_station_upper_bound(
    spacing: &GridSpacing,
    extent: f64,
    field: &'static str,
) -> Result<usize, NumericInputError> {
    match spacing {
        GridSpacing::Explicit { stations } => {
            check_count(field, stations.len(), MAX_STORED_ITEMS)?;
            Ok(stations.len())
        }
        GridSpacing::Uniform { pitch_m } => {
            if !extent.is_finite() || extent <= 0.0 || !pitch_m.is_finite() || *pitch_m <= 0.0 {
                return Err(resource(field, "station_spacing_unbounded"));
            }
            let count = (extent / *pitch_m).ceil();
            if !count.is_finite() || count >= MAX_STORED_ITEMS as f64 {
                return Err(resource(field, "station_axis_limit_exceeded"));
            }
            (count as usize)
                .checked_add(1)
                .ok_or_else(|| resource(field, "count_overflow"))
        }
    }
}

fn check_serialized<F>(field: &'static str, serialize: F) -> Result<(), NumericInputError>
where
    F: FnOnce(&mut BoundedCountingWriter) -> Result<(), serde_json::Error>,
{
    let mut writer = BoundedCountingWriter::new(MAX_SOURCE_BYTES);
    let result = serialize(&mut writer);
    if writer.exceeded {
        return Err(resource(field, "byte_budget_exceeded"));
    }
    result.map_err(|error| NumericInputError::Serialization(error.to_string()))
}

struct BoundedCountingWriter {
    written: usize,
    limit: usize,
    exceeded: bool,
}

impl BoundedCountingWriter {
    fn new(limit: usize) -> Self {
        Self {
            written: 0,
            limit,
            exceeded: false,
        }
    }
}

impl Write for BoundedCountingWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let Some(next) = self.written.checked_add(buffer.len()) else {
            self.exceeded = true;
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "bounded serializer output exceeded limit",
            ));
        };
        if next > self.limit {
            self.exceeded = true;
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "bounded serializer output exceeded limit",
            ));
        }
        self.written = next;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{BoundedCountingWriter, MAX_SOURCE_BYTES, check_serialized};
    use crate::configured_input::NumericInputError;
    use std::io::Write;

    #[test]
    fn bounded_writer_accepts_exact_limit_and_rejects_the_next_byte() {
        let mut writer = BoundedCountingWriter::new(2);
        assert_eq!(writer.write(b"ab").expect("exact limit is admitted"), 2);
        assert_eq!(writer.written, 2);
        assert!(writer.write(b"c").is_err());
        assert!(writer.exceeded);
        assert_eq!(writer.written, 2);
    }

    #[test]
    fn source_writer_stops_at_sixteen_mib_without_allocating_the_output() {
        let chunk = [b'x'; 4096];
        let mut writer = BoundedCountingWriter::new(MAX_SOURCE_BYTES);
        for _ in 0..(MAX_SOURCE_BYTES / chunk.len() - 1) {
            writer.write_all(&chunk).unwrap();
        }
        writer.write_all(&chunk[..chunk.len() - 1]).unwrap();
        assert_eq!(writer.written, MAX_SOURCE_BYTES - 1);
        writer.write_all(b"x").unwrap();
        assert_eq!(writer.written, MAX_SOURCE_BYTES);
        assert!(writer.write_all(b"x").is_err());
        assert!(writer.exceeded);
        assert_eq!(writer.written, MAX_SOURCE_BYTES);
    }

    #[test]
    fn serialization_failure_is_distinct_from_resource_exhaustion() {
        let error = check_serialized("fixture", |_writer| {
            Err(serde_json::from_str::<serde_json::Value>("{").unwrap_err())
        })
        .unwrap_err();
        assert!(matches!(error, NumericInputError::Serialization(_)));
    }
}
