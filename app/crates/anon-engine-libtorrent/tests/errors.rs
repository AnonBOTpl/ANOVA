//! Criterion 6, first half: an unreadable `.torrent` is an error the window can
//! show, not a crash and not a phantom task.
//!
//! The disk-full and permission cases are covered at the shell boundary
//! (`add_to` creates the download folder before the engine sees it) and are
//! documented in `tasks.md`; libtorrent only reports a storage failure once it
//! tries to write, which needs a real full disk.

mod common;

use std::fs;

use anon_engine_core::{
    AddInput, AddOptions, EngineError, EngineService, SessionLimits, TorrentEngine,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_torrent_file_is_rejected_and_leaves_no_task() {
    let run = common::temp_dir("broken-torrent");
    let broken = run.join("broken.torrent");
    fs::write(&broken, b"this is not a bencoded torrent").expect("write");
    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("session");
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open");

    let error = engine
        .add(
            AddInput::TorrentFile(broken),
            AddOptions {
                save_path: run.join("download"),
            },
        )
        .await
        .expect_err("a broken .torrent must be rejected");
    assert!(
        matches!(
            error,
            EngineError::Engine { .. } | EngineError::InvalidInput { .. }
        ),
        "unexpected error: {error:?}"
    );

    let snapshot = engine.snapshot().await.expect("the engine still answers");
    assert!(
        snapshot.tasks.is_empty(),
        "a rejected add must leave no task: {:?}",
        snapshot.tasks
    );

    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_torrent_file_is_rejected_and_leaves_no_task() {
    let run = common::temp_dir("missing-torrent");
    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("session");
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open");

    let error = engine
        .add(
            AddInput::TorrentFile(run.join("does-not-exist.torrent")),
            AddOptions {
                save_path: run.join("download"),
            },
        )
        .await
        .expect_err("a missing file must be rejected");
    assert!(
        matches!(error, EngineError::Engine { .. }),
        "unexpected error: {error:?}"
    );
    assert!(engine.snapshot().await.expect("snapshot").tasks.is_empty());

    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}
