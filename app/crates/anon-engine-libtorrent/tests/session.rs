//! Smoke test on a real libtorrent session: starting, limits, snapshot and
//! shutdown. No torrent is added and no network peer is contacted.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anon_engine_core::{EngineService, SessionLimits, TorrentEngine};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let mut path = std::env::temp_dir();
    path.push(format!(
        "anon-adapter-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("could not create a temporary directory");
    path
}

#[tokio::test]
async fn a_session_starts_answers_commands_and_stops() {
    let dir = temp_dir("smoke");
    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("start the session");

    let limits = SessionLimits::new(256 * 1024, 0).expect("valid limits");
    let engine = EngineService::open(backend, &dir, limits)
        .await
        .expect("open the engine");

    let snapshot = engine.snapshot().await.expect("snapshot");
    assert!(snapshot.tasks.is_empty());
    assert_eq!(snapshot.limits, limits);

    engine
        .set_session_limits(SessionLimits::unlimited())
        .await
        .expect("apply limits");
    assert_eq!(
        engine.snapshot().await.expect("snapshot").limits,
        SessionLimits::unlimited()
    );

    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&dir);
}
