//! Session and per-torrent limits.
//!
//! Zero means "no limit" in both directions, matching the engine's session
//! settings. For a torrent it means "no additional cap": the global session
//! limit still applies. Negative values are rejected rather than silently
//! reinterpreted, and values above the engine's `i32` range are rejected
//! because the engine cannot represent them.
//!
//! The fields are private and every constructor validates, including
//! deserialization: a JSON payload from the UI cannot smuggle in a limit the
//! adapter would later truncate when handing it to the engine.

use serde::{Deserialize, Serialize};

use crate::EngineError;

/// Largest limit the engine can represent, in bytes per second.
pub const MAX_LIMIT_BPS: i64 = i32::MAX as i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SessionLimitsWire", rename_all = "camelCase")]
pub struct SessionLimits {
    download_bytes_per_sec: u32,
    upload_bytes_per_sec: u32,
}

/// Deserialization form; validated by the `TryFrom` below. The snake_case
/// aliases keep a `settings.json` written by an earlier build readable, so the
/// key migration never turns a configured limit into "unlimited".
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionLimitsWire {
    #[serde(alias = "download_bytes_per_sec")]
    download_bytes_per_sec: u32,
    #[serde(alias = "upload_bytes_per_sec")]
    upload_bytes_per_sec: u32,
}

impl TryFrom<SessionLimitsWire> for SessionLimits {
    type Error = EngineError;

    fn try_from(wire: SessionLimitsWire) -> Result<SessionLimits, EngineError> {
        SessionLimits::new(
            i64::from(wire.download_bytes_per_sec),
            i64::from(wire.upload_bytes_per_sec),
        )
    }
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

    pub fn download_bytes_per_sec(&self) -> u32 {
        self.download_bytes_per_sec
    }

    pub fn upload_bytes_per_sec(&self) -> u32 {
        self.upload_bytes_per_sec
    }

    /// The engine limit for the download direction, safe to pass through
    /// unchanged because construction caps the value at [`MAX_LIMIT_BPS`].
    pub fn download_bps_i32(&self) -> i32 {
        self.download_bytes_per_sec as i32
    }

    /// The engine limit for the upload direction, safe for the same reason.
    pub fn upload_bps_i32(&self) -> i32 {
        self.upload_bytes_per_sec as i32
    }

    pub fn download_is_unlimited(&self) -> bool {
        self.download_bytes_per_sec == 0
    }

    pub fn upload_is_unlimited(&self) -> bool {
        self.upload_bytes_per_sec == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "TorrentLimitsWire", rename_all = "camelCase")]
pub struct TorrentLimits {
    download_bytes_per_sec: u32,
    upload_bytes_per_sec: u32,
}

/// Deserialization form for a stored task. Missing fields read as zero, so an
/// older `tasks.json` gets the same behaviour as a task added without limits.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct TorrentLimitsWire {
    #[serde(alias = "download_bytes_per_sec")]
    download_bytes_per_sec: u32,
    #[serde(alias = "upload_bytes_per_sec")]
    upload_bytes_per_sec: u32,
}

impl TryFrom<TorrentLimitsWire> for TorrentLimits {
    type Error = EngineError;

    fn try_from(wire: TorrentLimitsWire) -> Result<TorrentLimits, EngineError> {
        TorrentLimits::new(
            i64::from(wire.download_bytes_per_sec),
            i64::from(wire.upload_bytes_per_sec),
        )
    }
}

impl TorrentLimits {
    /// Builds per-torrent caps; zero in a direction means no extra cap.
    pub fn new(download: i64, upload: i64) -> Result<TorrentLimits, EngineError> {
        Ok(TorrentLimits {
            download_bytes_per_sec: validate_limit_bps("download_bytes_per_sec", download)?,
            upload_bytes_per_sec: validate_limit_bps("upload_bytes_per_sec", upload)?,
        })
    }

    pub fn download_bytes_per_sec(&self) -> u32 {
        self.download_bytes_per_sec
    }

    pub fn upload_bytes_per_sec(&self) -> u32 {
        self.upload_bytes_per_sec
    }

    pub fn download_bps_i32(&self) -> i32 {
        self.download_bytes_per_sec as i32
    }

