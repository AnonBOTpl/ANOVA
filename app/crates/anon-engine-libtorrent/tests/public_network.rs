//! Manual public-network probe. It is ignored by default: only
//! `app.bat test-public <run-id>` with `ANOVA_PUBLIC_TORRENT` explicitly set
//! reaches outside localhost. The torrent must be an official, freely
//! distributable image and the caller is responsible for its checksum.

mod common;

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anon_engine_core::{
    AddInput, AddOptions, EngineService, SessionLimits, TorrentEngine, TorrentState,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};

const DEADLINE: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(500);

#[tokio::test(flavor = "multi_thread")]
#[ignore = "public network; requires ANOVA_PUBLIC_TORRENT and explicit consent"]
async fn public_torrent_reaches_peers_and_moves_payload() {
    let torrent_path = std::env::var_os("ANOVA_PUBLIC_TORRENT")
        .map(PathBuf::from)
        .expect("set ANOVA_PUBLIC_TORRENT to an official .torrent file");
    assert!(
        torrent_path.is_file(),
        "ANOVA_PUBLIC_TORRENT does not exist: {}",
        torrent_path.display()
    );

    let run = common::temp_dir("public-network");
    let download_dir = run.join("download");
    fs::create_dir_all(&download_dir).expect("download directory");
    let backend =
        LibtorrentBackend::start(SessionConfig::standard().with_resume_dir(run.join("resume")))
            .expect("public session");
    let engine = EngineService::open(backend, run.join("state"), SessionLimits::unlimited())
        .await
        .expect("open public engine");

    let outcome = engine
        .add(
            AddInput::TorrentFile(torrent_path.clone()),
            AddOptions {
                save_path: download_dir.clone(),
                selected: vec![0],
                paused: false,
                advanced: Default::default(),
            },
        )
        .await
        .expect("add the public torrent");

    println!("PUBLIC_TORRENT: {}", torrent_path.display());
    let started = Instant::now();
    let result = loop {
        let snapshot = engine.snapshot().await.expect("snapshot");
        let task = snapshot
            .tasks
            .iter()
            .find(|task| task.task_id == outcome.task_id)
            .expect("the public task");
        println!(
            "PUBLIC_PROGRESS: state={:?} peers={} seeds={} downloaded={} total={}",
            task.state, task.peers, task.seeds, task.downloaded_bytes, task.total_bytes
        );
        if task.peers > 0 && task.downloaded_bytes > 0 {
            break snapshot;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "no public peer or payload within {DEADLINE:?}; last state={:?}, peers={}, downloaded={}",
            task.state,
            task.peers,
            task.downloaded_bytes
        );
        tokio::time::sleep(POLL).await;
    };

    let task = result
        .tasks
        .iter()
        .find(|task| task.task_id == outcome.task_id)
        .expect("the public task after progress");
    assert!(task.total_bytes > 0, "metadata did not arrive");
    assert!(
        task.state != TorrentState::NotRunning,
        "the public task never reached the running engine"
    );
    println!(
        "PUBLIC_RESULT: SUCCESS peers={} seeds={} downloaded={} total={}",
        task.peers, task.seeds, task.downloaded_bytes, task.total_bytes
    );

    engine.pause(&outcome.task_id).await.expect("pause");
    engine
        .remove(&outcome.task_id, true)
        .await
        .expect("remove public task with data");
    engine.shutdown().await.expect("shutdown");
    let _ = fs::remove_dir_all(&run);
}
