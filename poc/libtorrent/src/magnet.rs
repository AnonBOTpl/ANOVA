//! T0.4-only adapter: metadata, a no-peer timeout, cancellation and a
//! deliberately explicit save/re-add across two separate processes.
use super::{EngineResult, MagnetFile, MagnetMetadataReport, OwnedMetadataAlert};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn fail(message: impl Into<String>) -> Box<dyn std::error::Error> {
    io::Error::other(message.into()).into()
}

fn new_session() -> EngineResult<rbtorrent::Session> {
    let mut settings = super::local_settings()?;
    // libtorrent defaults to error-only. MetadataReceived belongs to STATUS.
    let categories = rbtorrent::AlertCategory::ERROR | rbtorrent::AlertCategory::STATUS
        | rbtorrent::AlertCategory::CONNECT | rbtorrent::AlertCategory::PEER
        | rbtorrent::AlertCategory::STORAGE;
    settings.alert_mask(categories.bits_i32());
    println!("T04_ALERT_MASK: bits={} categories=error,status,connect,peer,storage", categories.bits());
    Ok(rbtorrent::Session::new(
        rbtorrent::SessionParams::new().settings(&settings).default_extensions(true, false, false),
    )?)
}

fn magnet_params(uri: &str, save_path: &Path) -> EngineResult<rbtorrent::AddTorrentParams> {
    let mut params = rbtorrent::AddTorrentParams::from_magnet_uri(uri)?;
    params.set_save_path(save_path.to_str().ok_or_else(|| fail("save path is not UTF-8"))?);
    let flags = (params.flags() | rbtorrent::TorrentFlags::DEFAULT_DONT_DOWNLOAD
        | rbtorrent::TorrentFlags::DISABLE_DHT | rbtorrent::TorrentFlags::DISABLE_LSD
        | rbtorrent::TorrentFlags::DISABLE_PEX)
        & !rbtorrent::TorrentFlags::PAUSED & !rbtorrent::TorrentFlags::AUTO_MANAGED;
    params.set_flags(flags);
    if !params.flags().contains(rbtorrent::TorrentFlags::DEFAULT_DONT_DOWNLOAD) {
        return Err(fail("DEFAULT_DONT_DOWNLOAD flag was not set"));
    }
    Ok(params)
}

async fn listening(label: &str, session: &rbtorrent::Session) -> EngineResult<u16> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if session.is_listening()? {
            let port = session.listen_port()?;
            if port != 0 {
                println!("T04_LISTEN: session={} address=127.0.0.1:{}", label, port);
                return Ok(port);
            }
        }
        if Instant::now() >= deadline { return Err(fail(format!("{label} listen timeout"))); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn print_alerts(label: &str, batch: &rbtorrent::Batch<'_, '_>) {
    for alert in batch.iter() {
        let raw = alert.raw();
        println!("T04_ALERT: session={} type={:?} message={}", label, raw.alert_type(), raw.message());
    }
}

async fn add<'s>(
    label: &str,
    session: &'s rbtorrent::Session,
    alerts: &mut rbtorrent::Alerts<'s>,
    params: &rbtorrent::AddTorrentParams,
) -> EngineResult<rbtorrent::TorrentHandle<'s>> {
    let add_future = session.add_torrent(params, Arc::new(()));
    tokio::pin!(add_future);
    let timeout = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(timeout);
    loop {
        tokio::select! {
            result = &mut add_future => return Ok(result?),
            result = alerts.next_batch() => { print_alerts(label, &result?); }
            _ = &mut timeout => return Err(fail(format!("{label} add timeout"))),
        }
    }
}

fn fetching(label: &str, handle: &rbtorrent::TorrentHandle<'_>) -> EngineResult<()> {
    let status = handle.status(0)?;
    if let Some(error) = status.error() { return Err(fail(format!("{label}: {error}"))); }
    if status.has_metadata() || status.total_payload_download() != 0 || status.total_done() != 0 {
        return Err(fail(format!("{label}: metadata or payload already present before connect")));
    }
    println!("T04_STATE: session={} app_state=FetchingMetadata engine_state={:?} has_metadata={} peers={} payload_bytes={} done_bytes={}",
        label, status.state(), status.has_metadata(), status.num_peers(), status.total_payload_download(), status.total_done());
    Ok(())
}

