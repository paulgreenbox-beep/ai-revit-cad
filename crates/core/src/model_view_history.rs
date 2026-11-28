//! Retained typed authority carrying a durable model-view descriptor.
//! This is separate from projection or paper rendering.
use crate::*;

pub const MODEL_VIEW_FEATURE: &str = "bim_model_view_v1";
pub const MODEL_VIEW_NATIVE_FORMAT_VERSION: u16 = 9;

fn source_has_model_view(source: &DraftSourceReference) -> bool {
    source.model_view.is_some()
}

fn draft_command_has_model_view(command: &DraftCommand) -> bool {
    match command {
        DraftCommand::CreateViewDefinition { source, .. } => source_has_model_view(source),
        DraftCommand::UpdateViewDefinition { source, .. } => source.as_ref().is_some_and(source_has_model_view),
        _ => false,
    }
}

pub(super) fn command_has_model_view(command: &Command) -> bool {
    matches!(command, Command::Draft(command) if draft_command_has_model_view(command))
}

fn operation_has_model_view(operation: &OperationRecord) -> bool {
    matches!(&operation.kind, OperationKind::DraftingChanged { command } if draft_command_has_model_view(command))
}

fn domain_has_model_view(domain: &DraftingDomain) -> bool {
    domain.views.values().any(|view| source_has_model_view(&view.source))
}

pub(super) fn change_has_model_view(change: &Change) -> bool {
    match change {
        Change::DraftView { before, after, .. } => before.iter().chain(after).any(|view| source_has_model_view(&view.source)),
        Change::Operation { before, after, .. } => before.iter().chain(after).any(operation_has_model_view),
        _ => false,
    }
}

fn entry_has_model_view(entry: &HistoryEntry) -> bool {
    entry.changes.iter().any(change_has_model_view)
}

impl Document {
    /// Checks all retained typed states, including future receipts preserved by
    /// replay. Legacy payloads are decoded as commands rather than searched as
    /// strings; failure is an error and cannot silently lower the format.
    pub(super) fn has_model_view_history(&self) -> Result<bool, CoreError> {
        if domain_has_model_view(&self.drafting)
            || self.operations.values().any(operation_has_model_view)
            || self.undo_stack.iter().chain(&self.redo_stack).any(entry_has_model_view)
        {
            return Ok(true);
        }
        for state in self.revision_states.values() {
            if state.drafting.as_ref().is_some_and(domain_has_model_view)
                || state.operations.as_ref().is_some_and(|ops| ops.values().any(operation_has_model_view))
                || state.delta.as_ref().is_some_and(|delta| delta.changes.iter().any(change_has_model_view))
                || state.history_stack_anchor.as_ref().is_some_and(|anchor| anchor.undo.iter().chain(&anchor.redo).any(entry_has_model_view))
            {
                return Ok(true);
            }
        }
        for stored in self.command_receipts.values() {
            if let Some(commands) = &stored.recorded_commands {
                if commands.iter().any(command_has_model_view) { return Ok(true); }
            } else {
                persistence::reject_duplicate_native_object_keys(&stored.payload_json)?;
                let commands: Vec<Command> = serde_json::from_str(&stored.payload_json)
                    .map_err(|error| CoreError::InvalidDocument(format!("invalid retained model-view command payload: {error}")))?;
                if commands.iter().any(command_has_model_view) { return Ok(true); }
            }
        }
        Ok(false)
    }

    /// Format refresh must fail closed when retained bytes cannot be decoded.
    pub(super) fn has_model_view_history_or_invalid(&self) -> bool {
        self.has_model_view_history().unwrap_or(true)
    }
}
