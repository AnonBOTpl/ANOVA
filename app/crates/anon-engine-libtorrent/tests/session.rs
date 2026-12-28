//! Session-level tests on a real libtorrent session, without the network.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anon_engine_core::{
    AddInput, AddOptions, AdvancedOptions, EngineError, EngineService, FileSelection,
    SessionLimits, TorrentEngine, TorrentState,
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
async fn recheck_and_reannounce_work_on_an_attached_torrent() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let run = common::temp_dir("maintenance");
    let download_root = run.join("download");
    fs::create_dir_all(&download_root).expect("download root");

    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("session");
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open");
    let outcome = engine
        .add(
            AddInput::TorrentFile(torrent_path),
            AddOptions::at(download_root),
        )
        .await
        .expect("add");
    let before = engine
        .snapshot_for(Some(&outcome.task_id))
        .await
        .expect("snapshot");
    assert_eq!(before.tasks.len(), 1);
    assert!(!before.tasks[0].files.is_empty());

    engine.recheck(&outcome.task_id).await.expect("recheck");
    engine
        .reannounce(&outcome.task_id)
        .await
        .expect("reannounce");

    let after = engine
        .snapshot_for(Some(&outcome.task_id))
        .await
        .expect("snapshot after");
    assert_eq!(after.tasks.len(), 1);
    assert!(!after.tasks[0].files.is_empty());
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
                AddOptions::at(run.join("download")),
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
            AddOptions::at(download_root),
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
                AddOptions::at(run.join("download")),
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
    let after = engine
        .snapshot_for(Some(&task_id))
        .await
        .expect("snapshot after restore");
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

/// A task restored from disk but never attached must still be removable; it
/// used to fail with `NotFound` and stay in the list forever.
#[tokio::test(flavor = "multi_thread")]
async fn remove_drops_a_task_that_is_not_attached() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let run = common::temp_dir("remove-detached");
    let state_dir = run.join("state");

    let task_id = {
        let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("first session");
        let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
            .await
            .expect("open");
        let outcome = engine
            .add(
                AddInput::TorrentFile(fixture.join("fixture.torrent")),
                AddOptions::at(run.join("download")),
            )
            .await
            .expect("add");
        engine.shutdown().await.expect("shutdown");
        outcome.task_id
    };

    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("second session");
    let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
        .await
        .expect("reopen");
    assert_eq!(
        engine.snapshot().await.expect("snapshot").tasks[0].state,
        TorrentState::NotRunning
    );

    engine
        .remove(&task_id, false)
        .await
        .expect("a detached task must be removable");
    assert!(engine.snapshot().await.expect("snapshot").tasks.is_empty());
    let copies = fs::read_dir(state_dir.join("torrents"))
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(copies, 0, "the .torrent copy outlived the task");

    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}

