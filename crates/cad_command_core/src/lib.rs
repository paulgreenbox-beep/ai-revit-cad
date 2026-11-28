//! Typed, bounded command batches for the native AI Revit document.
//!
//! This crate owns no document format, solver, persistence layer, or transport.
//! It stages batches on a cloned [`Document`] and only returns the resulting
//! project after every batch succeeds.

use ai_revit_core::{
    Command, CommitReceipt, CoreError, Document, GeoFoundationCommand,
    StructuralConfiguratorCommand,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;

/// The supported wire version for one typed command batch.
pub const COMMAND_BATCH_VERSION: u16 = 1;
/// Maximum number of transactions in one request.
pub const MAX_BATCHES: usize = 256;
/// Maximum total typed commands in one request.
pub const MAX_COMMANDS: usize = 1024;
/// Maximum UTF-8 byte length of a transaction command ID.
pub const MAX_COMMAND_ID_BYTES: usize = 128;
/// SHA-256 fingerprints are exactly 64 lowercase hexadecimal characters.
pub const FINGERPRINT_HEX_LENGTH: usize = 64;

/// A versioned native command transaction with an optional source binding.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandBatch {
    pub version: u16,
    pub command_id: String,
    pub expected_revision: u64,
    pub expected_fingerprint: Option<String>,
    pub commands: Vec<Command>,
}

/// How the caller bound the command chain to its starting document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    /// Every batch supplied and matched a fingerprint for its input state.
    BoundChain,
    /// At least one batch omitted its fingerprint; revisions and internally
    /// computed fingerprints still describe the staged chain.
    FreshRunChain,
}

/// One successful batch and the actual state transition it committed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppliedBatch {
    pub command_id: String,
    /// The typed commands committed by the core, preserved in request order.
    pub commands: Vec<Command>,
    pub revision_before: u64,
    pub revision_after: u64,
    pub fingerprint_before: String,
    pub fingerprint_after: String,
    pub receipt: CommitReceipt,
}

/// A complete staged result. It exists only if all requested batches succeed.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandRun {
    pub document: Document,
    pub run_mode: RunMode,
    pub records: Vec<AppliedBatch>,
}

/// Machine-readable failure category for a command request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandRunStatus {
    EmptyRequest,
    TooManyBatches,
    TooManyCommands,
    UnsupportedVersion,
    EmptyBatch,
    InvalidCommandId,
    DuplicateCommandId,
    InvalidFingerprint,
    FingerprintRequired,
    FingerprintMismatch,
    FingerprintUnavailable,
    DisallowedCommand,
    RevisionMismatch,
    CommitRejected,
}

/// Failure details. Batch and command indices are zero-based when present.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRunError {
    pub batch_index: Option<usize>,
    pub command_index: Option<usize>,
    pub status: CommandRunStatus,
    pub detail: String,
}

impl fmt::Display for CommandRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.batch_index, self.command_index) {
            (Some(batch), Some(command)) => write!(
                f,
                "command batch {batch}, command {command}: {:?}: {}",
                self.status, self.detail
            ),
            (Some(batch), None) => {
                write!(
                    f,
                    "command batch {batch}: {:?}: {}",
                    self.status, self.detail
                )
            }
            (None, _) => write!(f, "command request: {:?}: {}", self.status, self.detail),
        }
    }
}

impl Error for CommandRunError {}

fn failure(
    batch_index: Option<usize>,
    command_index: Option<usize>,
    status: CommandRunStatus,
    detail: impl Into<String>,
) -> CommandRunError {
    CommandRunError {
        batch_index,
        command_index,
        status,
        detail: detail.into(),
    }
}

