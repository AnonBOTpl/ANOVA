//! Acceptance criterion 4: with a 256 KiB/s limit the average payload in a
//! 10 s window does not exceed the setting.
//!
//! Both sessions run on loopback. The adapter puts every address in
//! libtorrent's global peer class, so the limit applies to a local peer too;
//! without that libtorrent exempts LAN and loopback peers and the test would
//! measure nothing.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anon_engine_core::{
    AddInput, AddOptions, EngineService, FileSelection, SessionLimits, TorrentEngine, TorrentState,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};
use tokio::time::sleep;

const LIMIT_BPS: u64 = 256 * 1024;
const WINDOW: Duration = Duration::from_secs(10);
const RAMP: Duration = Duration::from_secs(2);
const TOLERANCE: f64 = 1.02;
const POLL: Duration = Duration::from_millis(100);

#[tokio::test(flavor = "multi_thread")]
async fn a_session_limit_holds_the_ten_second_average() {
    let root = common::project_root();
    let Some(fixture) = common::skip_missing_fixture(&root) else {
        return;
    };
    let run = common::temp_dir("limit");

    // ---- seed: the fixture payload already exists.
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
            AddInput::TorrentFile(fixture.join("fixture.torrent")),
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
    let started = Instant::now();
    loop {
        let state = seeder.snapshot().await.expect("seed snapshot").tasks[0]
            .state
            .clone();
        if matches!(state, TorrentState::Seeding | TorrentState::Finished) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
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

    // ---- downloader: the limit is applied when the engine opens.
    let limits = SessionLimits::new(LIMIT_BPS as i64, 0).expect("limits");
    let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("downloader");
    let probe = backend.clone();
    let engine = EngineService::open(backend, run.join("state"), limits)
        .await
        .expect("open");
    let outcome = engine
        .add(
            AddInput::TorrentFile(fixture.join("fixture.torrent")),
            AddOptions {
                save_path: run.join("download"),
            },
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
        let downloaded = engine.snapshot().await.expect("snapshot").tasks[0].downloaded_bytes;
        if downloaded > 0 {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the transfer never started"
        );
        sleep(POLL).await;
    }
    // Let the controller settle below the request before measuring.
    sleep(RAMP).await;

    let before = engine.snapshot().await.expect("snapshot").tasks[0].downloaded_bytes;
    let window_started = Instant::now();
    let mut after = before;
    while window_started.elapsed() < WINDOW {
        sleep(Duration::from_millis(250)).await;
        after = engine.snapshot().await.expect("snapshot").tasks[0].downloaded_bytes;
    }
    let elapsed = window_started.elapsed().as_secs_f64();
    let measured = after.saturating_sub(before) as f64 / elapsed;
    println!(
        "LIMIT_TEST: requested={LIMIT_BPS} B/s measured={measured:.0} B/s window={elapsed:.1}s bytes={}",
        after.saturating_sub(before)
    );

    assert!(
        measured <= LIMIT_BPS as f64 * TOLERANCE,
        "the average {measured:.0} B/s exceeded the {LIMIT_BPS} B/s limit by more than 2 %"
    );
    assert!(
        measured >= LIMIT_BPS as f64 * 0.5,
        "the transfer stalled at {measured:.0} B/s; the window proves nothing"
    );

    engine.shutdown().await.expect("shutdown");
    seeder.shutdown().await.expect("seed shutdown");
    let _ = fs::remove_dir_all(&run);
}
