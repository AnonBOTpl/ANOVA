//! Moving a task's data to another directory, on a real libtorrent
//! session over loopback only.
//!
//! The fixture payload is copied into a fresh download directory, so the
//! task seeds from data this test owns. A conflicting destination must
//! fail without touching the original, a real move must land byte-for-byte
//! at the new directory, and a restart must restore the task from there.

mod common;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use anon_engine_core::{
    AddInput, AddOptions, EngineError, EngineService, FileSelection, SessionLimits, TorrentEngine,
    TorrentState,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};
use tokio::time::sleep;

const POLL: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(60);

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create copy target");
    for entry in fs::read_dir(from).expect("read copy source") {
        let entry = entry.expect("copy entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("entry type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy file");
        }
    }
}

async fn wait_seeding(engine: &EngineService<LibtorrentBackend>, what: &str) {
    let started = Instant::now();
    loop {
        let snapshot = engine.snapshot().await.expect("snapshot");
        let task = &snapshot.tasks[0];
        if matches!(task.state, TorrentState::Seeding | TorrentState::Finished)
            && task.wanted_bytes > 0
            && task.wanted_done_bytes == task.wanted_bytes
        {
            return;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "{what}: the task never settled to seeding (state {:?}, wanted {}/{})",
            task.state,
            task.wanted_done_bytes,
            task.wanted_bytes
        );
        sleep(POLL).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_data_lands_at_the_new_directory_and_survives_a_restart() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let run = common::temp_dir("move-storage");
    let download_root = run.join("download");
    let state_dir = run.join("state");
    // The task's own copy of the payload; the fixture itself is never moved.
    copy_tree(&fixture.join("seed/bundle"), &download_root.join("bundle"));
    let original_a = fs::read(download_root.join("bundle/file-a.bin")).expect("payload a");
    let original_b = fs::read(download_root.join("bundle/file-b.bin")).expect("payload b");

    let backend =
        LibtorrentBackend::start(SessionConfig::loopback().with_resume_dir(state_dir.clone()))
            .expect("backend");
    let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
        .await
        .expect("open");
    let outcome = engine
        .add(
            AddInput::TorrentFile(torrent_path.clone()),
            AddOptions::at(download_root.clone()),
        )
        .await
        .expect("add");
    engine
        .set_selection(
            &outcome.task_id,
            FileSelection {
                selected: vec![0, 1],
            },
        )
        .await
        .expect("selection");
    // Active (not paused) and complete: the move has to pause it
    // transiently and resume it afterwards.
    wait_seeding(&engine, "before the move").await;

    // A destination that already holds a `bundle` is refused, and the
    // original data and record stay exactly as they were.
    let conflict = run.join("conflict");
    fs::create_dir_all(conflict.join("bundle")).expect("conflict bundle");
    fs::write(conflict.join("bundle/keep.txt"), b"keep").expect("sentinel");
    let refused = engine.move_task(&outcome.task_id, conflict.clone()).await;
    assert!(
        matches!(refused, Err(EngineError::InvalidInput { .. })),
        "an existing destination must be refused, got {refused:?}"
    );
    assert_eq!(
        fs::read(conflict.join("bundle/keep.txt")).expect("sentinel"),
        b"keep",
        "the conflicting destination was overwritten"
    );
    assert_eq!(
        fs::read(download_root.join("bundle/file-a.bin")).expect("original stays"),
        original_a,
        "a refused move touched the original data"
    );
    let snapshot = engine.snapshot().await.expect("snapshot");
    assert_eq!(
        snapshot.tasks[0].save_path,
        download_root.to_string_lossy(),
        "a refused move changed the record"
    );
    assert_eq!(snapshot.tasks[0].moving_to, None);
    assert!(!snapshot.tasks[0].paused);

    // The real move, to a directory that does not exist yet.
    let archive = run.join("archive");
    engine
        .move_task(&outcome.task_id, archive.clone())
        .await
        .expect("move");
    assert_eq!(
        fs::read(archive.join("bundle/file-a.bin")).expect("moved a"),
        original_a,
        "file-a did not arrive byte-for-byte"
    );
    assert_eq!(
        fs::read(archive.join("bundle/file-b.bin")).expect("moved b"),
        original_b,
        "file-b did not arrive byte-for-byte"
    );
    assert!(
        !download_root.join("bundle/file-a.bin").exists(),
        "the data was copied instead of moved"
    );
    let snapshot = engine.snapshot().await.expect("snapshot");
    assert_eq!(snapshot.tasks[0].save_path, archive.to_string_lossy());
    assert_eq!(snapshot.tasks[0].moving_to, None);
    assert!(!snapshot.tasks[0].paused, "the task resumed after the move");
    assert!(
        snapshot
            .activity
            .iter()
            .any(|event| event.message.starts_with("Przeniesiono dane do")),
        "the finished move is in the activity log: {:?}",
        snapshot.activity
    );
    wait_seeding(&engine, "after the move").await;
    engine.shutdown().await.expect("shutdown");

    // Restart: the record and the resume data must agree on the new
    // directory, so the task comes back seeding without a re-download.
    let backend =
        LibtorrentBackend::start(SessionConfig::loopback().with_resume_dir(state_dir.clone()))
            .expect("second backend");
    let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
        .await
        .expect("reopen");
    let failures = engine.restore().await;
    assert!(failures.is_empty(), "restore failures: {failures:?}");
    let snapshot = engine.snapshot().await.expect("snapshot");
    assert_eq!(
        snapshot.tasks[0].save_path,
        archive.to_string_lossy(),
        "the new directory was not durable"
    );
    wait_seeding(&engine, "after the restart").await;
    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_magnet_without_metadata_cannot_move() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let params = rbtorrent::AddTorrentParams::from_torrent_file(&torrent_path).expect("fixture");
    let magnet = params.make_magnet_uri().expect("magnet");
    let run = common::temp_dir("move-magnet");

    // Loopback with no peer connected: metadata never arrives.
    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("backend");
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open");
    let outcome = engine
        .add(
            AddInput::Magnet(magnet),
            AddOptions::at(run.join("download")),
        )
        .await
        .expect("add");
    assert!(
        engine
            .files(&outcome.task_id)
            .await
            .expect("files")
            .is_empty(),
        "no peer is connected, so there must be no metadata"
    );
    match engine
        .move_task(&outcome.task_id, run.join("archive"))
        .await
    {
        Err(EngineError::InvalidState { operation, .. }) => assert_eq!(operation, "move_task"),
        other => panic!("expected invalid state, got {other:?}"),
    }
    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}
