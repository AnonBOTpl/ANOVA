//! Durable, opaque task identifiers.
//!
//! A `TaskId` is 16 random bytes rendered as 32 lowercase hex characters. The
//! text form is the persisted and IPC form, and it is revalidated on the way
//! in so a corrupted store cannot produce an identifier the adapter would
//! never mint.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::EngineError;

const ID_BYTES: usize = 16;
const TEXT_LEN: usize = ID_BYTES * 2;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TaskId(String);

impl TaskId {
    /// Draws a new random identifier.
    pub fn generate() -> Result<TaskId, EngineError> {
        let mut bytes = [0_u8; ID_BYTES];
        getrandom::fill(&mut bytes).map_err(|error| EngineError::Internal {
            message: format!("could not obtain random bytes for a task id: {error}"),
        })?;
        Ok(TaskId(to_hex(&bytes)))
    }

    /// Validates a persisted or received identifier.
    pub fn parse(text: &str) -> Result<TaskId, EngineError> {
        if text.len() != TEXT_LEN {
            return Err(reject(
                "must be exactly 32 lowercase hexadecimal characters",
            ));
        }
        if !text.bytes().all(is_lower_hex) {
            return Err(reject("must contain only lowercase hexadecimal characters"));
        }
        if text.bytes().all(|byte| byte == b'0') {
            return Err(reject("must not be all zeros"));
        }
        Ok(TaskId(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn is_lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn reject(reason: &str) -> EngineError {
    EngineError::invalid_input("task_id", reason)
}

fn to_hex(bytes: &[u8]) -> String {
    use fmt::Write;

    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

impl fmt::Display for TaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for TaskId {
    type Error = EngineError;

    fn try_from(value: String) -> Result<TaskId, EngineError> {
        TaskId::parse(&value)
    }
}

impl From<TaskId> for String {
    fn from(value: TaskId) -> String {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_ids_have_canonical_text_form() {
        for _ in 0..16 {
            let id = TaskId::generate().expect("random source unavailable");
            assert_eq!(id.as_str().len(), TEXT_LEN);
            assert!(id.as_str().bytes().all(is_lower_hex), "{}", id);
            assert_eq!(id.to_string(), id.as_str());
            assert_eq!(TaskId::parse(id.as_str()).expect("own text form"), id);
        }
    }

    #[test]
    fn generated_ids_are_distinct() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..64 {
            assert!(seen.insert(TaskId::generate().expect("random source unavailable")));
        }
    }

    #[test]
    fn parse_rejects_non_canonical_text() {
        let uppercase = "A".repeat(TEXT_LEN);
        let non_hex = "g".repeat(TEXT_LEN);
        let too_long = "0".repeat(TEXT_LEN + 1);
        let all_zero = "0".repeat(TEXT_LEN);
        for text in [
            "",
            "abc",
            uppercase.as_str(),
            non_hex.as_str(),
            too_long.as_str(),
            all_zero.as_str(),
            "00112233-4455-6677-8899-aabbccddeeff",
        ] {
            assert!(
                TaskId::parse(text).is_err(),
                "accepted non-canonical task id {text:?}"
            );
        }
    }

    #[test]
    fn parse_keeps_the_exact_text() {
        let text = "0123456789abcdef0123456789abcdef";
        let id = TaskId::parse(text).expect("canonical text");
        assert_eq!(id.as_str(), text);
        assert_eq!(String::from(id.clone()), text);
        assert_eq!(id, TaskId::parse(text).expect("canonical text"));
    }

    #[test]
    fn serde_uses_canonical_text_and_revalidates() {
        let id = TaskId::generate().expect("random source unavailable");
        let json = serde_json::to_string(&id).expect("serialize");
        assert_eq!(json, format!("\"{}\"", id.as_str()));
        assert_eq!(
            serde_json::from_str::<TaskId>(&json).expect("deserialize"),
            id
        );

        assert!(serde_json::from_str::<TaskId>("\"not-a-task-id\"").is_err());
        assert!(serde_json::from_str::<TaskId>("\"\"").is_err());
        assert!(serde_json::from_str::<TaskId>("123").is_err());
    }
}
