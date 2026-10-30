//! T0.7: full trackerless magnet -> metadata -> selection -> payload.
//! All transfers are between two loopback-only sessions using owned fixtures.
use super::EngineResult;
use std::fs;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SELECTED_BYTES: i64 = 4 * 1024 * 1024;

fn fail(message: impl Into<String>) -> Box<dyn std::error::Error> {
    io::Error::other(message.into()).into()
}

fn local_session() -> EngineResult<rbtorrent::Session> {
    let mut settings = super::local_settings()?;
    let categories = rbtorrent::AlertCategory::ERROR | rbtorrent::AlertCategory::STATUS
        | rbtorrent::AlertCategory::CONNECT | rbtorrent::AlertCategory::PEER
        | rbtorrent::AlertCategory::STORAGE | rbtorrent::AlertCategory::FILE_PROGRESS;
    settings.alert_mask(categories.bits_i32());
    Ok(rbtorrent::Session::new(
        rbtorrent::SessionParams::new().settings(&settings).default_extensions(true, false, false),
    )?)
}

fn log_batch(label: &str, batch: &rbtorrent::Batch<'_, '_>) {
    for alert in batch.iter() {
        let raw = alert.raw();
        println!("T07_ALERT: session={} type={:?} message={}", label, raw.alert_type(), raw.message());
    }
}

