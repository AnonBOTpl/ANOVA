//! Torrent search: the result model and the source abstraction.
//!
//! A source is anything that answers a query with torrent results: the
//! built-in Knaben index or the user's own Torznab endpoint (Jackett,
//! Prowlarr). Sources only ever return metadata; adding a result goes
//! through the normal add flow, so search never downloads anything by
//! itself. No network code lives here yet — implementations arrive with
//! their own portions.

use serde::{Deserialize, Serialize};

use std::future::Future;
use std::pin::Pin;

/// A boxed, `Send` future returning a source's answer or its own error.
pub type SearchFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<SearchResult>, SearchError>> + Send + 'a>>;

/// One torrent found by a search source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub title: String,
    /// Total size in bytes; `None` when the source does not report it.
    pub size_bytes: Option<u64>,
    pub seeders: Option<u32>,
    pub leechers: Option<u32>,
    /// Display name of the source that returned this result (e.g. "Knaben"
    /// or the user's Torznab indexer name).
    pub source: String,
    /// Magnet link, when the source provides one directly.
    pub magnet: Option<String>,
    /// Hex info-hash (v1 or v2), when known; a magnet can be built from it.
    pub info_hash: Option<String>,
    /// Category label as reported by the source, untranslated.
    pub category: Option<String>,
    /// Publication time, Unix seconds, when the source reports it.
    pub published_at: Option<i64>,
}

impl SearchResult {
    /// The magnet to add, building one from the info-hash when the source
    /// gave no link. `None` when neither is present — such a result cannot
    /// be added and the UI should say so instead of failing later.
    pub fn magnet_link(&self) -> Option<String> {
        if let Some(magnet) = &self.magnet {
            if magnet.starts_with("magnet:?") {
                return Some(magnet.clone());
            }
        }
        let hash = self.info_hash.as_deref()?.trim();
        if hash.is_empty() || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        Some(format!("magnet:?xt=urn:btih:{hash}"))
    }

    /// Whether this result carries enough to be added as a task.
    pub fn is_addable(&self) -> bool {
        self.magnet_link().is_some()
    }
}

/// A query handed to every enabled source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchQuery {
    pub text: String,
    /// Upper bound a source should respect; `0` means the source default.
    pub limit: u32,
}

impl SearchQuery {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            limit: 0,
        }
    }

    /// The trimmed query, or `None` when there is nothing to search for.
    pub fn normalized(&self) -> Option<&str> {
        let text = self.text.trim();
        if text.is_empty() { None } else { Some(text) }
    }
}

/// Why a source could not answer. Kept separate from [`crate::EngineError`]:
/// one source failing must not fail the whole search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    /// The source is not configured (no endpoint, no API key).
    NotConfigured,
    /// The source could not be reached or answered with an error status.
    Unavailable(String),
    /// The answer could not be understood.
    BadResponse(String),
}

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SearchError::NotConfigured => write!(f, "search source is not configured"),
            SearchError::Unavailable(detail) => write!(f, "search source unavailable: {detail}"),
            SearchError::BadResponse(detail) => write!(f, "bad search response: {detail}"),
        }
    }
}

impl std::error::Error for SearchError {}

/// One search backend. Implementations do their own HTTP; the engine only
/// ever sees [`SearchResult`]s.
pub trait SearchSource: Send + Sync {
    /// Stable id, e.g. `"knaben"` or `"torznab"`.
    fn id(&self) -> &str;
    /// Name shown next to results from this source.
    fn display_name(&self) -> &str;
    fn search<'a>(&'a self, query: &'a SearchQuery) -> SearchFuture<'a>;
}

/// Merges results from several sources: duplicates (same info-hash, or
/// same title and size when no hash) collapse to the entry with the most
/// seeders, and the list comes back sorted by seeders, best first.
/// Results without seeder data sink to the end, keeping their order.
pub fn merge_results(groups: Vec<Vec<SearchResult>>) -> Vec<SearchResult> {
    let mut merged: Vec<SearchResult> = Vec::new();
    for result in groups.into_iter().flatten() {
        let key = dedupe_key(&result);
        match merged.iter_mut().find(|kept| dedupe_key(kept) == key) {
            Some(kept) => {
                if result.seeders.unwrap_or(0) > kept.seeders.unwrap_or(0) {
                    *kept = result;
                }
            }
            None => merged.push(result),
        }
    }
    merged.sort_by_key(|result| std::cmp::Reverse(result.seeders));
    merged
}

fn dedupe_key(result: &SearchResult) -> String {
    match &result.info_hash {
        Some(hash) if !hash.trim().is_empty() => format!("hash:{}", hash.trim().to_lowercase()),
        _ => format!(
            "title:{}:{}",
            result.title.trim().to_lowercase(),
            result.size_bytes.unwrap_or(0)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(title: &str) -> SearchResult {
        SearchResult {
            title: title.to_owned(),
            size_bytes: Some(1_000),
            seeders: Some(10),
            leechers: Some(2),
            source: "Knaben".to_owned(),
            magnet: None,
            info_hash: None,
            category: None,
            published_at: None,
        }
    }

    #[test]
    fn magnet_comes_from_link_or_hash() {
        let mut entry = result("a");
        assert!(!entry.is_addable());
        entry.info_hash = Some("0123456789abcdef0123456789abcdef01234567".to_owned());
        assert_eq!(
            entry.magnet_link().as_deref(),
            Some("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567")
        );
        entry.magnet = Some("magnet:?xt=urn:btih:ff".to_owned());
        assert_eq!(
            entry.magnet_link().as_deref(),
            Some("magnet:?xt=urn:btih:ff")
        );
        entry.magnet = Some("https://example.invalid/x.torrent".to_owned());
        assert!(
            entry
                .magnet_link()
                .unwrap()
                .starts_with("magnet:?xt=urn:btih:0123")
        );
    }

    #[test]
    fn bad_hash_is_not_addable() {
        let mut entry = result("a");
        entry.info_hash = Some("not-a-hash".to_owned());
        assert!(!entry.is_addable());
    }

    #[test]
    fn query_normalizes_whitespace() {
        assert_eq!(SearchQuery::new("  ubuntu  ").normalized(), Some("ubuntu"));
        assert_eq!(SearchQuery::new("   ").normalized(), None);
    }

    #[test]
    fn merge_dedupes_by_hash_and_sorts_by_seeders() {
        let mut low = result("Same");
        low.info_hash = Some("AAAA".to_owned());
        low.seeders = Some(3);
        let mut high = result("Same (other source)");
        high.info_hash = Some("aaaa".to_owned());
        high.seeders = Some(50);
        high.source = "Torznab".to_owned();
        let mut other = result("Other");
        other.seeders = Some(20);
        let mut unknown = result("Unknown");
        unknown.seeders = None;

        let merged = merge_results(vec![vec![low, other], vec![high, unknown]]);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].source, "Torznab");
        assert_eq!(merged[1].title, "Other");
        assert_eq!(merged[2].title, "Unknown");
    }

    #[test]
    fn result_serializes_camel_case() {
        let json = serde_json::to_value(result("a")).expect("serialize");
        assert_eq!(json["sizeBytes"], 1_000);
        assert_eq!(json["seeders"], 10);
        assert!(json.get("infoHash").is_some());
    }
}
