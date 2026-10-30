//! Session-level tests on a real libtorrent session, without the network.

mod common;

use std::fs;

use anon_engine_core::{
    AddInput, AddOptions, EngineService, SessionLimits, TorrentEngine, TorrentState,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};

#[tokio::test(flavor = "multi_thread")]
async fn a_session_opens_and_accepts_new_limits() {
    let run = common::temp_dir("session");
    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("session");
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open");

    let snapshot = engine.snapshot().await.expect("snapshot");
    assert!(snapshot.tasks.is_empty());
    assert_eq!(snapshot.limits, SessionLimits::unlimited());

    let limits = SessionLimits::new(262_144, 262_144).expect("limits");
    engine.set_session_limits(limits).await.expect("set limits");
    assert_eq!(
        engine.snapshot().await.expect("snapshot").limits,
        limits,
        "limits are reported back"
    );

    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_restored_from_disk_is_not_running() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let run = common::temp_dir("restart");
    let state_dir = run.join("state");

    let task_id = {
        let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("first session");
        let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
            .await
            .expect("open");
        let outcome = engine
            .add(
                AddInput::TorrentFile(torrent_path.clone()),
                AddOptions {
                    save_path: run.join("download"),
                },
            )
            .await
            .expect("add");
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks.len(), 1);
        assert_ne!(
            snapshot.tasks[0].state,
            TorrentState::NotRunning,
            "a task the engine accepted must not look restored"
        );
        engine.shutdown().await.expect("shutdown");
        outcome.task_id
    };

    // A fresh session over the same state directory: the record is there, the
    // engine knows nothing about the torrent.
    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("second session");
    let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
        .await
        .expect("reopen");
    let snapshot = engine.snapshot().await.expect("snapshot after restart");
    assert_eq!(snapshot.tasks.len(), 1, "the task must survive the restart");
    assert_eq!(snapshot.tasks[0].task_id, task_id);
    assert_eq!(snapshot.tasks[0].state, TorrentState::NotRunning);
    assert!(snapshot.tasks[0].files.is_empty());

    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}
