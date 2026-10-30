//! Headless acceptance test: a trackerless magnet from the existing PoC
//! fixture reaches `FetchingMetadata`, receives metadata from a local seed,
//! lists both files, and downloads no payload before a file is selected.
//!
//! Both sessions are loopback-only (DHT, LSD, UPnP, NAT-PMP and uTP disabled)
//! and the peer is connected explicitly, so the test never touches the network
//! beyond localhost.

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anon_engine_core::{
    AddInput, AddOptions, EngineEventKind, EngineService, FileEntry, FileSelection, SessionLimits,
    Snapshot, TaskId, TorrentEngine, TorrentSnapshot, TorrentState,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};
use rbtorrent::AddTorrentParams;
use tokio::time::sleep;

const FIXTURE: &str = "poc/libtorrent/fixtures/t03-20261030T145923224-9004";
const POLL: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(30);

fn project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("could not resolve the project root")
}

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let mut path = std::env::temp_dir();
    path.push(format!(
        "anon-headless-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("could not create a temporary directory");
    path
}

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
    let root = project_root();
    let fixture = root.join(FIXTURE);
    let torrent_path = fixture.join("fixture.torrent");
    assert!(
        torrent_path.is_file(),
        "missing fixture torrent: {}",
        torrent_path.display()
    );
    assert!(
        fixture.join("seed/bundle/file-a.bin").is_file(),
        "missing fixture payload under {}",
        fixture.display()
    );

    let run = temp_dir("magnet");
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
            AddOptions {
                save_path: fixture.join("seed"),
            },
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
            AddOptions {
                save_path: download_root.clone(),
            },
        )
        .await
        .expect("magnet add");
    assert!(!outcome.is_duplicate);

    let before_peer = downloader.snapshot().await.expect("snapshot");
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

    // ---- no payload before selection, observed over three seconds.
    let before = downloader.snapshot().await.expect("snapshot");
    let downloaded_before = task_snapshot(&before, &outcome.task_id).downloaded_bytes;
    assert_eq!(downloaded_before, 0, "payload arrived before selection");

    sleep(Duration::from_secs(3)).await;

    let after = downloader.snapshot().await.expect("snapshot");
    let task = task_snapshot(&after, &outcome.task_id);
    assert_eq!(task.downloaded_bytes, 0, "payload arrived before selection");
    assert!(
        task.files.iter().all(|file| !file.selected),
        "selection changed without a command"
    );
    println!(
        "HEADLESS_BEFORE_SELECTION: payload_bytes={} files={} state={:?}",
        task.downloaded_bytes,
        task.files.len(),
        task.state
    );

    downloader.shutdown().await.expect("downloader shutdown");
    seeder.shutdown().await.expect("seeder shutdown");
    let _ = fs::remove_dir_all(&run);
}
