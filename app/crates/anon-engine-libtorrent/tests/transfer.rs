//! Payload tests on real libtorrent sessions, over loopback only.
//!
//! These cover the two things the diagnostic panel cannot show by itself: that
//! a tick in the file list really starts the transfer, and that the bytes that
//! land on disk are the bytes that were seeded.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anon_engine_core::{
    AddInput, AddOptions, EngineService, FileSelection, SessionLimits, TorrentEngine, TorrentState,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};
use tokio::time::sleep;

const POLL: Duration = Duration::from_millis(100);
const DEADLINE: Duration = Duration::from_secs(60);

/// Criterion 2 plus the end of criterion 3: the file list appears with nothing
/// downloaded, one selection starts the transfer, and the payload on disk is
/// byte-for-byte the seeded file.
#[tokio::test(flavor = "multi_thread")]
async fn selecting_a_file_downloads_exactly_the_seeded_bytes() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let torrent_path = fixture.join("fixture.torrent");
    let source = fixture.join("seed/bundle/file-a.bin");
    let run = common::temp_dir("transfer");
    let download_root = run.join("download");

    // ---- seed: the fixture payload already exists, so selecting both files
    // turns the torrent into a seed.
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
        let state = seeder.snapshot().await.expect("seed snapshot").tasks[0]
            .state
            .clone();
        if matches!(state, TorrentState::Seeding | TorrentState::Finished) {
            break;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the seed never became ready (state {state:?})"
        );
        sleep(POLL).await;
    }
    let port = loop {
        let port = seeder_probe.listen_port().await.expect("listen port");
        if port != 0 {
            break port;
        }
        sleep(POLL).await;
    };

    // ---- downloader: the same torrent as a magnet, one peer connected.
    let params = rbtorrent::AddTorrentParams::from_torrent_file(&torrent_path).expect("fixture");
    let magnet = params.make_magnet_uri().expect("magnet");
    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("downloader");
    let probe = backend.clone();
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open");
    let outcome = engine
        .add(
            AddInput::Magnet(magnet),
            AddOptions::at(download_root.clone()),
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
            started.elapsed() < DEADLINE,
            "metadata never arrived from the seed"
        );
        sleep(POLL).await;
    }
    // Metadata and the resume-data check do not settle in one tick: the state
    // can briefly be CheckingResumeData after the file list is known.
    let settle_started = Instant::now();
    let waiting = loop {
        let snapshot = engine.snapshot().await.expect("snapshot");
        if snapshot.tasks[0].state == TorrentState::AwaitingSelection {
            break snapshot;
        }
        assert!(
            settle_started.elapsed() < DEADLINE,
            "the task never settled to AwaitingSelection (state {:?})",
            snapshot.tasks[0].state
        );
        sleep(POLL).await;
    };
    let task = &waiting.tasks[0];
    assert_eq!(
        task.wanted_bytes, 0,
        "nothing may be wanted before a choice"
    );
    assert_eq!(task.wanted_done_bytes, 0);
    assert!(
        !download_root.join("bundle/file-a.bin").exists(),
        "payload appeared before the user picked a file"
    );

    engine
        .set_selection(&outcome.task_id, FileSelection { selected: vec![0] })
        .await
        .expect("selection");
    // libtorrent recomputes `total_wanted` on its next tick, so the selection
    // is not visible in the snapshot the instant the command returns.
    let selection_started = Instant::now();
    let after = loop {
        let snapshot = engine.snapshot().await.expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.wanted_bytes == 4_194_304 && task.state != TorrentState::AwaitingSelection {
            break snapshot;
        }
        assert!(
            selection_started.elapsed() < DEADLINE,
            "the selection never became visible (wanted={} state={:?})",
            task.wanted_bytes,
            task.state
        );
        sleep(POLL).await;
    };
    assert_eq!(
        after.tasks[0].wanted_bytes, 4_194_304,
        "the tick must want exactly the selected file"
    );

    let started = Instant::now();
    loop {
        let snapshot = engine.snapshot().await.expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.wanted_done_bytes == task.wanted_bytes && task.wanted_bytes > 0 {
            break;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the payload stalled at {} of {} bytes",
            task.wanted_done_bytes,
            task.wanted_bytes
        );
        sleep(POLL).await;
    }

    // `wanted_done_bytes` counts received bytes; libtorrent's disk thread may
    // still be flushing them, so the comparison retries instead of reading a
    // half-written file. A real mismatch never resolves and fails below.
    let original = fs::read(&source).expect("the seeded file");
    let target = download_root.join("bundle/file-a.bin");
    let started = Instant::now();
    let downloaded = loop {
        let bytes = fs::read(&target).unwrap_or_default();
        if bytes == original {
            break bytes;
        }
        if started.elapsed() >= Duration::from_secs(10) {
            let offset = bytes
                .iter()
                .zip(original.iter())
                .position(|(left, right)| left != right);
            panic!(
                "downloaded bytes differ from the source: {} vs {} bytes, first difference at {offset:?}",
                bytes.len(),
                original.len()
            );
        }
        sleep(POLL).await;
    };
    assert!(!downloaded.is_empty(), "the selected file is on disk");

    // The same engine call the checkbox uses after adding: the task is already
    // running, and a new full selection must replace every file priority.
    engine
        .set_selection(&outcome.task_id, FileSelection { selected: vec![1] })
        .await
        .expect("selection of the other file");
    let started = Instant::now();
    loop {
        let snapshot = engine
            .snapshot_for(Some(&outcome.task_id))
            .await
            .expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.wanted_bytes == 2_097_152
            && task.files.len() == 2
            && !task.files[0].selected
            && task.files[1].selected
        {
            break;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the second selection was not reflected (wanted={} selected={:?})",
            task.wanted_bytes,
            task.files
                .iter()
                .map(|file| file.selected)
                .collect::<Vec<_>>()
        );
        sleep(POLL).await;
    }

    // Switching back is the same operation in the other direction; it must
    // also restore the first file without stale priorities.
    engine
        .set_selection(&outcome.task_id, FileSelection { selected: vec![0] })
        .await
        .expect("selection of the first file again");
    let started = Instant::now();
    loop {
        let snapshot = engine
            .snapshot_for(Some(&outcome.task_id))
            .await
            .expect("snapshot");
        let task = &snapshot.tasks[0];
        if task.wanted_bytes == 4_194_304 && task.files[0].selected && !task.files[1].selected {
            break;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "the restored selection was not reflected (wanted={} selected={:?})",
            task.wanted_bytes,
            task.files
                .iter()
                .map(|file| file.selected)
                .collect::<Vec<_>>()
        );
        sleep(POLL).await;
    }

    engine.shutdown().await.expect("shutdown");
    seeder.shutdown().await.expect("seed shutdown");
    let _ = fs::remove_dir_all(&run);
}

/// A magnet URI carries the tracker list; losing it would leave a public
/// torrent with only DHT and no way to ask the trackers the page advertises.
#[test]
fn a_magnet_uri_keeps_its_trackers() {
    let uri = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=test\
&tr=udp%3A%2F%2Ftracker.example%3A6969%2Fannounce\
&tr=https%3A%2F%2Ftracker.example%2Fannounce";
    let params = rbtorrent::AddTorrentParams::from_magnet_uri(uri).expect("magnet");
    let trackers: Vec<String> = params
        .trackers()
        .map(|(url, _tier)| url.into_owned())
        .collect();
    assert_eq!(
        trackers.len(),
        2,
        "both trackers must survive: {trackers:?}"
    );
    assert!(
        trackers
            .iter()
            .any(|url| url == "udp://tracker.example:6969/announce"),
        "the percent-encoded UDP tracker was not decoded: {trackers:?}"
    );
    assert!(
        trackers
            .iter()
            .any(|url| url == "https://tracker.example/announce"),
        "the HTTPS tracker was lost: {trackers:?}"
    );
}