/// Hashes the exact bytes returned by `Document::to_json_string` using SHA-256.
///
/// This is a source-binding fingerprint for the current native document
/// serialization, including its persisted history and receipts. It is not a
/// geometry-only hash or a version-independent semantic identity.
pub fn document_fingerprint(document: &Document) -> Result<String, CoreError> {
    let canonical_json = document.to_json_string()?;
    let digest = Sha256::digest(canonical_json.as_bytes());
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut fingerprint = String::with_capacity(FINGERPRINT_HEX_LENGTH);
    for byte in digest {
        fingerprint.push(HEX[(byte >> 4) as usize] as char);
        fingerprint.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(fingerprint)
}

/// Applies an ordered set of typed transactions to an isolated document clone.
///
/// When `require_exact_fingerprint` is true, each batch must bind its input
/// state to the exact native serialization fingerprint. When false, absent
/// fingerprints are accepted and the result records `FreshRunChain`.
pub fn apply_batches(
    original: &Document,
    batches: &[CommandBatch],
    require_exact_fingerprint: bool,
) -> Result<CommandRun, CommandRunError> {
    validate_request(batches, require_exact_fingerprint)?;

    // Check the first binding before cloning. The remaining bindings are
    // checked against each successive staged state below.
    let initial_fingerprint = document_fingerprint(original).map_err(|error| {
        failure(
            Some(0),
            None,
            CommandRunStatus::FingerprintUnavailable,
            error.to_string(),
        )
    })?;
    if let Some(expected) = batches[0].expected_fingerprint.as_deref() {
        if expected != initial_fingerprint {
            return Err(failure(
                Some(0),
                None,
                CommandRunStatus::FingerprintMismatch,
                format!("expected {expected}, actual {initial_fingerprint}"),
            ));
        }
    }

    let run_mode = if batches
        .iter()
        .any(|batch| batch.expected_fingerprint.is_none())
    {
        RunMode::FreshRunChain
    } else {
        RunMode::BoundChain
    };
    let mut working = original.clone();
    let mut current_fingerprint = initial_fingerprint;
    let mut records = Vec::with_capacity(batches.len());

    for (batch_index, batch) in batches.iter().enumerate() {
        if batch_index > 0 {
            if let Some(expected) = batch.expected_fingerprint.as_deref() {
                if expected != current_fingerprint {
                    return Err(failure(
                        Some(batch_index),
                        None,
                        CommandRunStatus::FingerprintMismatch,
                        format!("expected {expected}, actual {current_fingerprint}"),
                    ));
                }
            }
        }

        let revision_before = working.revision();
        let fingerprint_before = current_fingerprint;
        let mut transaction =
            working.begin_transaction(batch.command_id.clone(), batch.expected_revision);
        for command in &batch.commands {
            transaction.push(command.clone());
        }
        let receipt = working.commit(transaction).map_err(|error| match error {
            CoreError::RevisionConflict { expected, actual } => failure(
                Some(batch_index),
                None,
                CommandRunStatus::RevisionMismatch,
                format!("expected revision {expected}, actual revision {actual}"),
            ),
            other => failure(
                Some(batch_index),
                None,
                CommandRunStatus::CommitRejected,
                other.to_string(),
            ),
        })?;
        let fingerprint_after = document_fingerprint(&working).map_err(|error| {
            failure(
                Some(batch_index),
                None,
                CommandRunStatus::FingerprintUnavailable,
                error.to_string(),
            )
        })?;
        let revision_after = working.revision();

        records.push(AppliedBatch {
            command_id: batch.command_id.clone(),
            commands: batch.commands.clone(),
            revision_before,
            revision_after,
            fingerprint_before,
            fingerprint_after: fingerprint_after.clone(),
            receipt,
        });
        current_fingerprint = fingerprint_after;
    }

    Ok(CommandRun {
        document: working,
        run_mode,
        records,
    })
}

fn validate_request(
    batches: &[CommandBatch],
    require_exact_fingerprint: bool,
) -> Result<(), CommandRunError> {
    if batches.is_empty() {
        return Err(failure(
            None,
            None,
            CommandRunStatus::EmptyRequest,
            "at least one batch is required",
        ));
    }
    if batches.len() > MAX_BATCHES {
        return Err(failure(
            None,
            None,
            CommandRunStatus::TooManyBatches,
            format!(
                "{} batches exceeds the limit of {MAX_BATCHES}",
                batches.len()
            ),
        ));
    }

    let mut total_commands = 0usize;
    let mut command_ids = BTreeSet::new();
    for (batch_index, batch) in batches.iter().enumerate() {
        if batch.version != COMMAND_BATCH_VERSION {
            return Err(failure(
                Some(batch_index),
                None,
                CommandRunStatus::UnsupportedVersion,
                format!(
                    "batch version {} is unsupported; expected {}",
                    batch.version, COMMAND_BATCH_VERSION
                ),
            ));
        }
        if batch.command_id.trim().is_empty() || batch.command_id.len() > MAX_COMMAND_ID_BYTES {
            return Err(failure(
                Some(batch_index),
                None,
                CommandRunStatus::InvalidCommandId,
                format!(
                    "command ID must be nonblank and at most {MAX_COMMAND_ID_BYTES} UTF-8 bytes"
                ),
            ));
        }
        if !command_ids.insert(batch.command_id.as_str()) {
            return Err(failure(
                Some(batch_index),
                None,
                CommandRunStatus::DuplicateCommandId,
                format!(
                    "command ID {:?} appears more than once in this request",
                    batch.command_id
                ),
            ));
        }
        if batch.commands.is_empty() {
            return Err(failure(
                Some(batch_index),
                None,
                CommandRunStatus::EmptyBatch,
                "a batch must contain at least one command",
            ));
        }
        total_commands = total_commands
            .checked_add(batch.commands.len())
            .ok_or_else(|| {
                failure(
                    Some(batch_index),
                    None,
                    CommandRunStatus::TooManyCommands,
                    "total command count overflow",
                )
            })?;
        if total_commands > MAX_COMMANDS {
            return Err(failure(
                Some(batch_index),
                None,
                CommandRunStatus::TooManyCommands,
                format!("total command count exceeds the limit of {MAX_COMMANDS}"),
            ));
        }

        match batch.expected_fingerprint.as_deref() {
            Some(fingerprint) if !valid_fingerprint(fingerprint) => {
                return Err(failure(
                    Some(batch_index),
                    None,
                    CommandRunStatus::InvalidFingerprint,
                    "fingerprint must be exactly 64 lowercase hexadecimal characters",
                ));
            }
            None if require_exact_fingerprint => {
                return Err(failure(
                    Some(batch_index),
                    None,
                    CommandRunStatus::FingerprintRequired,
                    "exact binding requires a fingerprint for every batch",
                ));
            }
            _ => {}
        }

        for (command_index, command) in batch.commands.iter().enumerate() {
            if disallowed_command(command) {
                return Err(failure(
                    Some(batch_index),
                    Some(command_index),
                    CommandRunStatus::DisallowedCommand,
                    "this command category is outside the user-geometry batch contract",
                ));
            }
        }
    }
    Ok(())
}

fn valid_fingerprint(value: &str) -> bool {
    value.len() == FINGERPRINT_HEX_LENGTH
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn disallowed_command(command: &Command) -> bool {
    matches!(
        command,
        Command::Engineering(_)
            | Command::FoundationStructural(_)
            | Command::GeoFoundation(GeoFoundationCommand::SaveAnalysisSnapshot { .. })
            | Command::StructuralConfigurator(
                StructuralConfiguratorCommand::SaveAnalysisSnapshot { .. }
            )
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_revit_core::{
        BUILTIN_WALL_CLASS_ID, ElementId, ElementKind, Point2, PropertyId, PropertyValue, Unit,
        WallSpec,
    };
    use std::collections::BTreeMap;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn wall(name: &str) -> Command {
        Command::CreateElement {
            name: name.to_owned(),
            class_id: BUILTIN_WALL_CLASS_ID.into(),
            kind: ElementKind::Wall(WallSpec {
                start: Point2::new(0.0, 0.0),
                end: Point2::new(6.0, 0.0),
                base_elevation_m: 0.0,
                height_m: 3.0,
                thickness_m: 0.2,
            }),
            properties: BTreeMap::new(),
        }
    }

    fn batch(
        command_id: &str,
        expected_revision: u64,
        expected_fingerprint: Option<String>,
        commands: Vec<Command>,
    ) -> CommandBatch {
        CommandBatch {
            version: COMMAND_BATCH_VERSION,
            command_id: command_id.to_owned(),
            expected_revision,
            expected_fingerprint,
            commands,
        }
    }

    #[test]
    fn fresh_real_bim_creation_and_save_reopen_fingerprint_are_stable() {
        let original = Document::new("command core BIM").unwrap();
        let run = apply_batches(
            &original,
            &[batch("create-wall", 0, None, vec![wall("Exterior wall")])],
            false,
        )
        .unwrap();

        assert_eq!(run.run_mode, RunMode::FreshRunChain);
        assert_eq!(run.records.len(), 1);
        assert_eq!(run.records[0].receipt.created_elements.len(), 1);
        assert_eq!(run.records[0].revision_before, 0);
        assert_eq!(run.records[0].revision_after, 1);
        assert_eq!(run.document.elements().count(), 1);

        let before_save = document_fingerprint(&run.document).unwrap();
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ai-revit-cad-command-core-{}-{unique}.json",
            std::process::id()
        ));
        run.document.save(&path).unwrap();
        let reopened = Document::open(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(document_fingerprint(&reopened).unwrap(), before_save);
    }

    #[test]
    fn failure_in_last_batch_discards_earlier_staged_commit() {
        let original = Document::new("atomic batch test").unwrap();
        let original_fingerprint = document_fingerprint(&original).unwrap();
        let batches = [
            batch(
                "first-valid",
                0,
                Some(original_fingerprint.clone()),
                vec![wall("staged wall")],
            ),
            batch(
                "last-invalid",
                1,
                None,
                vec![Command::SetProperty {
                    element_id: ElementId::new(999),
                    property_id: PropertyId::from("missing"),
                    value: PropertyValue::Number {
                        value: 1.0,
                        unit: Unit::Meter,
                    },
                }],
            ),
        ];

        let error = apply_batches(&original, &batches, false).unwrap_err();
        assert_eq!(error.batch_index, Some(1));
        assert_eq!(error.status, CommandRunStatus::CommitRejected);
        assert_eq!(original.revision(), 0);
        assert_eq!(
            document_fingerprint(&original).unwrap(),
            original_fingerprint
        );
    }

    #[test]
    fn exact_mode_requires_source_fingerprint_and_revision_is_enforced_by_core() {
        let original = Document::new("exact binding test").unwrap();
        let missing = apply_batches(
            &original,
            &[batch("missing-binding", 0, None, vec![wall("wall")])],
            true,
        )
        .unwrap_err();
        assert_eq!(missing.status, CommandRunStatus::FingerprintRequired);

        let fingerprint = document_fingerprint(&original).unwrap();
        let stale = apply_batches(
            &original,
            &[batch(
                "stale-revision",
                7,
                Some(fingerprint),
                vec![wall("wall")],
            )],
            true,
        )
        .unwrap_err();
        assert_eq!(stale.batch_index, Some(0));
        assert_eq!(stale.status, CommandRunStatus::RevisionMismatch);

        let mismatch = apply_batches(
            &original,
            &[batch(
                "wrong-source",
                0,
                Some("0".repeat(FINGERPRINT_HEX_LENGTH)),
                vec![wall("wall")],
            )],
            true,
        )
        .unwrap_err();
        assert_eq!(mismatch.status, CommandRunStatus::FingerprintMismatch);

        let existing = apply_batches(
            &original,
            &[batch("make-existing", 0, None, vec![wall("existing wall")])],
            false,
        )
        .unwrap()
        .document;
        let missing_existing_binding = apply_batches(
            &existing,
            &[batch("edit-existing", 1, None, vec![wall("another wall")])],
            true,
        )
        .unwrap_err();
        assert_eq!(
            missing_existing_binding.status,
            CommandRunStatus::FingerprintRequired
        );
    }

    #[test]
    fn duplicate_request_ids_rejected_and_core_replay_is_recorded() {
        let original = Document::new("idempotency test").unwrap();
        let duplicate = [
            batch("same-id", 0, None, vec![wall("one")]),
            batch("same-id", 0, None, vec![wall("two")]),
        ];
        let error = apply_batches(&original, &duplicate, false).unwrap_err();
        assert_eq!(error.batch_index, Some(1));
        assert_eq!(error.status, CommandRunStatus::DuplicateCommandId);

        let first = apply_batches(
            &original,
            &[batch("replay-id", 0, None, vec![wall("same wall")])],
            false,
        )
        .unwrap();
        let before_replay = document_fingerprint(&first.document).unwrap();
        let replay = apply_batches(
            &first.document,
            &[batch(
                "replay-id",
                first.document.revision(),
                Some(before_replay.clone()),
                vec![wall("same wall")],
            )],
            true,
        )
        .unwrap();
        assert!(replay.records[0].receipt.replayed);
        assert_eq!(
            replay.records[0].revision_before,
            replay.records[0].revision_after
        );
        assert_eq!(
            document_fingerprint(&replay.document).unwrap(),
            before_replay
        );
    }

    #[test]
    fn disallowed_analysis_command_is_rejected_during_preflight() {
        let original = Document::new("policy test").unwrap();
        let error = apply_batches(
            &original,
            &[batch(
                "analysis-command",
                0,
                None,
                vec![Command::Engineering(
                    ai_revit_core::EngineeringCommand::SaveCalculationSnapshot {
                        analysis_id: ai_revit_core::AnalysisCaseId::new(1),
                    },
                )],
            )],
            false,
        )
        .unwrap_err();
        assert_eq!(error.command_index, Some(0));
        assert_eq!(error.status, CommandRunStatus::DisallowedCommand);
    }
}
