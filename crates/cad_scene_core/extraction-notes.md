# CAD Scene Core extraction notes

`display_dto.rs` mirrors the existing screen-space canvas values used by the GEO and Stage 1 render helpers. The values contain no Makepad types, UI state, scene identity, or source provenance; the scene adapter must bind each produced object to typed source identities separately.

The initial reuse boundary is the existing `structural_configurator_render.rs` and `geo_foundation_render.rs` source through path modules. Keep their mesh generation and validation in place; the new crate supplies only the `crate::drafting_canvas` DTO re-export and scene composition. Structural picks/source maps and GEO source maps remain the provenance inputs for the manifest.

`foundation_structural_render.rs` is useful for auditing typed display behavior, but its Stage 1 scene is intentionally synthetic: node cubes, member tubes, and mat/soil cuboids are display proxies, and its pick map does not bind objects to source records. Do not use it as a physical-geometry fallback. Document geometry should come from the existing `GeometryCache`; generated structural and GEO geometry should retain their own typed provenance and limitations.
