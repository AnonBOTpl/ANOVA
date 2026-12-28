//! T6.1 spike: can a magnet show its metadata before a durable task exists?
//!
//! This test deliberately does **not** use `EngineService` or `TaskRegistry`.
//! It drives `LibtorrentBackend` directly, so the only state that knows about
//! the preview is the session actor's `keys` map. If metadata still arrives,
//! files are readable, the handle can be selected, and cancellation leaves
//! nothing behind, then a preview/commit contract is feasible without a stored
//! record.
//!
//! Both sessions are loopback-only and the peer is connected explicitly, so
//! nothing leaves localhost. The test prints `SPIKE_*` lines for the decision
//! note; it is evidence for the spike, not a feature test.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anon_engine_core::{
    AddInput, AdvancedOptions, Backend, BackendAddRequest, BackendEvent, EngineState, TaskId,
    TorrentLimits, TorrentSource,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};
use rbtorrent::AddTorrentParams;
use tokio::sync::mpsc;
use tokio::time::sleep;

const POLL: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(30);

async fn wait_for_seeding(backend: &LibtorrentBackend, task_id: &TaskId) {
    let started = Instant::now();
    loop {
        let status = backend
            .status(task_id)
            .await
            .expect("seeder status")
            .expect("the seeder is attached");
        if matches!(status.state, EngineState::Seeding | EngineState::Finished) {
            println!("SPIKE_SEED_READY: {:?}", status.state);
            return;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the seed never became ready (state {:?})",
            status.state
        );
        sleep(POLL).await;
    }
}

async fn wait_for_port(backend: &LibtorrentBackend) -> u16 {
    let started = Instant::now();
    loop {
        let port = backend.listen_port().await.expect("listen port");
        if port != 0 {
            return port;
        }
        assert!(started.elapsed() < DEADLINE, "the seed never listened");
        sleep(POLL).await;
    }
}