async fn wait_metadata(label: &str, alerts: &mut rbtorrent::Alerts<'_>) -> EngineResult<OwnedMetadataAlert> {
    loop {
        let batch = alerts.next_batch().await?;
        for alert in batch.iter() {
            let raw = alert.raw();
            let kind = raw.alert_type();
            let message = raw.message(); // String owns the data, not a borrowed alert view.
            println!("T04_ALERT: session={} type={:?} message={}", label, kind, message);
            if kind == Some(rbtorrent::AlertType::MetadataReceived) {
                return Ok(OwnedMetadataAlert { kind: raw.what().to_owned(), message });
            }
            if kind == Some(rbtorrent::AlertType::MetadataFailed) {
                return Err(fail(format!("metadata failed: {message}")));
            }
        }
    }
}

async fn timeout_before_restart(uri: &str, save_path: &Path) -> EngineResult<()> {
    let session = new_session()?;
    let result: EngineResult<()> = async {
        let _port = listening("no-peer", &session).await?;
        let mut alerts = session.alerts();
        let params = magnet_params(uri, save_path)?;
        let handle = add("no-peer", &session, &mut alerts, &params).await?;
        fetching("no-peer", &handle)?;
        let started = Instant::now();
        match tokio::time::timeout(Duration::from_secs(3), wait_metadata("no-peer", &mut alerts)).await {
            Err(_) => {
                let status = handle.status(0)?;
                if status.has_metadata() || status.num_peers() != 0 || status.total_payload_download() != 0 {
                    return Err(fail("no-peer timeout did not remain isolated"));
                }
                println!("T04_TIMEOUT: expected=true elapsed_ms={} peers={} has_metadata={} payload_bytes={}",
                    started.elapsed().as_millis(), status.num_peers(), status.has_metadata(), status.total_payload_download());
                println!("T04_RESTART_BEFORE: metadata_pending=true persistence=magnet-uri-file");
            }
            Ok(Ok(_)) => return Err(fail("metadata unexpectedly arrived without any peers")),
            Ok(Err(error)) => return Err(error),
        }
        Ok(())
    }.await;
    session.close().await;
    result
}

