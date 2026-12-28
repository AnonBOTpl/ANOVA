//! Headless acceptance test: a trackerless magnet from a PoC fixture reaches
//! `FetchingMetadata`, receives metadata from a local seed, lists both files,
//! reports `AwaitingSelection`, and downloads no payload before a file is
//! selected.
//!
//! Both sessions are loopback-only (DHT, LSD, UPnP, NAT-PMP and uTP disabled)
//! and the peer is connected explicitly, so the test never touches the network
//! beyond localhost.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anon_engine_core::{
    AddInput, AddOptions, EngineEventKind, EngineService, FileEntry, FileSelection, SessionLimits,
    Snapshot, TaskId, TorrentEngine, TorrentSnapshot, TorrentState,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};
use rbtorrent::AddTorrentParams;
use tokio::time::sleep;

const POLL: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(30);

fn task_snapshot<'a>(snapshot: &'a Snapshot, task_id: &TaskId) -> &'a TorrentSnapshot {
    snapshot
        .tasks
        .iter()
        .find(|task| &task.task_id == task_id)
        .expect("the task is in the snapshot")
}

async fn wait_for_seeding(engine: &EngineService<LibtorrentBackend>, task_id: &TaskId) {
    let started = Instant::now();
    loop {
        let snapshot = engine.snapshot().await.expect("seeder snapshot");
        let state = task_snapshot(&snapshot, task_id).state.clone();
        if matches!(state, TorrentState::Seeding | TorrentState::Finished) {
            println!("HEADLESS_SEED_READY: {state:?}");
            return;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the seed never became ready (state {state:?})"
        );
        sleep(POLL).await;
    }
}

async fn wait_for_port(backend: &LibtorrentBackend) -> u16 {
    let started = Instant::now();
    loop {
        let port = backend.listen_port().await.expect("listen port");
        if port != 0 {
            println!("HEADLESS_SEED_PORT: {port}");
            return port;
        }
        assert!(started.elapsed() < DEADLINE, "the seed never listened");
        sleep(POLL).await;
    }
}