async fn wait_for_files(
    backend: &LibtorrentBackend,
    task_id: &TaskId,
) -> Vec<anon_engine_core::FileEntry> {
    let started = Instant::now();
    loop {
        let files = backend.files(task_id).await.expect("file list");
        if !files.is_empty() {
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
async fn a_magnet_preview_reaches_metadata_without_a_task_record() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let run = common::temp_dir("preview-spike");

    // ---- seeder: the fixture payload already exists, so selecting both files
    // makes the torrent a seed.
    let seed_backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("seeder session");
    let seed_handle = TaskId::generate().expect("seed id");
    seed_backend
        .add(
            seed_handle.clone(),
            BackendAddRequest {
                source: TorrentSource::TorrentFile(torrent_path.to_string_lossy().into_owned()),
                save_path: fixture.join("seed").to_string_lossy().into_owned(),
                selected: vec![0, 1],
                select_all: false,
                priorities: Vec::new(),
                paused: false,
                advanced: AdvancedOptions::default(),
                limits: TorrentLimits::default(),
                trackers: None,
                preview: false,
            },
        )
        .await
        .expect("seed add");
    wait_for_seeding(&seed_backend, &seed_handle).await;
    let port = wait_for_port(&seed_backend).await;
    println!("SPIKE_SEED_PORT: {port}");

    // ---- preview: no engine, no registry, no task file. Only a TaskId in the
    // actor's in-memory key map.
    let preview_backend =
        LibtorrentBackend::start(SessionConfig::loopback()).expect("preview session");
    let (sink, mut events) = mpsc::unbounded_channel();
    preview_backend.set_event_sink(sink);

    let params = AddTorrentParams::from_torrent_file(&torrent_path).expect("fixture torrent");
    let magnet = params.make_magnet_uri().expect("magnet uri");
    assert!(
        !magnet.contains("&tr="),
        "the fixture magnet must be trackerless"
    );

    let key = preview_backend
        .identify(&AddInput::Magnet(magnet.clone()))
        .expect("identify the magnet");
    println!("SPIKE_PREVIEW_KEY: {key:?}");

    let preview_id = TaskId::generate().expect("preview id");
    let preview_started = Instant::now();
    preview_backend
        .add(
            preview_id.clone(),
            BackendAddRequest {
                source: TorrentSource::Magnet(magnet.clone()),
                save_path: run.join("preview").to_string_lossy().into_owned(),
                // Exactly what the dialog needs: metadata, but no payload.
                selected: Vec::new(),
                select_all: false,
                priorities: Vec::new(),
                paused: false,
                advanced: AdvancedOptions::default(),
                limits: TorrentLimits::default(),
                trackers: None,
                preview: false,
            },
        )
        .await
        .expect("preview add without a task record");

    let preview_status = preview_backend
        .status(&preview_id)
        .await
        .expect("preview status")
        .expect("the preview is attached");
    println!(
        "SPIKE_PREVIEW_BEFORE_PEER: state={:?} files=0 downloaded={}",
        preview_status.state, preview_status.downloaded_bytes
    );

    preview_backend
        .connect_peer(&preview_id, SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .expect("connect the seed");

    // The metadata event is the same one the dialog would listen for.
    let event_files = tokio::time::timeout(DEADLINE, async {
        loop {
            let event = events.recv().await.expect("preview event stream");
            if let BackendEvent::MetadataReceived { task_id, files } = event
                && task_id == preview_id
            {
                return files;
            }
        }
    })
    .await
    .expect("no metadata event within 30 s");
    println!(
        "SPIKE_METADATA_AFTER_MS: {}",
        preview_started.elapsed().as_millis()
    );
    assert_eq!(event_files.len(), 2, "metadata must list both files");
    assert!(
        event_files.iter().all(|file| !file.selected),
        "a preview must not select anything"
    );

    let files = wait_for_files(&preview_backend, &preview_id).await;
    assert_eq!(files.len(), 2);
    println!(
        "SPIKE_PREVIEW_FILES: {:?}",
        files
            .iter()
            .map(|file| (file.index, file.size, file.selected))
            .collect::<Vec<_>>()
    );

    // metadata does not settle the state in one step: libtorrent checks resume
    // data first. The dialog must show that progress, not assume AwaitingSelection.
    let settle_started = Instant::now();
    let mut transitions = Vec::new();
    let after_metadata = loop {
        let status = preview_backend
            .status(&preview_id)
            .await
            .expect("preview status")
            .expect("the preview is attached");
        if transitions.last() != Some(&status.state) {
            transitions.push(status.state);
        }
        assert_eq!(
            status.downloaded_bytes, 0,
            "a preview must not download payload"
        );
        if status.state == EngineState::AwaitingSelection {
            break status;
        }
        assert!(
            settle_started.elapsed() < DEADLINE,
            "the preview never settled to AwaitingSelection (state {:?})",
            status.state
        );
        sleep(POLL).await;
    };
    println!(
        "SPIKE_PREVIEW_STATES: {:?} settle_ms={}",
        transitions,
        settle_started.elapsed().as_millis()
    );
    assert!(
        after_metadata.total_bytes > 0,
        "the preview must know the torrent size"
    );
    assert_eq!(
        after_metadata.wanted_bytes, 0,
        "the preview must not want any file yet"
    );
    println!(
        "SPIKE_PREVIEW_AFTER_METADATA: state={:?} downloaded={} total={} wanted={}",
        after_metadata.state,
        after_metadata.downloaded_bytes,
        after_metadata.total_bytes,
        after_metadata.wanted_bytes
    );

    // ---- duplicate: a second add of the same infohash while the preview runs
    // must fail, because the session already holds it.
    let duplicate = preview_backend
        .add(
            TaskId::generate().expect("duplicate id"),
            BackendAddRequest {
                source: TorrentSource::Magnet(magnet.clone()),
                save_path: run.join("duplicate").to_string_lossy().into_owned(),
                selected: Vec::new(),
                select_all: false,
                priorities: Vec::new(),
                paused: false,
                advanced: AdvancedOptions::default(),
                limits: TorrentLimits::default(),
                trackers: None,
                preview: false,
            },
        )
        .await;
    println!("SPIKE_DUPLICATE_WHILE_PREVIEW: {duplicate:?}");
    assert!(
        duplicate.is_err(),
        "adding the same torrent while a preview exists must not silently succeed"
    );

    // ---- adoption: the preview handle accepts a selection without a record,
    // so a future commit only has to persist the record, not re-add the torrent.
    let selection_started = Instant::now();
    preview_backend
        .set_selection(&preview_id, vec![0])
        .await
        .expect("selection on the preview handle");
    // The setter returns before libtorrent recomputes total_wanted; the dialog
    // must not read the status once and assume the selection took effect.
    let (selected, selected_files) = loop {
        let status = preview_backend
            .status(&preview_id)
            .await
            .expect("preview status")
            .expect("the preview is attached");
        let files = preview_backend.files(&preview_id).await.expect("files");
        if status.wanted_bytes > 0 && files.iter().any(|file| file.selected) {
            break (status, files);
        }
        assert!(
            selection_started.elapsed() < DEADLINE,
            "the selection never became visible (wanted={}, selected={})",
            status.wanted_bytes,
            files.iter().filter(|file| file.selected).count()
        );
        sleep(POLL).await;
    };
    println!(
        "SPIKE_PREVIEW_SELECTION: wanted={} selected_files={} visible_after_ms={}",
        selected.wanted_bytes,
        selected_files.iter().filter(|file| file.selected).count(),
        selection_started.elapsed().as_millis()
    );

    // ---- cancel: the torrent disappears from the session and the key map,
    // with no record ever written.
    preview_backend
        .cancel_add(&preview_id)
        .await
        .expect("cancel the preview");
    assert!(
        preview_backend
            .status(&preview_id)
            .await
            .expect("status after cancel")
            .is_none(),
        "a cancelled preview must not stay attached"
    );
    let after_cancel = preview_backend
        .files(&preview_id)
        .await
        .expect_err("files after cancel");
    println!("SPIKE_FILES_AFTER_CANCEL: {after_cancel}");

    // ---- re-add: the same magnet can be added again after cancellation, but
    // it has to fetch metadata again. This is the cost of not adopting.
    let readd_id = TaskId::generate().expect("re-add id");
    let readd_started = Instant::now();
    preview_backend
        .add(
            readd_id.clone(),
            BackendAddRequest {
                source: TorrentSource::Magnet(magnet),
                save_path: run.join("readd").to_string_lossy().into_owned(),
                selected: Vec::new(),
                select_all: false,
                priorities: Vec::new(),
                paused: false,
                advanced: AdvancedOptions::default(),
                limits: TorrentLimits::default(),
                trackers: None,
                preview: false,
            },
        )
        .await
        .expect("re-add after cancel");
    preview_backend
        .connect_peer(&readd_id, SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .expect("connect the seed again");
    let readd_files = wait_for_files(&preview_backend, &readd_id).await;
    println!(
        "SPIKE_READD: files={} metadata_after_ms={}",
        readd_files.len(),
        readd_started.elapsed().as_millis()
    );

    preview_backend.shutdown().await.expect("preview shutdown");
    seed_backend.shutdown().await.expect("seed shutdown");
    let _ = fs::remove_dir_all(&run);
}
