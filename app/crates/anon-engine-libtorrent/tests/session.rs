//! Session-level tests on a real libtorrent session, without the network.

mod common;

use std::fs;

use anon_engine_core::{
    AddInput, AddOptions, EngineError, EngineService, SessionLimits, TorrentEngine, TorrentState,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};

/// A trackerless magnet whose infohash nobody serves. DHT and LSD are off in
/// the loopback config, so the torrent can only ever wait for metadata.
const UNREACHABLE_MAGNET: &str =
    "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=cancel-add-test";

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

/// The v0.1 acceptance criterion: a magnet with no peers stays in
/// `FetchingMetadata` and the user can still cancel it.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_add_on_a_magnet_without_peers_leaves_no_task() {
    let run = common::temp_dir("cancel");
    let download_root = run.join("download");
    fs::create_dir_all(&download_root).expect("download root");
    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("session");
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open");

    let outcome = engine
        .add(
            AddInput::Magnet(UNREACHABLE_MAGNET.to_owned()),
            AddOptions {
                save_path: download_root,
            },
        )
        .await
        .expect("add");
    let snapshot = engine.snapshot().await.expect("snapshot");
    assert_eq!(snapshot.tasks.len(), 1);
    assert_eq!(
        snapshot.tasks[0].state,
        TorrentState::FetchingMetadata,
        "a magnet without peers must wait for metadata"
    );
    assert_eq!(
        snapshot.tasks[0].wanted_bytes, 0,
        "nothing is wanted before the metadata and a selection"
    );
    assert_eq!(
        snapshot.tasks[0].total_bytes, 0,
        "the torrent size is unknown before the metadata"
    );
    assert_eq!(snapshot.tasks[0].progress(), None);

    engine
        .cancel_add(&outcome.task_id)
        .await
        .expect("cancel_add on a magnet without peers");

    let after = engine.snapshot().await.expect("snapshot after cancel");
    assert!(
        after.tasks.is_empty(),
        "the cancelled task must leave no record"
    );
    // The engine side must be gone too, not just the record on disk.
    assert!(
        matches!(
            engine.pause(&outcome.task_id).await,
            Err(EngineError::NotFound { .. })
        ),
        "the cancelled torrent is still attached to the session"
    );

    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}

/// Closing and reopening must attach the stored task again, not leave it
/// `NotRunning`, and the `.torrent` copy in the state directory is what makes
/// that independent of the file the user picked.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_reattaches_the_task_with_its_files() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let original_len = fs::metadata(&torrent_path).expect("fixture size").len();
    let run = common::temp_dir("restore");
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
        engine.shutdown().await.expect("shutdown");
        outcome.task_id
    };

    // The copy lives below the state directory and the record points at it.
    let torrents_dir = state_dir.join("torrents");
    let copies: Vec<_> = fs::read_dir(&torrents_dir)
        .expect("torrents dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    assert_eq!(copies.len(), 1, "exactly one .torrent copy");
    assert_eq!(
        fs::metadata(&copies[0]).expect("copy size").len(),
        original_len
    );
    let store = fs::read_to_string(state_dir.join("tasks.json")).expect("tasks.json");
    assert!(
        store.contains("torrents"),
        "the record must point at the copy: {store}"
    );

    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("second session");
    let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
        .await
        .expect("reopen");
    let before = engine.snapshot().await.expect("snapshot before restore");
    assert_eq!(before.tasks[0].state, TorrentState::NotRunning);

    let failures = engine.restore().await;
    assert!(failures.is_empty(), "restore failures: {failures:?}");
    let after = engine.snapshot().await.expect("snapshot after restore");
    assert_eq!(after.tasks.len(), 1);
    assert_eq!(after.tasks[0].task_id, task_id);
    assert_ne!(
        after.tasks[0].state,
        TorrentState::NotRunning,
        "a restored task must be attached to the session"
    );
    assert_eq!(
        after.tasks[0].files.len(),
        2,
        "metadata must be known again after the restart"
    );
    assert_eq!(after.tasks[0].wanted_bytes, 0);

    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}