async fn wait_for_files(
    engine: &EngineService<LibtorrentBackend>,
    task_id: &TaskId,
) -> Vec<FileEntry> {
    let started = Instant::now();
    loop {
        let files = engine.files(task_id).await.expect("file list");
        if !files.is_empty() {
            println!("HEADLESS_FILES: count={}", files.len());
            return files;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "metadata never arrived; files stayed empty"
        );
        sleep(POLL).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_magnet_reaches_the_file_list_without_downloading_payload() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");

    let run = common::temp_dir("magnet");
    let download_root = run.join("download");
    fs::create_dir_all(&download_root).expect("download root");

    // ---- seeder: the fixture files already exist, so selecting both files
    // turns the torrent into a seed.
    let seeder_backend =
        LibtorrentBackend::start(SessionConfig::loopback()).expect("seeder session");
    let seeder_probe = seeder_backend.clone();
    let seeder = EngineService::open(
        seeder_backend,
        run.join("seed-state"),
        SessionLimits::unlimited(),
    )
    .await
    .expect("seeder engine");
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
    wait_for_seeding(&seeder, &seed_task.task_id).await;
    let port = wait_for_port(&seeder_probe).await;

    // ---- downloader: a trackerless magnet with no peers until we connect one.
    let downloader_backend =
        LibtorrentBackend::start(SessionConfig::loopback()).expect("downloader session");
    let downloader_probe = downloader_backend.clone();
    let downloader = EngineService::open(
        downloader_backend,
        run.join("download-state"),
        SessionLimits::unlimited(),
    )
    .await
    .expect("downloader engine");
    let mut events = downloader.subscribe();

    let params = AddTorrentParams::from_torrent_file(&torrent_path).expect("fixture torrent");
    let magnet = params.make_magnet_uri().expect("magnet uri");
    assert!(
        !magnet.contains("&tr="),
        "the fixture magnet must be trackerless: {magnet}"
    );

    let outcome = downloader
        .add(
            AddInput::Magnet(magnet),
            AddOptions::at(download_root.clone()),
        )
        .await
        .expect("magnet add");
    assert!(!outcome.is_duplicate);

    let before_peer = downloader
        .snapshot_for(Some(&outcome.task_id))
        .await
        .expect("snapshot");
    let task = task_snapshot(&before_peer, &outcome.task_id);
    assert_eq!(
        task.state,
        TorrentState::FetchingMetadata,
        "a magnet without peers must report FetchingMetadata"
    );
    assert!(task.files.is_empty(), "no files before metadata");

    let peer = SocketAddr::from(([127, 0, 0, 1], port));
    downloader_probe
        .connect_peer(&outcome.task_id, peer)
        .await
        .expect("connect the seed");

    let files = wait_for_files(&downloader, &outcome.task_id).await;
    assert_eq!(files.len(), 2);
    println!(
        "HEADLESS_FILE_SIZES: {:?}",
        files
            .iter()
            .map(|file| (file.index, file.size))
            .collect::<Vec<_>>()
    );
    assert!(
        files.iter().all(|file| file.size > 0),
        "file sizes must come from the metadata"
    );
    assert!(
        files.iter().all(|file| !file.selected),
        "no file may be selected before the user chooses"
    );

    // The metadata alert must also reach subscribers as a domain event.
    let event = tokio::time::timeout(DEADLINE, async {
        loop {
            let event = events.recv().await.expect("event stream");
            if matches!(event.kind, EngineEventKind::MetadataReceived { .. }) {
                return event;
            }
        }
    })
    .await
    .expect("no metadata event within 30 s");
    match event.kind {
        EngineEventKind::MetadataReceived {
            task_id,
            files: event_files,
        } => {
            assert_eq!(task_id, outcome.task_id);
            assert_eq!(event_files.len(), 2);
        }
        other => panic!("unexpected event: {other:?}"),
    }

    // Metadata without a selection is not "finished": nothing was downloaded.
    let after_metadata = downloader.snapshot().await.expect("snapshot");
    assert_eq!(
        task_snapshot(&after_metadata, &outcome.task_id).state,
        TorrentState::AwaitingSelection,
        "the engine finished early; the user has not chosen anything"
    );
    let before_selection = task_snapshot(&after_metadata, &outcome.task_id);
    assert!(
        before_selection.total_bytes > 0,
        "the snapshot must carry the torrent size before a selection"
    );
    assert_eq!(
        before_selection.wanted_bytes, 0,
        "nothing is wanted before the user chooses a file"
    );
    assert_eq!(before_selection.wanted_done_bytes, 0);
    assert_eq!(
        before_selection.progress(),
        None,
        "progress of an empty selection must be unknown, not a division by zero"
    );

    // ---- no payload before selection, observed over three seconds.
    let before = downloader.snapshot().await.expect("snapshot");
    let downloaded_before = task_snapshot(&before, &outcome.task_id).downloaded_bytes;
    assert_eq!(downloaded_before, 0, "payload arrived before selection");

    sleep(Duration::from_secs(3)).await;

    let after = downloader
        .snapshot_for(Some(&outcome.task_id))
        .await
        .expect("snapshot");
    let task = task_snapshot(&after, &outcome.task_id);
    assert_eq!(task.downloaded_bytes, 0, "payload arrived before selection");
    assert_eq!(task.state, TorrentState::AwaitingSelection);
    assert_eq!(
        task.wanted_bytes, 0,
        "the wanted size grew without a selection"
    );
    assert_eq!(task.wanted_done_bytes, 0);
    assert!(
        task.files.iter().all(|file| !file.selected),
        "selection changed without a command"
    );
    println!(
        "HEADLESS_BEFORE_SELECTION: payload_bytes={} files={} total_bytes={} wanted_bytes={} wanted_done_bytes={} state={:?}",
        task.downloaded_bytes,
        task.files.len(),
        task.total_bytes,
        task.wanted_bytes,
        task.wanted_done_bytes,
        task.state
    );

    downloader.shutdown().await.expect("downloader shutdown");
    seeder.shutdown().await.expect("seeder shutdown");
    let _ = fs::remove_dir_all(&run);
}