    pub fn upload_bps_i32(&self) -> i32 {
        self.upload_bytes_per_sec as i32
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
        assert_eq!(limits.download_bps_i32(), 0);
        assert_eq!(limits.upload_bps_i32(), 0);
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
        assert_eq!(
            validate_limit_bps("upload_bytes_per_sec", MAX_LIMIT_BPS),
            Ok(2_147_483_647)
        );
        assert!(validate_limit_bps("upload_bytes_per_sec", MAX_LIMIT_BPS + 1).is_err());
        assert!(validate_limit_bps("upload_bytes_per_sec", i64::MAX).is_err());

        let limits = SessionLimits::new(MAX_LIMIT_BPS, 0).expect("maximum is valid");
        assert_eq!(limits.download_bytes_per_sec(), 2_147_483_647);
        assert_eq!(limits.upload_bytes_per_sec(), 0);
        assert_eq!(limits.download_bps_i32(), i32::MAX);
        assert_eq!(limits.upload_bps_i32(), 0);
    }

    #[test]
    fn serialized_limits_are_camel_case_and_old_keys_still_load() {
        let limits = SessionLimits::new(262_144, 1_024).expect("valid limits");
        let json = serde_json::to_value(limits).expect("serialize");
        assert_eq!(json["downloadBytesPerSec"], 262_144);
        assert_eq!(json["uploadBytesPerSec"], 1_024);
        assert!(
            json.get("download_bytes_per_sec").is_none(),
            "old keys must not be written: {json}"
        );

        let old = r#"{"download_bytes_per_sec":262144,"upload_bytes_per_sec":1024}"#;
        assert_eq!(
            serde_json::from_str::<SessionLimits>(old).expect("old settings still load"),
            limits
        );
    }

    #[test]
    fn torrent_limits_default_to_no_extra_cap() {
        let limits = TorrentLimits::default();
        assert_eq!(limits, TorrentLimits::new(0, 0).expect("zero is valid"));
        assert!(limits.download_is_unlimited());
        assert!(limits.upload_is_unlimited());

        let capped = TorrentLimits::new(65_536, 0).expect("valid cap");
        assert_eq!(capped.download_bps_i32(), 65_536);
        assert_eq!(capped.upload_bps_i32(), 0);
        assert!(!capped.download_is_unlimited());
        assert!(capped.upload_is_unlimited());
    }

    #[test]
    fn torrent_limits_reject_negative_values_and_load_old_missing_fields() {
        assert!(TorrentLimits::new(-1, 0).is_err());
        let old = r#"{"downloadBytesPerSec":65536}"#;
        let limits: TorrentLimits = serde_json::from_str(old).expect("missing upload field");
        assert_eq!(limits.download_bytes_per_sec(), 65_536);
        assert_eq!(limits.upload_bytes_per_sec(), 0);
    }

    #[test]
    fn limits_round_trip_through_json() {
        let limits = SessionLimits::new(256 * 1024, 0).expect("valid limits");
        let json = serde_json::to_string(&limits).expect("serialize");
        assert_eq!(
            serde_json::from_str::<SessionLimits>(&json).expect("deserialize"),
            limits
        );
        assert_eq!(limits.download_bytes_per_sec(), 262_144);
    }

    #[test]
    fn serde_rejects_negative_limits() {
        let json = r#"{"download_bytes_per_sec":-1,"upload_bytes_per_sec":0}"#;
        assert!(serde_json::from_str::<SessionLimits>(json).is_err());
    }

    #[test]
    fn serde_rejects_values_above_the_engine_maximum() {
        // `u32` accepts this value, so only the validating `TryFrom` catches it.
        let above_download = r#"{"download_bytes_per_sec":4000000000,"upload_bytes_per_sec":0}"#;
        match serde_json::from_str::<SessionLimits>(above_download) {
            Err(error) => assert!(
                error.to_string().contains("download_bytes_per_sec"),
                "unexpected error: {error}"
            ),
            Ok(limits) => panic!("accepted a limit the engine cannot represent: {limits:?}"),
        }

        let above_upload = r#"{"download_bytes_per_sec":0,"upload_bytes_per_sec":4000000000}"#;
        assert!(serde_json::from_str::<SessionLimits>(above_upload).is_err());
    }
}
