//! Live preview and commit on a real libtorrent session.
//!
//! The service tests use `FakeBackend` and T6.1 drove the adapter directly.
//! This test is the missing proof that the two run together: a magnet preview
//! reaches metadata, leaves no task record and no resume data, and the commit
//! adopts the handle, honours the selection and downloads the payload.
//!
//! Everything is loopback-only: the seeder is a second session on 127.0.0.1
//! and the peer is connected explicitly, so nothing leaves the machine.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anon_engine_core::{
    AddInput, AddOptions, AdvancedOptions, CommitOptions, EngineError, EngineService,
    FileSelection, PreviewStart, SessionLimits, TorrentEngine, TorrentLimits, TorrentState,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};

const DEADLINE: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(100);

/// Resume files written below `root`; empty when the directory does not exist.
fn resume_files(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root.join("resume"))
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn preview_commit_downloads_and_writes_resume_only_for_the_task() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let run = common::temp_dir("preview-commit");
    let state_dir = run.join("state");

    // ---- seeder: the fixture payload already exists, so selecting both files
    // makes the torrent a seed.
    let seeder_backend =
        LibtorrentBackend::start(SessionConfig::loopback()).expect("seeder session");
    let seeder_probe = seeder_backend.clone();
    let seeder = EngineService::open(
        seeder_backend,
        run.join("seed-state"),
        SessionLimits::unlimited(),
    )
    .await
    .expect("seed engine");
    let seed_task = seeder
        .add(
            AddInput::TorrentFile(torrent_path.clone()),
            AddOptions::at(fixture.join("seed")),
        )
        .await
        .expect("seed add");
    seeder
        .set_selection(
            &seed_task.task_id,
            FileSelection {
                selected: vec![0, 1],
            },
        )
        .await
        .expect("seed selection");
    let started = Instant::now();
    loop {
        let snapshot = seeder.snapshot().await.expect("seed snapshot");
        if matches!(
            &snapshot.tasks[0].state,
            TorrentState::Seeding | TorrentState::Finished
        ) {
            break;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the seed never became ready (state {:?})",
            snapshot.tasks[0].state
        );
        tokio::time::sleep(POLL).await;
    }
    let port_started = Instant::now();
    let port = loop {
        let port = seeder_probe.listen_port().await.expect("listen port");
        if port != 0 {
            break port;
        }
        assert!(port_started.elapsed() < DEADLINE, "the seed never listened");
        tokio::time::sleep(POLL).await;
    };

    let params =
        rbtorrent::AddTorrentParams::from_torrent_file(&torrent_path).expect("fixture torrent");
    let magnet = params.make_magnet_uri().expect("magnet uri");
    assert!(
        !magnet.contains("&tr="),
        "the fixture magnet must be trackerless"
    );

    // ---- downloader: resume data is enabled on purpose, so the test can prove
    // that a preview writes none.
    let backend =
        LibtorrentBackend::start(SessionConfig::loopback().with_resume_dir(state_dir.clone()))
            .expect("downloader session");
    let probe = backend.clone();
    let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
        .await
        .expect("open");
    let PreviewStart::Started(preview_id) = engine
        .start_preview(AddInput::Magnet(magnet.clone()), run.join("preview"))
        .await
        .expect("preview")
    else {
        panic!("expected a new preview");
    };
    probe
        .connect_peer(&preview_id, SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .expect("connect the seed");

    let started = Instant::now();
    loop {
        let status = engine
            .preview_status(&preview_id)
            .await
            .expect("preview status");
        if status.files.len() == 2 {
            assert_eq!(
                status.downloaded_bytes, 0,
                "a preview must not download payload"
            );
            break;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the preview never received metadata"
        );
        tokio::time::sleep(POLL).await;
    }
    assert!(
        engine.snapshot().await.expect("snapshot").tasks.is_empty(),
        "a preview must not be stored as a task"
    );
    assert!(
        resume_files(&state_dir).is_empty(),
        "a preview must not write resume data"
    );
    let store = fs::read_to_string(state_dir.join("tasks.json")).unwrap_or_default();
    assert!(
        !store.contains(&preview_id.to_string()),
        "a preview must not be persisted: {store}"
    );

    // ---- cancel: the engine drops the handle and nothing is left to restore.
    engine
        .cancel_preview(&preview_id)
        .await
        .expect("cancel preview");
    assert!(matches!(
        engine.preview_status(&preview_id).await,
        Err(EngineError::NotFound { .. })
    ));
    assert!(
        resume_files(&state_dir).is_empty(),
        "cancelling a preview must not leave resume data"
    );

    // ---- second preview, then commit through adoption.
    let PreviewStart::Started(task_id) = engine
        .start_preview(AddInput::Magnet(magnet), run.join("preview-2"))
        .await
        .expect("second preview")
    else {
        panic!("expected a new preview after a cancel");
    };
    probe
        .connect_peer(&task_id, SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .expect("connect the seed again");
    let started = Instant::now();
    loop {
        let status = engine
            .preview_status(&task_id)
            .await
            .expect("preview status");
        if status.files.len() == 2 {
            break;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the second preview never received metadata"
        );
        tokio::time::sleep(POLL).await;
    }

    let outcome = engine
        .commit_preview(
            &task_id,
            CommitOptions {
                save_path: None,
                selected: vec![0],
                paused: false,
                advanced: AdvancedOptions::default(),
                trackers: None,
                // High enough not to slow the loopback transfer, low enough
                // to prove the dialog caps reached the real handle.
                limits: TorrentLimits::new(8 * 1024 * 1024, 1024 * 1024).expect("limits"),
            },
        )
        .await
        .expect("commit");
    assert_eq!(outcome.task_id, task_id);
    assert!(!outcome.is_duplicate);

    let started = Instant::now();
    loop {
        let snapshot = engine
            .snapshot_for(Some(&task_id))
            .await
            .expect("snapshot");
        assert_eq!(
            snapshot.tasks.len(),
            1,
            "commit must leave exactly one task"
        );
        let task = &snapshot.tasks[0];
        assert_eq!(task.task_id, task_id);
        assert_eq!(
            task.limits,
            TorrentLimits::new(8 * 1024 * 1024, 1024 * 1024).expect("limits"),
            "limits chosen at commit must stay on the task"
        );
        if task.wanted_bytes > 0 && task.wanted_done_bytes == task.wanted_bytes {
            assert_eq!(
                task.wanted_bytes, 4_194_304,
                "the first fixture file is the only one wanted"
            );
            assert!(task.files[0].selected, "the committed selection was lost");
            assert!(task.downloaded_bytes > 0, "the payload must arrive");
            break;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the committed task never downloaded its file"
        );
        tokio::time::sleep(POLL).await;
    }

    engine.shutdown().await.expect("shutdown");
    let resume = resume_files(&state_dir);
    assert_eq!(
        resume.len(),
        1,
        "the committed task must write exactly one resume file: {resume:?}"
    );
    let size = fs::metadata(&resume[0]).expect("resume size").len();
    assert!(size > 0, "the resume file is empty");
    assert_eq!(
        resume[0].extension().and_then(|ext| ext.to_str()),
        Some("fastresume")
    );

    seeder.shutdown().await.expect("seed shutdown");
    let _ = fs::remove_dir_all(&run);
}
