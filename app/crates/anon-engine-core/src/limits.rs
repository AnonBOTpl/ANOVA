//! Global session limits.
//!
//! Zero means "no limit" in both directions, matching the engine's session
//! settings. Negative values are rejected rather than silently reinterpreted,
//! and values above the engine's `i32` range are rejected because the engine
//! cannot represent them.

use serde::{Deserialize, Serialize};

use crate::EngineError;

/// Largest limit the engine can represent, in bytes per second.
pub const MAX_LIMIT_BPS: i64 = i32::MAX as i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionLimits {
    pub download_bytes_per_sec: u32,
    pub upload_bytes_per_sec: u32,
}

impl SessionLimits {
    /// Builds limits from caller-supplied values; each of them may be zero.
    pub fn new(download: i64, upload: i64) -> Result<SessionLimits, EngineError> {
        Ok(SessionLimits {
            download_bytes_per_sec: validate_limit_bps("download_bytes_per_sec", download)?,
            upload_bytes_per_sec: validate_limit_bps("upload_bytes_per_sec", upload)?,
        })
    }

    pub fn unlimited() -> SessionLimits {
        SessionLimits {
            download_bytes_per_sec: 0,
            upload_bytes_per_sec: 0,
        }
    }

    pub fn download_is_unlimited(&self) -> bool {
        self.download_bytes_per_sec == 0
    }

    pub fn upload_is_unlimited(&self) -> bool {
        self.upload_bytes_per_sec == 0
    }
}

/// Validates one direction. `0` is accepted and means unlimited.
pub fn validate_limit_bps(field: &'static str, value: i64) -> Result<u32, EngineError> {
    if value < 0 {
        return Err(EngineError::InvalidLimit {
            field,
            value,
            reason: "must not be negative; zero means unlimited",
        });
    }
    if value > MAX_LIMIT_BPS {
        return Err(EngineError::InvalidLimit {
            field,
            value,
            reason: "exceeds the engine maximum of 2147483647 bytes per second",
        });
    }
    Ok(value as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_means_unlimited() {
        assert_eq!(validate_limit_bps("download_bytes_per_sec", 0), Ok(0));
        let limits = SessionLimits::new(0, 0).expect("zero is valid");
        assert_eq!(limits, SessionLimits::unlimited());
        assert!(limits.download_is_unlimited());
        assert!(limits.upload_is_unlimited());
    }

    #[test]
    fn negative_limits_are_rejected_in_both_directions() {
        match SessionLimits::new(-1, 0) {
            Err(EngineError::InvalidLimit { field, value, .. }) => {
                assert_eq!(field, "download_bytes_per_sec");
                assert_eq!(value, -1);
            }
            other => panic!("expected a rejected download limit, got {other:?}"),
        }
        match SessionLimits::new(0, -256) {
            Err(EngineError::InvalidLimit { field, value, .. }) => {
                assert_eq!(field, "upload_bytes_per_sec");
                assert_eq!(value, -256);
            }
            other => panic!("expected a rejected upload limit, got {other:?}"),
        }
        assert!(SessionLimits::new(-1, -1).is_err());
    }

    #[test]
    fn maximum_is_inclusive_and_above_it_is_rejected() {
        assert_eq!(validate_limit_bps("upload_bytes_per_sec", MAX_LIMIT_BPS), Ok(2_147_483_647));
        assert!(validate_limit_bps("upload_bytes_per_sec", MAX_LIMIT_BPS + 1).is_err());
        assert!(validate_limit_bps("upload_bytes_per_sec", i64::MAX).is_err());
        assert_eq!(
            SessionLimits::new(MAX_LIMIT_BPS, 0),
            Ok(SessionLimits {
                download_bytes_per_sec: 2_147_483_647,
                upload_bytes_per_sec: 0
            })
        );
    }

    #[test]
    fn limits_round_trip_through_json() {
        let limits = SessionLimits::new(256 * 1024, 0).expect("valid limits");
        let json = serde_json::to_string(&limits).expect("serialize");
        assert_eq!(
            serde_json::from_str::<SessionLimits>(&json).expect("deserialize"),
            limits
        );
    }

    #[test]
    fn serde_rejects_negative_limits() {
        let json = r#"{"download_bytes_per_sec":-1,"upload_bytes_per_sec":0}"#;
        assert!(serde_json::from_str::<SessionLimits>(json).is_err());
    }
}