/// A magnet has no file list when it is re-added, so the saved selection can
/// only be applied when the metadata arrives; it used to be lost silently.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_restores_the_selection_of_a_magnet() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let run = common::temp_dir("magnet-selection");
    let state_dir = run.join("state");

    let seeder_backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("seed");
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
            snapshot.tasks[0].state,
            TorrentState::Seeding | TorrentState::Finished
        ) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "seed not ready"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let port = loop {
        let port = seeder_probe.listen_port().await.expect("listen port");
        if port != 0 {
            break port;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };

    let params = rbtorrent::AddTorrentParams::from_torrent_file(&torrent_path).expect("fixture");
    let magnet = params.make_magnet_uri().expect("magnet");

    {
        let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("downloader");
        let probe = backend.clone();
        let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
            .await
            .expect("open");
        let outcome = engine
            .add(
                AddInput::Magnet(magnet),
                AddOptions::at(run.join("download")),
            )
            .await
            .expect("add");
        probe
            .connect_peer(&outcome.task_id, SocketAddr::from(([127, 0, 0, 1], port)))
            .await
            .expect("connect");
        let started = Instant::now();
        loop {
            if engine.files(&outcome.task_id).await.expect("files").len() == 2 {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "metadata never arrived"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        engine
            .set_selection(&outcome.task_id, FileSelection { selected: vec![0] })
            .await
            .expect("selection");
        assert_eq!(
            engine.snapshot().await.expect("snapshot").tasks[0].wanted_bytes,
            4_194_304
        );
        engine.shutdown().await.expect("shutdown");
    }

    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("second downloader");
    let probe = backend.clone();
    let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
        .await
        .expect("reopen");
    let failures = engine.restore().await;
    assert!(failures.is_empty(), "restore failures: {failures:?}");
    let task_id = engine.snapshot().await.expect("snapshot").tasks[0]
        .task_id
        .clone();
    probe
        .connect_peer(&task_id, SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .expect("reconnect");

    let started = Instant::now();
    loop {
        let snapshot = engine
            .snapshot_for(Some(&task_id))
            .await
            .expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.files.len() == 2 {
            assert!(
                task.files[0].selected,
                "the saved selection was not restored"
            );
            assert_eq!(
                task.wanted_bytes, 4_194_304,
                "wanted size must match the saved selection"
            );
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "metadata never came back"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    engine.shutdown().await.expect("shutdown");
    seeder.shutdown().await.expect("seed shutdown");
    let _ = fs::remove_dir_all(&run);
}

/// Criterion 5: after a restart libtorrent must already know the pieces it
/// downloaded, instead of fetching them from a peer again.
///
/// The payload is allowed to finish before the shutdown on purpose. Closing the
/// session while the last piece is still in flight makes libtorrent save resume
/// data whose have-bitmap under-reports the verified pieces (measured: 0/24 with
/// 15 pieces on disk), and the restarted session then waits for a peer that this
/// test never connects. That is an engine-side quirk, not something the adapter
/// can correct; the assertion below still proves the point that matters, because
/// no peer exists after the restart, so a reported `wanted_done_bytes > 0` can
/// only come from the pieces libtorrent knew about on its own.
#[tokio::test(flavor = "multi_thread")]
async fn native_resume_keeps_pieces_across_a_restart() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let run = common::temp_dir("native-resume");
    let state_dir = run.join("state");

    let seeder_backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("seed");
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
            snapshot.tasks[0].state,
            TorrentState::Seeding | TorrentState::Finished
        ) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "seed not ready"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let port = loop {
        let port = seeder_probe.listen_port().await.expect("listen port");
        if port != 0 {
            break port;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };

    {
        let backend =
            LibtorrentBackend::start(SessionConfig::loopback().with_resume_dir(state_dir.clone()))
                .expect("downloader");
        let probe = backend.clone();
        let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
            .await
            .expect("open");
        let outcome = engine
            .add(
                AddInput::TorrentFile(torrent_path.clone()),
                AddOptions::at(run.join("download")),
            )
            .await
            .expect("add");
        engine
            .set_selection(&outcome.task_id, FileSelection { selected: vec![0] })
            .await
            .expect("selection");
        probe
            .connect_peer(&outcome.task_id, SocketAddr::from(([127, 0, 0, 1], port)))
            .await
            .expect("connect");
        let started = Instant::now();
        loop {
            let snapshot = engine.snapshot().await.expect("snapshot");
            let task = &snapshot.tasks[0];
            if task.wanted_done_bytes == task.wanted_bytes {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(45),
                "the payload did not finish before the restart"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        engine.shutdown().await.expect("shutdown");
    }

    let resume_dir = state_dir.join("resume");
    let files: Vec<_> = fs::read_dir(&resume_dir)
        .expect("resume data must exist after shutdown")
        .filter_map(|entry| entry.ok())
        .collect();
    assert!(!files.is_empty(), "no resume file was written");
    for entry in &files {
        let size = fs::metadata(entry.path()).expect("resume size").len();
        assert!(size > 0, "empty resume file: {}", entry.path().display());
    }

    let backend =
        LibtorrentBackend::start(SessionConfig::loopback().with_resume_dir(state_dir.clone()))
            .expect("second downloader");
    let engine = EngineService::open(backend, &state_dir, SessionLimits::unlimited())
        .await
        .expect("reopen");
    let failures = engine.restore().await;
    assert!(failures.is_empty(), "restore failures: {failures:?}");

    let task_id = engine.snapshot().await.expect("snapshot").tasks[0]
        .task_id
        .clone();
    let started = Instant::now();
    loop {
        let snapshot = engine
            .snapshot_for(Some(&task_id))
            .await
            .expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.wanted_done_bytes > 0 {
            assert!(
                task.files[0].selected,
                "the saved selection was not restored"
            );
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "native resume did not restore the pieces"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    engine.shutdown().await.expect("shutdown");
    seeder.shutdown().await.expect("seed shutdown");
    let _ = fs::remove_dir_all(&run);
}

/// The dialog commits a selection and a pause intent in one add. Both must be
/// durable and the payload must stay at zero until the user resumes.
#[tokio::test(flavor = "multi_thread")]
async fn a_paused_add_keeps_the_selected_files_idle() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let run = common::temp_dir("paused-add");

    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("session");
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open");
    let outcome = engine
        .add(
            AddInput::TorrentFile(torrent_path),
            AddOptions {
                save_path: fixture.join("seed"),
                selected: vec![0, 1],
                paused: true,
                advanced: AdvancedOptions::default(),
            },
        )
        .await
        .expect("paused add");

    let snapshot = engine.snapshot().await.expect("snapshot");
    let task = snapshot
        .tasks
        .iter()
        .find(|task| task.task_id == outcome.task_id)
        .expect("task");
    assert!(task.paused, "the pause intent must be persisted");
    assert_eq!(task.state, TorrentState::Paused);
    assert_eq!(task.downloaded_bytes, 0, "a paused add must not transfer");

    tokio::time::sleep(Duration::from_millis(1500)).await;
    let after = engine.snapshot().await.expect("snapshot");
    let task = after
        .tasks
        .iter()
        .find(|task| task.task_id == outcome.task_id)
        .expect("task");
    assert_eq!(task.downloaded_bytes, 0, "payload moved while paused");

    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}

/// The dialog may start with one folder, then the user changes their mind.
/// A running task must accept a new selection in both directions: the second
/// file joins the wanted set and starts downloading, then leaves it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_task_accepts_a_new_selection_in_both_directions() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let run = common::temp_dir("selection-change");

    let seeder_backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("seed");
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
            started.elapsed() < Duration::from_secs(30),
            "seed not ready"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let port_started = Instant::now();
    let port = loop {
        let port = seeder_probe.listen_port().await.expect("listen port");
        if port != 0 {
            break port;
        }
        assert!(
            port_started.elapsed() < Duration::from_secs(30),
            "seed never listened"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };

    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("downloader");
    let probe = backend.clone();
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open");
    // The fixture transfers in milliseconds on loopback. A limit leaves time
    // to deselect the second file while it is still being downloaded.
    engine
        .set_session_limits(SessionLimits::new(524_288, 524_288).expect("limits"))
        .await
        .expect("slow the transfer down");
    let outcome = engine
        .add(
            AddInput::TorrentFile(torrent_path),
            AddOptions {
                save_path: run.join("download"),
                selected: vec![0],
                paused: false,
                advanced: AdvancedOptions::default(),
            },
        )
        .await
        .expect("add with one file");
    probe
        .connect_peer(&outcome.task_id, SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .expect("connect");

    let started = Instant::now();
    let sizes: Vec<u64> = loop {
        let files = engine.files(&outcome.task_id).await.expect("files");
        // The file list can be readable before the metadata alert applies the
        // selection saved by `add`, so wait for the effect, not the list.
        if files.len() == 2 && files[0].selected {
            assert!(!files[1].selected, "the second file must stay out");
            break files.into_iter().map(|file| file.size).collect();
        }
        assert!(started.elapsed() < Duration::from_secs(30), "no metadata");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let first = sizes[0];
    let both = sizes[0] + sizes[1];

    let started = Instant::now();
    loop {
        let snapshot = engine.snapshot().await.expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.wanted_bytes == first && task.wanted_done_bytes == first {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(45),
            "the first file did not finish (wanted {} done {})",
            task.wanted_bytes,
            task.wanted_done_bytes
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Later, ask for the second file too: it must join the wanted set and start.
    engine
        .set_selection(
            &outcome.task_id,
            FileSelection {
                selected: vec![0, 1],
            },
        )
        .await
        .expect("select the second file");
    let started = Instant::now();
    loop {
        let snapshot = engine
            .snapshot_for(Some(&outcome.task_id))
            .await
            .expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.wanted_bytes == both && task.files.iter().all(|file| file.selected) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the second file never became wanted (wanted {} of {both})",
            task.wanted_bytes
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Stop it while it is still in flight. Once every file is complete the
    // torrent is a seed, and libtorrent forgets file priorities then (see
    // `total_wanted` in torrent_status.hpp), so a completed file cannot be
    // un-wanted anymore.
    let started = Instant::now();
    loop {
        let snapshot = engine.snapshot().await.expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.wanted_done_bytes > first && task.wanted_done_bytes < both {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the second file never started downloading"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // And back: deselecting it must drop it from the wanted set.
    engine
        .set_selection(&outcome.task_id, FileSelection { selected: vec![0] })
        .await
        .expect("deselect the second file");
    let started = Instant::now();
    loop {
        let snapshot = engine
            .snapshot_for(Some(&outcome.task_id))
            .await
            .expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.wanted_bytes == first && !task.files[1].selected {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the second file stayed wanted (wanted {} of {first})",
            task.wanted_bytes
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    engine.shutdown().await.expect("shutdown");
    seeder.shutdown().await.expect("seed shutdown");
    let _ = fs::remove_dir_all(&run);
}
