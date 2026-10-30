//! Errors surfaced by the engine adapter.
//!
//! Messages from the engine are copied into `String` at the boundary, so no
//! libtorrent type can escape through an error value.

use std::fmt;

use crate::{TaskId, TorrentState};

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EngineError {
    /// The caller supplied a value the adapter cannot use.
    InvalidInput { field: &'static str, reason: String },
    /// A limit was negative or above what the engine can represent.
    InvalidLimit {
        field: &'static str,
        value: i64,
        reason: &'static str,
    },
    /// No task with this identifier is known.
    NotFound { task_id: TaskId },
    /// The operation is not valid for the task's current state. `state` is
    /// `None` when only the adapter's task phase is known, which is more
    /// honest than inventing a domain state.
    InvalidState {
        task_id: TaskId,
        operation: &'static str,
        state: Option<TorrentState>,
    },
    /// The operation exists in the contract but is deliberately not
    /// implemented in v0.1. It never pretends to have run.
    NotImplemented { operation: &'static str },
    /// The engine has been shut down and accepts no further work.
    Shutdown,
    /// Persisting or reading adapter state failed.
    Storage { message: String },
    /// The engine reported an error; the message is a copy, not a view.
    Engine { message: String },
    /// An adapter-side invariant failed (for example, no randomness source).
    Internal { message: String },
}

impl EngineError {
    pub fn invalid_input(field: &'static str, reason: impl Into<String>) -> EngineError {
        EngineError::InvalidInput {
            field,
            reason: reason.into(),
        }
    }

    pub fn not_implemented(operation: &'static str) -> EngineError {
        EngineError::NotImplemented { operation }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::InvalidInput { field, reason } => {
                write!(f, "invalid {field}: {reason}")
            }
            EngineError::InvalidLimit {
                field,
                value,
                reason,
            } => write!(f, "invalid {field} {value}: {reason}"),
            EngineError::NotFound { task_id } => write!(f, "unknown task {task_id}"),
            EngineError::InvalidState {
                task_id,
                operation,
                state: Some(state),
            } => write!(f, "cannot {operation} task {task_id} in state {state:?}"),
            EngineError::InvalidState {
                task_id,
                operation,
                state: None,
            } => write!(f, "cannot {operation} task {task_id} in its current phase"),
            EngineError::NotImplemented { operation } => {
                write!(f, "{operation} is not implemented in this version")
            }
            EngineError::Shutdown => f.write_str("the engine has been shut down"),
            EngineError::Storage { message } => write!(f, "state storage failed: {message}"),
            EngineError::Engine { message } => write!(f, "engine error: {message}"),
            EngineError::Internal { message } => write!(f, "internal error: {message}"),
        }
    }
}

impl std::error::Error for EngineError {}
