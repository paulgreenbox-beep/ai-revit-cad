# `cad_command_core` contract

`cad_command_core` is the pure typed transaction boundary over the existing
`ai_revit_core::Document`. It adds no document format, geometry solver, LLM,
transport, renderer, or desktop dependency.

## Public API

```rust
pub struct CommandBatch {
    pub version: u16, // currently COMMAND_BATCH_VERSION == 1
    pub command_id: String,
    pub expected_revision: u64,
    pub expected_fingerprint: Option<String>,
    pub commands: Vec<ai_revit_core::Command>,
}

pub fn document_fingerprint(document: &Document) -> Result<String, CoreError>;
pub fn apply_batches(
    original: &Document,
    batches: &[CommandBatch],
    require_exact_fingerprint: bool,
) -> Result<CommandRun, CommandRunError>;
```

`document_fingerprint` is lowercase SHA-256 over the exact bytes of
`Document::to_json_string()`. This binds the complete persisted native
serialization, including history and receipts; it is not a geometry-only or
version-independent semantic hash.

`CommandRun` contains the isolated final `Document`, `RunMode`, and one
`AppliedBatch` per successful input batch. Each record retains the actual typed
commands, source/result revisions and fingerprints, and the existing core
`CommitReceipt`. `RunMode::FreshRunChain` explicitly marks a run where at least
one batch omitted an input fingerprint. A caller handling an existing document
must set `require_exact_fingerprint`; missing fingerprints are then rejected.
Any supplied fingerprint is always checked against that batch's input state.

## Limits and failure behavior

Preflight rejects requests with more than 256 batches, more than 1024 total
commands, empty batches, unsupported versions, blank or over-128-byte command
IDs, malformed fingerprints, duplicate command IDs in one request, or denied
commands. Fingerprints are exactly 64 lowercase hexadecimal characters.
Failures carry zero-based batch/command indices when applicable and a typed
status.

All input preflight occurs before cloning. Transactions run in order on an
isolated clone using the existing `begin_transaction` and `commit` behavior. A
failure at any stage returns only `CommandRunError`; no partially modified
project is returned and the supplied document remains unchanged. The existing
core decides command-ID replay behavior and provides its `CommitReceipt`; a
same-ID replay is preserved and reported through `receipt.replayed`.

The user-geometry contract rejects every top-level `Engineering` and
`FoundationStructural` command, plus
`GeoFoundation::SaveAnalysisSnapshot` and
`StructuralConfigurator::SaveAnalysisSnapshot`. Existing BIM, Draft, Sheets,
`GeoFoundation` model edits, and
`StructuralConfigurator::UpdateBuildingAndRegenerate` remain available. The
core's `Command` serde definitions do not consistently reject unknown nested
fields, so the transport owner must decode the complete request with
`serde_ignored` and reject any ignored field before calling this API.

## Cheapest verification path

Run `cargo test -p cad_command_core` for the focused L0 crate tests, then
`cargo check -p cad_command_core` for the L1 crate integration. The CLI owner
performs separate real-command/serialization verification. These checks do not
establish desktop GUI, GPU, Toolkit, engineering-analysis, or release
acceptance.