async fn cancel_case(uri: &str, save_path: &Path) -> EngineResult<()> {
    // Existing test files in the same save directory are deliberately present
    // before cancellation. They are not downloaded torrent payload.
    let keep: [(&str, &[u8]); 2] = [
        ("existing-a.keep", b"t04 cancellation preservation fixture A\n"),
        ("existing-b.keep", b"t04 cancellation preservation fixture B\n"),
    ];
    for (name, contents) in keep {
        let path = save_path.join(name);
        let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        println!("T04_CANCEL_FILE_BEFORE: path={} bytes={}", path.display(), contents.len());
    }
    let session = new_session()?;
    let result: EngineResult<()> = async {
        let _port = listening("cancel", &session).await?;
        let mut alerts = session.alerts();
        let params = magnet_params(uri, save_path)?;
        let handle = add("cancel", &session, &mut alerts, &params).await?;
        fetching("cancel", &handle)?;
        // A timer simulates the caller's cancellation signal while metadata is pending.
        tokio::select! {
            result = wait_metadata("cancel", &mut alerts) => {
                return Err(fail(format!("metadata completed before cancellation: {:?}", result)));
            }
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                println!("T04_CANCEL_SIGNAL: received=true");
            }
        }
        // Remove the torrent from this session WITHOUT either delete flag.
        let observed = handle.clone();
        handle.remove(rbtorrent::RemoveFlags::empty());
        let deadline = Instant::now() + Duration::from_secs(5);
        while observed.is_valid() {
            if Instant::now() >= deadline { return Err(fail("cancelled torrent remained valid")); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("T04_CANCEL_HANDLE_INVALID: true");
        println!("T04_CANCEL: waiting_future_dropped=true torrent_removed=true delete_flags=none");
        Ok(())
    }.await;
    session.close().await;
    result?;
    for (name, original) in keep {
        let path = save_path.join(name);
        let after = fs::read(&path)?;
        if after.as_slice() != original {
            return Err(fail(format!("existing file changed after cancel: {}", path.display())));
        }
        println!("T04_CANCEL_FILE_AFTER: path={} bytes={} exact_content_match=true", path.display(), after.len());
    }
    Ok(())
}

pub(super) fn prepare(fixture_root: &Path, run_root: &Path) -> EngineResult<()> {
    if !fixture_root.is_absolute() || !run_root.is_absolute() { return Err(fail("paths must be absolute")); }
    let torrent = fixture_root.join("fixture.torrent");
    let seed = fixture_root.join("seed");
    if !torrent.is_file() || !seed.join("bundle").is_dir() { return Err(fail("T0.3 fixture is missing")); }
    let original = rbtorrent::AddTorrentParams::from_torrent_file(&torrent)?;
    let uri = original.make_magnet_uri()?;
    if !uri.starts_with("magnet:?") || uri.contains("&tr=") || uri.contains("?tr=") {
        return Err(fail("expected a trackerless fixture magnet"));
    }
    fs::create_dir(run_root)?; // refuse to reuse a test run
    let uri_path = run_root.join("magnet.uri");
    let mut file = OpenOptions::new().write(true).create_new(true).open(&uri_path)?;
    file.write_all(uri.as_bytes())?;
    file.sync_all()?;
    let no_peer = run_root.join("no-peer");
    let cancel = run_root.join("cancel");
    fs::create_dir(&no_peer)?;
    fs::create_dir(&cancel)?;
    println!("T04_ROOT: {}", run_root.display());
    println!("T04_FIXTURE: {}", fixture_root.display());
    println!("T04_MAGNET: {}", uri);
    println!("T04_NETWORK: loopback only; DHT/LSD/UPnP/NAT-PMP/PEX disabled; no trackers");
    println!("T04_PERSIST_MAGNET: path={} sync_all=true", uri_path.display());
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_time().build()?;
    runtime.block_on(async {
        timeout_before_restart(&uri, &no_peer).await?;
        cancel_case(&uri, &cancel).await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    println!("T04_PREPARE_RESULT: SUCCESS; this process will exit before metadata is fetched");
    Ok(())
}

fn directory_bytes(path: &Path) -> io::Result<u64> {
    let mut total = 0_u64;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() { total += directory_bytes(&entry.path())?; }
        else if meta.is_file() { total += meta.len(); }
    }
    Ok(total)
}

async fn metadata_after_restart(uri: &str, fixture_root: &Path, save_path: &Path) -> EngineResult<MagnetMetadataReport> {
    let seed = new_session()?;
    let downloader = match new_session() {
        Ok(s) => s,
        Err(e) => { seed.close().await; return Err(e); }
    };
    let result: EngineResult<MagnetMetadataReport> = async {
        let seed_port = listening("seed", &seed).await?;
        let _download_port = listening("after-restart", &downloader).await?;
        let mut seed_alerts = seed.alerts();
        let mut alerts = downloader.alerts();
        let mut seed_params = rbtorrent::AddTorrentParams::from_torrent_file(fixture_root.join("fixture.torrent"))?;
        let seed_path = fixture_root.join("seed");
        seed_params.set_save_path(seed_path.to_str().ok_or_else(|| fail("seed path is not UTF-8"))?);
        let flags = (seed_params.flags() | rbtorrent::TorrentFlags::SEED_MODE
            | rbtorrent::TorrentFlags::DISABLE_DHT | rbtorrent::TorrentFlags::DISABLE_LSD
            | rbtorrent::TorrentFlags::DISABLE_PEX)
            & !rbtorrent::TorrentFlags::PAUSED & !rbtorrent::TorrentFlags::AUTO_MANAGED;
        seed_params.set_flags(flags);
        let _seed_handle = add("seed", &seed, &mut seed_alerts, &seed_params).await?;
        let params = magnet_params(uri, save_path)?;
        let handle = add("after-restart", &downloader, &mut alerts, &params).await?;
        fetching("after-restart", &handle)?;
        let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, seed_port));
        println!("T04_CONNECT_PEER: {}", peer);
        handle.connect_peer(peer)?;
        let copied_alert = {
            let waiting = wait_metadata("after-restart", &mut alerts);
            tokio::pin!(waiting);
            let timeout = tokio::time::sleep(Duration::from_secs(60));
            tokio::pin!(timeout);
            let mut ticker = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    event = &mut waiting => break event?,
                    batch = seed_alerts.next_batch() => { print_alerts("seed", &batch?); }
                    _ = ticker.tick() => {
                        let status = handle.status(0)?;
                        if let Some(error) = status.error() { return Err(fail(format!("metadata download: {error}"))); }
                        println!("T04_FETCH_STATUS: state={:?} peers={} has_metadata={} payload_bytes={} total_network_bytes={}",
                            status.state(), status.num_peers(), status.has_metadata(), status.total_payload_download(), status.total_download());
                        if status.total_payload_download() != 0 { return Err(fail("payload arrived before file selection")); }
                    }
                    _ = &mut timeout => return Err(fail("metadata timeout after connecting the seed")),
                }
            }
        };
        let info = handle.torrent_file()?.ok_or_else(|| fail("received metadata alert but torrent_info is missing"))?;
        let mut files = Vec::new();
        for file in info.files() {
            files.push(MagnetFile { index: file.index(), path: file.path(), bytes: file.size(), priority: handle.file_priority(file.index()).value() });
        }
        if files.len() != 2 || info.total_size() != 6_291_456
            || !files.iter().any(|f| f.path.ends_with("file-a.bin") && f.bytes == 4_194_304)
            || !files.iter().any(|f| f.path.ends_with("file-b.bin") && f.bytes == 2_097_152)
            || files.iter().any(|f| f.priority != 0) {
            return Err(fail(format!("unexpected metadata file list or file priorities: {files:?}")));
        }
        for f in &files { println!("T04_FILE: index={} path={} bytes={} priority={}", f.index, f.path, f.bytes, f.priority); }
        drop(info);
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut alert_batches = 0_u32;
        let mut payload = 0_i64;
        let mut done = 0_i64;
        let mut total_network = 0_i64;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let status = handle.status(0)?;
                    if let Some(error) = status.error() { return Err(fail(format!("downloader: {error}"))); }
                    if !status.has_metadata() { return Err(fail("metadata disappeared after alert")); }
                    payload = status.total_payload_download();
                    done = status.total_done();
                    total_network = status.total_download();
                    if payload != 0 || done != 0 || files.iter().any(|f| handle.file_priority(f.index).value() != 0) {
                        return Err(fail(format!("payload/priority changed before selection: payload={payload}, done={done}")));
                    }
                    if Instant::now() >= deadline { break; }
                }
                batch = alerts.next_batch() => { print_alerts("after-restart", &batch?); alert_batches += 1; }
            }
        }
        println!("T04_OWNED_ALERT_AFTER_POPS: kind={} message={} later_batches={}", copied_alert.kind, copied_alert.message, alert_batches);
        let directory = directory_bytes(save_path)?;
        println!("T04_BEFORE_SELECTION: payload_bytes={} verified_done_bytes={} total_network_bytes={} directory_logical_bytes={} observation_seconds=3", payload, done, total_network, directory);
        println!("T04_RESTART_AFTER: separate_process=true readded_persisted_magnet=true metadata_received=true");
        Ok(MagnetMetadataReport { files, event: copied_alert, payload_bytes: payload, verified_done_bytes: done, directory_logical_bytes: directory })
    }.await;
    downloader.close().await;
    seed.close().await;
    result
}

pub(super) fn resume(fixture_root: &Path, run_root: &Path) -> EngineResult<MagnetMetadataReport> {
    if !fixture_root.is_absolute() || !run_root.is_absolute() { return Err(fail("paths must be absolute")); }
    let uri_path = run_root.join("magnet.uri");
    let uri = fs::read_to_string(&uri_path)?;
    let save_path = run_root.join("download");
    fs::create_dir(&save_path)?; // refuse to overwrite/reuse an earlier resume run
    println!("T04_RESUME: persisted_magnet={} new_process=true", uri_path.display());
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_time().build()?;
    runtime.block_on(metadata_after_restart(&uri, fixture_root, &save_path))
}