async fn listen(label: &str, session: &rbtorrent::Session) -> EngineResult<u16> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if session.is_listening()? {
            let port = session.listen_port()?;
            if port != 0 {
                println!("T07_LISTEN: session={} address=127.0.0.1:{}", label, port);
                return Ok(port);
            }
        }
        if Instant::now() >= deadline { return Err(fail(format!("{label} listen timeout"))); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn add<'s>(label: &str, session: &'s rbtorrent::Session, alerts: &mut rbtorrent::Alerts<'s>, params: &rbtorrent::AddTorrentParams) -> EngineResult<rbtorrent::TorrentHandle<'s>> {
    let add_future = session.add_torrent(params, Arc::new(()));
    tokio::pin!(add_future);
    let timeout = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(timeout);
    loop {
        tokio::select! {
            result = &mut add_future => return Ok(result?),
            batch = alerts.next_batch() => log_batch(label, &batch?),
            _ = &mut timeout => return Err(fail(format!("{label} add timeout"))),
        }
    }
}

async fn wait_seed(handle: &rbtorrent::TorrentHandle<'_>) -> EngineResult<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = handle.status(0)?;
        if let Some(error) = status.error() { return Err(fail(format!("seed error: {error}"))); }
        if status.is_seeding() { return Ok(()); }
        if Instant::now() >= deadline { return Err(fail("seed did not reach Seeding")); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn transfer(fixture: &Path, target: &Path) -> EngineResult<()> {
    let seed = local_session()?;
    let downloader = match local_session() {
        Ok(session) => session,
        Err(error) => { seed.close().await; return Err(error); }
    };
    let result: EngineResult<()> = async {
        let seed_port = listen("seed", &seed).await?;
        let _download_port = listen("magnet", &downloader).await?;
        let mut seed_alerts = seed.alerts();
        let mut alerts = downloader.alerts();

        let source_torrent = fixture.join("fixture.torrent");
        let mut seed_params = rbtorrent::AddTorrentParams::from_torrent_file(&source_torrent)?;
        let uri = seed_params.make_magnet_uri()?;
        if !uri.starts_with("magnet:?") || uri.contains("&tr=") || uri.contains("?tr=") {
            return Err(fail("fixture magnet must be trackerless"));
        }
        let seed_path = fixture.join("seed");
        seed_params.set_save_path(seed_path.to_str().ok_or_else(|| fail("non-UTF-8 seed path"))?);
        seed_params.set_flags((seed_params.flags() | rbtorrent::TorrentFlags::SEED_MODE
            | rbtorrent::TorrentFlags::DISABLE_DHT | rbtorrent::TorrentFlags::DISABLE_LSD
            | rbtorrent::TorrentFlags::DISABLE_PEX)
            & !rbtorrent::TorrentFlags::PAUSED & !rbtorrent::TorrentFlags::AUTO_MANAGED);
        let seed_handle = add("seed", &seed, &mut seed_alerts, &seed_params).await?;
        wait_seed(&seed_handle).await?;

        // Receiver starts from URI alone, not the .torrent used by the seed.
        let mut params = rbtorrent::AddTorrentParams::from_magnet_uri(&uri)?;
        params.set_save_path(target.to_str().ok_or_else(|| fail("non-UTF-8 target path"))?);
        params.set_flags((params.flags() | rbtorrent::TorrentFlags::DEFAULT_DONT_DOWNLOAD
            | rbtorrent::TorrentFlags::DISABLE_DHT | rbtorrent::TorrentFlags::DISABLE_LSD
            | rbtorrent::TorrentFlags::DISABLE_PEX)
            & !rbtorrent::TorrentFlags::PAUSED & !rbtorrent::TorrentFlags::AUTO_MANAGED);
        let handle = add("magnet", &downloader, &mut alerts, &params).await?;
        let before = handle.status(0)?;
        if before.has_metadata() || before.total_payload_download() != 0 {
            return Err(fail("receiver unexpectedly had metadata or payload before connecting"));
        }
        println!("T07_MAGNET_START: input=magnet_uri has_metadata=false payload_bytes=0");
        let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, seed_port));
        handle.connect_peer(peer)?;
        println!("T07_CONNECT: peer={}", peer);
        let deadline = tokio::time::sleep(Duration::from_secs(60));
        tokio::pin!(deadline);
        let mut tick = tokio::time::interval(Duration::from_millis(200));
        let event = loop {
            tokio::select! {
                batch = alerts.next_batch() => {
                    let batch = batch?;
                    let mut received = None;
                    for alert in batch.iter() {
                        let raw = alert.raw();
                        let kind = raw.alert_type();
                        let message = raw.message();
                        println!("T07_ALERT: session=magnet type={:?} message={}", kind, message);
                        if kind == Some(rbtorrent::AlertType::MetadataFailed) { return Err(fail(format!("metadata failed: {message}"))); }
                        if kind == Some(rbtorrent::AlertType::MetadataReceived) { received = Some(message); }
                    }
                    if let Some(message) = received { break message; }
                }
                batch = seed_alerts.next_batch() => log_batch("seed", &batch?),
                _ = tick.tick() => {
                    let status = handle.status(0)?;
                    if let Some(error) = status.error() { return Err(fail(format!("magnet status: {error}"))); }
                    if status.total_payload_download() != 0 { return Err(fail("payload arrived before file selection")); }
                }
                _ = &mut deadline => return Err(fail("metadata timeout")),
            }
        };
        println!("T07_METADATA: received=true owned_message={}", event);
        let info = handle.torrent_file()?.ok_or_else(|| fail("metadata alert without torrent_info"))?;
        let mut files = Vec::new();
        for file in info.files() {
            let item = (file.index(), file.path(), file.size(), handle.file_priority(file.index()).value());
            println!("T07_FILE: index={} path={} bytes={} priority={}", item.0, item.1, item.2, item.3);
            files.push(item);
        }
        if files.len() != 2 || files[0].0 != 0 || !files[0].1.ends_with("file-a.bin")
            || files[0].2 != SELECTED_BYTES || files[0].3 != 0 || files[1].0 != 1
            || !files[1].1.ends_with("file-b.bin") || files[1].2 != 2_097_152 || files[1].3 != 0 {
            return Err(fail(format!("unexpected file list or priorities: {files:?}")));
        }
        drop(info);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let status = handle.status(0)?;
            if status.total_payload_download() != 0 || status.total_done() != 0
                || handle.file_priority(0).value() != 0 || handle.file_priority(1).value() != 0 {
                return Err(fail("data or file priority changed before explicit selection"));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("T07_BEFORE_SELECTION: observation_seconds=3 payload_bytes=0 verified_bytes=0 priorities=[0,0]");
        handle.prioritize_files(&[rbtorrent::DownloadPriority::DEFAULT, rbtorrent::DownloadPriority::DONT_DOWNLOAD])?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let status = handle.status(0)?;
            if handle.file_priority(0).value() == 4 && handle.file_priority(1).value() == 0
                && status.total_wanted() == SELECTED_BYTES { break; }
            if Instant::now() >= deadline { return Err(fail("selected priorities or wanted size not observed")); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("T07_SELECTION: priorities=[4,0] wanted_bytes={}", SELECTED_BYTES);
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let status = handle.status(0)?;
            if let Some(error) = status.error() { return Err(fail(format!("transfer error: {error}"))); }
            if status.is_finished() && status.total_wanted_done() == SELECTED_BYTES {
                let selected = (0..16).filter(|&i| handle.have_piece(i)).count();
                let unselected = (16..24).filter(|&i| handle.have_piece(i)).count();
                println!("T07_FINISHED: wanted_done_B={} payload_down_B={} selected_pieces={}/16 unselected_pieces={}/8", status.total_wanted_done(), status.total_payload_download(), selected, unselected);
                if selected != 16 || unselected != 0 { return Err(fail("unexpected selected/unselected pieces")); }
                break;
            }
            if Instant::now() >= deadline { return Err(fail(format!("selected transfer timeout: wanted_done={}", status.total_wanted_done()))); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        handle.post_file_progress(0);
        let progress = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let batch = alerts.next_batch().await?;
                for alert in batch.iter() {
                    if let rbtorrent::Alert::FileProgress(event) = alert {
                        return Ok::<Vec<i64>, Box<dyn std::error::Error>>(event.progress().to_vec());
                    }
                }
            }
        }).await.map_err(|_| fail("file-progress alert timeout"))??;
        println!("T07_FILE_PROGRESS: bytes={:?}", progress);
        if progress != [SELECTED_BYTES, 0] { return Err(fail(format!("unexpected per-file progress: {progress:?}"))); }

        // Remove only from the session. Empty flags never request file deletion.
        let observed = handle.clone();
        handle.remove(rbtorrent::RemoveFlags::empty());
        let deadline = Instant::now() + Duration::from_secs(10);
        while observed.is_valid() {
            if Instant::now() >= deadline { return Err(fail("removed handle remained valid")); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("T07_REMOVE: handle_invalid=true delete_flags=none payload_hash_check=after_session_close");
        Ok(())
    }.await;
    downloader.close().await;
    seed.close().await;
    result
}

pub(super) fn run(fixture: &Path, root: &Path) -> EngineResult<()> {
    if !fixture.is_absolute() || !root.is_absolute() { return Err(fail("paths must be absolute")); }
    if !fixture.join("fixture.torrent").is_file() || !fixture.join("seed/bundle").is_dir() {
        return Err(fail("T0.3 owned fixture is missing"));
    }
    fs::create_dir(root)?; // Fail if an earlier run already exists.
    let download = root.join("download");
    fs::create_dir(&download)?;
    println!("T07_RUN_ROOT: {}", root.display());
    println!("T07_NETWORK: loopback only; DHT/LSD/UPnP/NAT-PMP/PEX disabled; no trackers");
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_time().build()?;
    runtime.block_on(transfer(fixture, &download))?;
    println!("T07_ENGINE_RESULT: SUCCESS");
    Ok(())
}
