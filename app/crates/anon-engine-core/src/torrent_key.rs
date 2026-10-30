//! Torrent identity independent of the engine: v1 and v2 info-hashes.
//!
//! Hybrid torrents can become known by both hashes even when they were added
//! by only one of them, so identity must use [`TorrentKey::overlaps`] rather
//! than equality. Equality is stricter and would treat the same torrent as two.

use crate::EngineError;

const V1_LEN: usize = 20;
const V2_LEN: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TorrentKey {
    v1: Option<[u8; V1_LEN]>,
    v2: Option<[u8; V2_LEN]>,
}

impl TorrentKey {
    pub fn from_v1(v1: [u8; V1_LEN]) -> TorrentKey {
        TorrentKey {
            v1: Some(v1),
            v2: None,
        }
    }

    pub fn from_v2(v2: [u8; V2_LEN]) -> TorrentKey {
        TorrentKey {
            v1: None,
            v2: Some(v2),
        }
    }

    /// Builds a key; at least one hash must be present.
    pub fn new(
        v1: Option<[u8; V1_LEN]>,
        v2: Option<[u8; V2_LEN]>,
    ) -> Result<TorrentKey, EngineError> {
        if v1.is_none() && v2.is_none() {
            return Err(EngineError::invalid_input(
                "info_hash",
                "at least one of the v1 and v2 hashes is required",
            ));
        }
        Ok(TorrentKey { v1, v2 })
    }

    pub fn v1(&self) -> Option<&[u8; V1_LEN]> {
        self.v1.as_ref()
    }

    pub fn v2(&self) -> Option<&[u8; V2_LEN]> {
        self.v2.as_ref()
    }

    /// Whether the two keys identify the same torrent through any shared hash
    /// version.
    pub fn overlaps(&self, other: &TorrentKey) -> bool {
        (self.v1.is_some() && self.v1 == other.v1) || (self.v2.is_some() && self.v2 == other.v2)
    }

    /// Parses the persisted text form: 40 hex characters for v1, 64 for v2.
    pub fn parse_hex(v1: Option<&str>, v2: Option<&str>) -> Result<TorrentKey, EngineError> {
        let v1 = v1
            .map(|text| parse_hex_bytes::<V1_LEN>("info_hash_v1", text))
            .transpose()?;
        let v2 = v2
            .map(|text| parse_hex_bytes::<V2_LEN>("info_hash_v2", text))
            .transpose()?;
        TorrentKey::new(v1, v2)
    }

    pub fn v1_hex(&self) -> Option<String> {
        self.v1.as_ref().map(|bytes| to_hex(bytes))
    }

    pub fn v2_hex(&self) -> Option<String> {
        self.v2.as_ref().map(|bytes| to_hex(bytes))
    }
}

fn parse_hex_bytes<const N: usize>(
    field: &'static str,
    text: &str,
) -> Result<[u8; N], EngineError> {
    if text.len() != N * 2 {
        return Err(EngineError::invalid_input(
            field,
            format!("must be exactly {} lowercase hexadecimal characters", N * 2),
        ));
    }
    let mut out = [0_u8; N];
    let bytes = text.as_bytes();
    for index in 0..N {
        let high = hex_value(bytes[index * 2]).ok_or_else(|| {
            EngineError::invalid_input(field, "must contain only lowercase hexadecimal characters")
        })?;
        let low = hex_value(bytes[index * 2 + 1]).ok_or_else(|| {
            EngineError::invalid_input(field, "must contain only lowercase hexadecimal characters")
        })?;
        out[index] = (high << 4) | low;
    }
    Ok(out)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1_TEXT: &str = "0123456789abcdef0123456789abcdef01234567";
    const V2_TEXT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn hybrid_keys_overlap_through_either_hash() {
        let v1 = parse_hex_bytes::<V1_LEN>("info_hash_v1", V1_TEXT).expect("v1 hex");
        let v2 = parse_hex_bytes::<V2_LEN>("info_hash_v2", V2_TEXT).expect("v2 hex");
        let by_v1 = TorrentKey::from_v1(v1);
        let by_v2 = TorrentKey::from_v2(v2);
        let hybrid = TorrentKey::new(Some(v1), Some(v2)).expect("hybrid key");

        assert!(hybrid.overlaps(&by_v1));
        assert!(hybrid.overlaps(&by_v2));
        assert!(by_v1.overlaps(&hybrid), "overlap is symmetric");
        assert!(
            !by_v1.overlaps(&by_v2),
            "different hash versions do not overlap"
        );
        assert_ne!(hybrid, by_v1, "identity is not plain equality");
    }

    #[test]
    fn a_key_requires_at_least_one_hash() {
        assert!(TorrentKey::new(None, None).is_err());
        assert!(TorrentKey::parse_hex(None, None).is_err());
    }

    #[test]
    fn hex_text_round_trips_and_rejects_bad_input() {
        let key = TorrentKey::parse_hex(Some(V1_TEXT), Some(V2_TEXT)).expect("valid hex");
        assert_eq!(key.v1_hex().as_deref(), Some(V1_TEXT));
        assert_eq!(key.v2_hex().as_deref(), Some(V2_TEXT));

        assert!(TorrentKey::parse_hex(Some("0123"), None).is_err());
        assert!(TorrentKey::parse_hex(Some(&V1_TEXT.to_uppercase()), None).is_err());
        assert!(TorrentKey::parse_hex(None, Some(V1_TEXT)).is_err());
    }
}
