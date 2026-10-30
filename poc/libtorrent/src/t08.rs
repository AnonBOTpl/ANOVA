//! T0.8: native libtorrent resume data across two forced process terminations.
//! The parent kills only its own test children after a fully written snapshot;
//! no user files or processes are removed. All peers are on loopback.
use super::EngineResult;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const SELECTED_BYTES: i64 = 4 * 1024 * 1024;

fn fail(message: impl Into<String>) -> Box<dyn std::error::Error> {
    io::Error::other(message.into()).into()
}

fn local_session(download_limit: i32) -> EngineResult<rbtorrent::Session> {
    let mut settings = super::local_settings()?;
    let categories = rbtorrent::AlertCategory::ERROR | rbtorrent::AlertCategory::STATUS
        | rbtorrent::AlertCategory::CONNECT | rbtorrent::AlertCategory::PEER
        | rbtorrent::AlertCategory::STORAGE;
    settings.alert_mask(categories.bits_i32()).download_rate_limit(download_limit).rate_limit_ip_overhead(false);
    let session = rbtorrent::Session::new(
        rbtorrent::SessionParams::new().settings(&settings).default_extensions(true, false, false),
    )?;
    // Use the already documented local wrapper, before peer connections.
    let mut classes = rbtorrent::IpFilter::new()?;
    classes.add_rule(IpAddr::V4(Ipv4Addr::UNSPECIFIED), IpAddr::V4(Ipv4Addr::BROADCAST), true)?;
    classes.add_rule(IpAddr::V6(Ipv6Addr::UNSPECIFIED), IpAddr::V6(Ipv6Addr::from(u128::MAX)), true)?;
    session.set_peer_class_filter(&classes)?;
    Ok(session)
}

fn safe_flags(params: &mut rbtorrent::AddTorrentParams, metadata_only: bool) {
    let mut flags = (params.flags() | rbtorrent::TorrentFlags::DISABLE_DHT
        | rbtorrent::TorrentFlags::DISABLE_LSD | rbtorrent::TorrentFlags::DISABLE_PEX)
        & !rbtorrent::TorrentFlags::PAUSED & !rbtorrent::TorrentFlags::AUTO_MANAGED;
    if metadata_only { flags |= rbtorrent::TorrentFlags::DEFAULT_DONT_DOWNLOAD; }
    params.set_flags(flags);
}

fn log_batch(label: &str, batch: &rbtorrent::Batch<'_, '_>) -> EngineResult<()> {
    for alert in batch.iter() {
        let raw = alert.raw();
        let kind = raw.alert_type();
        let message = raw.message();
        println!("T08_ALERT: session={} type={:?} message={}", label, kind, message);
        if kind == Some(rbtorrent::AlertType::FastresumeRejected) {
            return Err(fail(format!("fastresume rejected in {label}: {message}")));
        }
    }
    Ok(())
}

async fn listen(label: &str, session: &rbtorrent::Session) -> EngineResult<u16> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if session.is_listening()? {
            let port = session.listen_port()?;
            if port != 0 {
                println!("T08_LISTEN: session={} address=127.0.0.1:{}", label, port);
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
            batch = alerts.next_batch() => log_batch(label, &batch?)?,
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
        if Instant::now() >= deadline { return Err(fail("seed not ready")); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn seed_params(fixture: &Path) -> EngineResult<rbtorrent::AddTorrentParams> {
    let mut params = rbtorrent::AddTorrentParams::from_torrent_file(fixture.join("fixture.torrent"))?;
    let seed_path = fixture.join("seed");
    params.set_save_path(seed_path.to_str().ok_or_else(|| fail("non-UTF-8 seed path"))?);
    safe_flags(&mut params, false);
    params.set_flags(params.flags() | rbtorrent::TorrentFlags::SEED_MODE);
    Ok(params)
}

fn expected_hash(fixture: &Path) -> EngineResult<rbtorrent::InfoHash> {
    Ok(rbtorrent::AddTorrentParams::from_torrent_file(fixture.join("fixture.torrent"))?.info_hashes())
}

fn read_snapshot(path: &Path, fixture: &Path, save_path: &Path, metadata_only: bool) -> EngineResult<rbtorrent::AddTorrentParams> {
    let bytes = fs::read(path)?;
    let (mut params, extra) = rbtorrent::Session::read_resume_data(&bytes, None)?;
    let actual_hash = params.info_hashes();
    if !actual_hash.overlaps(&expected_hash(fixture)?) { return Err(fail("resume data has a different infohash")); }
    let saved = params.save_path().replace('\\', "/");
    let expected = save_path.to_str().ok_or_else(|| fail("non-UTF-8 save path"))?.replace('\\', "/");
    if !saved.eq_ignore_ascii_case(&expected) { return Err(fail(format!("resume save path changed: {saved} != {expected}"))); }
    let has_metadata = params.ti().is_some();
    let pieces = params.have_pieces();
    let completed = pieces.iter().filter(|&&piece| piece).count();
    let priorities: Vec<u8> = params.file_priorities().iter().map(|p| p.value()).collect();
    println!("T08_RESUME_READ: file={} bytes={} same_infohash=true save_path_matches=true has_metadata={} saved_pieces={} priorities={:?} extra_client_data={}",
        path.display(), bytes.len(), has_metadata, completed, priorities, extra.is_some());
    if metadata_only && (has_metadata || completed != 0) { return Err(fail("metadata snapshot unexpectedly contains completed metadata or pieces")); }
    if !metadata_only && (!has_metadata || completed == 0 || completed >= 16 || priorities != [4, 0]) {
        return Err(fail("payload snapshot did not retain info dictionary, partial pieces and selected priorities"));
    }
    // These settings are application policy and must be restored explicitly.
    // Clearing PAUSED resumes the checkpoint saved after a protective pause.
    safe_flags(&mut params, metadata_only);
    println!("T08_RESUME_POLICY: discovery_disabled=true paused=false auto_managed=false default_dont_download_reapplied={}", metadata_only);
    Ok(params)
}

async fn save_snapshot(label: &str, handle: &rbtorrent::TorrentHandle<'_>, alerts: &mut rbtorrent::Alerts<'_>, path: &Path) -> EngineResult<(usize, usize, bool)> {
    let flags = rbtorrent::TorrentHandle::RESUME_FLUSH_DISK_CACHE | rbtorrent::TorrentHandle::RESUME_SAVE_INFO_DICT;
    if !handle.save_resume_data(flags) { return Err(fail("save_resume_data request was not posted")); }
    let (bytes, completed, has_metadata) = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let batch = alerts.next_batch().await?;
            for alert in batch.iter() {
                let raw = alert.raw();
                println!("T08_ALERT: session={} type={:?} message={}", label, raw.alert_type(), raw.message());
                match alert {
                    rbtorrent::Alert::SaveResumeData(event) => {
                        let params = event.params();
                        let count = params.have_pieces().iter().filter(|&&piece| piece).count();
                        let has_metadata = params.ti().is_some();
                        let bytes = event.write_resume_data()?;
                        return Ok::<(Vec<u8>, usize, bool), Box<dyn std::error::Error>>((bytes, count, has_metadata));
                    }
                    rbtorrent::Alert::SaveResumeDataFailed(event) => return Err(fail(format!("save_resume_data_failed: {:?}", event.error()))),
                    rbtorrent::Alert::FastresumeRejected(_) => return Err(fail("fastresume was rejected")),
                    _ => {}
                }
            }
        }
    }).await.map_err(|_| fail("save_resume_data alert timeout"))??;
    if bytes.is_empty() { return Err(fail("empty native resume data")); }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    println!("T08_SNAPSHOT_WRITTEN: phase={} file={} bytes={} saved_pieces={} has_metadata={} sync_all=true", label, path.display(), bytes.len(), completed, has_metadata);
    Ok((bytes.len(), completed, has_metadata))
}

fn ready_and_wait_to_be_killed(phase: &str) -> ! {
    println!("T08_SNAPSHOT_READY: phase={} process_id={} no_session_close=true", phase, std::process::id());
    let _ = io::stdout().flush();
    loop { std::thread::park(); }
}

async fn snapshot_metadata(fixture: &Path, root: &Path) -> EngineResult<()> {
    let session = local_session(0)?;
    let result: EngineResult<()> = async {
        let _port = listen("metadata-before-kill", &session).await?;
        let mut alerts = session.alerts();
        let uri = rbtorrent::AddTorrentParams::from_torrent_file(fixture.join("fixture.torrent"))?.make_magnet_uri()?;
        if !uri.starts_with("magnet:?") || uri.contains("&tr=") || uri.contains("?tr=") { return Err(fail("fixture magnet is not trackerless")); }
        let mut params = rbtorrent::AddTorrentParams::from_magnet_uri(&uri)?;
        let target = root.join("download");
        params.set_save_path(target.to_str().ok_or_else(|| fail("non-UTF-8 target path"))?);
        safe_flags(&mut params, true);
        let handle = add("metadata-before-kill", &session, &mut alerts, &params).await?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = handle.status(0)?;
            if let Some(error) = status.error() { return Err(fail(format!("pending status: {error}"))); }
            if status.state() == rbtorrent::TorrentState::DownloadingMetadata
                && !status.has_metadata() && status.num_peers() == 0 && status.total_payload_download() == 0 { break; }
            if Instant::now() >= deadline { return Err(fail("metadata did not remain pending without peers")); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("T08_METADATA_PENDING: has_metadata=false peers=0 payload_bytes=0");
        let (_, pieces, has_metadata) = save_snapshot("metadata", &handle, &mut alerts, &root.join("metadata.fastresume")).await?;
        if pieces != 0 || has_metadata { return Err(fail("metadata checkpoint unexpectedly contains pieces or info dictionary")); }
        ready_and_wait_to_be_killed("metadata")
    }.await;
    session.close().await;
    result
}

async fn wait_metadata(handle: &rbtorrent::TorrentHandle<'_>, alerts: &mut rbtorrent::Alerts<'_>, seed_alerts: &mut rbtorrent::Alerts<'_>) -> EngineResult<()> {
    let timeout = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(timeout);
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    loop {
        tokio::select! {
            batch = alerts.next_batch() => {
                let batch = batch?;
                let mut received = false;
                for alert in batch.iter() {
                    let raw = alert.raw();
                    let kind = raw.alert_type();
                    let message = raw.message();
                    println!("T08_ALERT: session=restored-metadata type={:?} message={}", kind, message);
                    if kind == Some(rbtorrent::AlertType::FastresumeRejected) || kind == Some(rbtorrent::AlertType::MetadataFailed) {
                        return Err(fail(format!("resume/metadata failed: {message}")));
                    }
                    if kind == Some(rbtorrent::AlertType::MetadataReceived) { received = true; }
                }
                if received { return Ok(()); }
            }
            batch = seed_alerts.next_batch() => log_batch("seed", &batch?)?,
            _ = tick.tick() => {
                let status = handle.status(0)?;
                if let Some(error) = status.error() { return Err(fail(format!("metadata status: {error}"))); }
                if status.total_payload_download() != 0 { return Err(fail("payload arrived before selection")); }
            }
            _ = &mut timeout => return Err(fail("metadata after native resume timed out")),
        }
    }
}

async fn snapshot_payload(fixture: &Path, root: &Path) -> EngineResult<()> {
    let seed = local_session(0)?;
    let downloader = match local_session(256 * 1024) {
        Ok(session) => session,
        Err(error) => { seed.close().await; return Err(error); }
    };
    let result: EngineResult<()> = async {
        let port = listen("seed-before-payload-kill", &seed).await?;
        let _ = listen("restored-metadata", &downloader).await?;
        let mut seed_alerts = seed.alerts();
        let mut alerts = downloader.alerts();
        let seed_handle = add("seed", &seed, &mut seed_alerts, &seed_params(fixture)?).await?;
        wait_seed(&seed_handle).await?;
        let save = root.join("download");
        let params = read_snapshot(&root.join("metadata.fastresume"), fixture, &save, true)?;
        let handle = add("restored-metadata", &downloader, &mut alerts, &params).await?;
        let before = handle.status(0)?;
        if before.has_metadata() || before.total_payload_download() != 0 { return Err(fail("metadata resume did not start pending")); }
        println!("T08_METADATA_RESTORED: input=native_resume_data no_uri_readd=true has_metadata=false payload_bytes=0");
        handle.connect_peer(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        wait_metadata(&handle, &mut alerts, &mut seed_alerts).await?;
        let info = handle.torrent_file()?.ok_or_else(|| fail("missing metadata after resume"))?;
        if info.num_files() != 2 || info.total_size() != 6_291_456
            || handle.file_priority(0).value() != 0 || handle.file_priority(1).value() != 0 {
            return Err(fail("restored metadata or initial file priorities are unexpected"));
        }
        drop(info);
        let before_selection = handle.status(0)?;
        if before_selection.total_payload_download() != 0 || before_selection.total_done() != 0 {
            return Err(fail("payload was received before selecting files after metadata resume"));
        }
        println!("T08_METADATA_AFTER_KILL: received=true files=2 payload_before_selection={} priorities=[0,0]", before_selection.total_payload_download());
        handle.prioritize_files(&[rbtorrent::DownloadPriority::DEFAULT, rbtorrent::DownloadPriority::DONT_DOWNLOAD])?;
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            let status = handle.status(0)?;
            if let Some(error) = status.error() { return Err(fail(format!("partial transfer: {error}"))); }
            let pieces = (0..16).filter(|&piece| handle.have_piece(piece)).count();
            if pieces >= 2 && pieces < 16 && status.total_wanted_done() > 0 && status.total_wanted_done() < SELECTED_BYTES { break; }
            if status.total_wanted_done() >= SELECTED_BYTES { return Err(fail("transfer completed before partial checkpoint")); }
            if Instant::now() >= deadline { return Err(fail("partial transfer checkpoint timed out")); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        handle.pause(0);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !handle.is_paused() {
            if Instant::now() >= deadline { return Err(fail("could not pause before snapshot")); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let before = handle.status(0)?;
        let count = (0..16).filter(|&piece| handle.have_piece(piece)).count();
        println!("T08_PARTIAL_BEFORE_SNAPSHOT: wanted_done_B={} selected_pieces={}/16 paused=true", before.total_wanted_done(), count);
        let (_, saved_pieces, has_metadata) = save_snapshot("payload", &handle, &mut alerts, &root.join("payload.fastresume")).await?;
        if saved_pieces == 0 || saved_pieces >= 16 || !has_metadata { return Err(fail("partial payload snapshot was not meaningful")); }
        ready_and_wait_to_be_killed("payload")
    }.await;
    downloader.close().await;
    seed.close().await;
    result
}

async fn restore_payload(fixture: &Path, root: &Path) -> EngineResult<()> {
    let downloader = local_session(0)?;
    let result: EngineResult<()> = async {
        let _ = listen("payload-after-kill", &downloader).await?;
        let mut alerts = downloader.alerts();
        let save = root.join("download");
        let params = read_snapshot(&root.join("payload.fastresume"), fixture, &save, false)?;
        let saved_count = params.have_pieces().iter().filter(|&&piece| piece).count();
        let handle = add("payload-after-kill", &downloader, &mut alerts, &params).await?;
        let deadline = tokio::time::sleep(Duration::from_secs(30));
        tokio::pin!(deadline);
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        loop {
            tokio::select! {
                batch = alerts.next_batch() => log_batch("payload-after-kill", &batch?)?,
                _ = tick.tick() => {
                    let status = handle.status(0)?;
                    if let Some(error) = status.error() { return Err(fail(format!("restored payload status: {error}"))); }
                    let selected = (0..16).filter(|&piece| handle.have_piece(piece)).count();
                    let unwanted = (16..24).filter(|&piece| handle.have_piece(piece)).count();
                    if status.state() == rbtorrent::TorrentState::Downloading && status.has_metadata()
                        && selected >= saved_count && selected > 0 && status.total_wanted_done() > 0 {
                        if unwanted != 0 || handle.file_priority(0).value() != 4 || handle.file_priority(1).value() != 0 {
                            return Err(fail("restored selection or unselected pieces changed"));
                        }
                        println!("T08_PAYLOAD_RESTORED_BEFORE_CONNECT: native_resume=true metadata=true wanted_done_B={} selected_pieces={} saved_pieces={} unselected_pieces={} priorities=[4,0]", status.total_wanted_done(), selected, saved_count, unwanted);
                        break;
                    }
                }
                _ = &mut deadline => return Err(fail("saved payload not restored before reconnect")),
            }
        }
        let seed = local_session(0)?;
        let seed_result: EngineResult<()> = async {
            let port = listen("seed-after-kill", &seed).await?;
            let mut seed_alerts = seed.alerts();
            let seed_handle = add("seed", &seed, &mut seed_alerts, &seed_params(fixture)?).await?;
            wait_seed(&seed_handle).await?;
            handle.connect_peer(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
            let deadline = Instant::now() + Duration::from_secs(90);
            loop {
                let status = handle.status(0)?;
                if let Some(error) = status.error() { return Err(fail(format!("continued transfer: {error}"))); }
                if status.is_finished() && status.total_wanted_done() == SELECTED_BYTES {
                    let selected = (0..16).filter(|&piece| handle.have_piece(piece)).count();
                    let unwanted = (16..24).filter(|&piece| handle.have_piece(piece)).count();
                    if selected != 16 || unwanted != 0 { return Err(fail("unexpected completed pieces after resume")); }
                    println!("T08_TRANSFER_FINISHED: wanted_done_B={} selected_pieces={}/16 unselected_pieces={}/8", status.total_wanted_done(), selected, unwanted);
                    break;
                }
                if Instant::now() >= deadline { return Err(fail("payload did not complete after native resume")); }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Ok(())
        }.await;
        seed.close().await;
        seed_result
    }.await;
    downloader.close().await;
    result
}

fn kill_after_snapshot(exe: &Path, phase: &str, fixture: &Path, root: &Path) -> EngineResult<()> {
    let mut child = Command::new(exe).arg(phase).arg(fixture).arg(root)
        .stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or_else(|| fail("child stdout unavailable"))?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender.send(line).is_err() { break; }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(90);
    let expected = if phase == "snapshot-metadata" { "phase=metadata" } else { "phase=payload" };
    let mut ready = false;
    while Instant::now() < deadline {
        match receiver.recv_timeout(Duration::from_secs(1)) {
            Ok(Ok(line)) => {
                println!("{}", line);
                if line.starts_with("T08_SNAPSHOT_READY:") && line.contains(expected) { ready = true; break; }
            }
            Ok(Err(error)) => { let _ = child.kill(); let _ = child.wait(); return Err(error.into()); }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(status) = child.try_wait()? { return Err(fail(format!("snapshot child exited before marker: {status}"))); }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => { let status = child.wait()?; return Err(fail(format!("snapshot child output closed before marker: {status}"))); }
        }
    }
    if !ready { let _ = child.kill(); let _ = child.wait(); return Err(fail(format!("{phase} checkpoint timeout"))); }
    child.kill()?;
    let status = child.wait()?;
    if status.success() { return Err(fail("forced child termination unexpectedly reported success")); }
    println!("T08_FORCED_TERMINATION: phase={} child_pid={} terminated=true exit_code={:?} session_close_called=false", phase, pid, status.code());
    Ok(())
}

fn orchestrate(fixture: &Path, root: &Path) -> EngineResult<()> {
    fs::create_dir(root)?; // Never reuse or overwrite a previous run.
    fs::create_dir(root.join("download"))?;
    println!("T08_RUN_ROOT: {}", root.display());
    println!("T08_NETWORK: loopback only; DHT/LSD/UPnP/NAT-PMP/PEX disabled; no trackers");
    let exe: PathBuf = std::env::current_exe()?;
    kill_after_snapshot(&exe, "snapshot-metadata", fixture, root)?;
    kill_after_snapshot(&exe, "snapshot-payload", fixture, root)?;
    let status = Command::new(&exe).arg("restore-payload").arg(fixture).arg(root).status()?;
    if !status.success() { return Err(fail(format!("restoring payload child failed: {status}"))); }
    println!("T08_ENGINE_RESULT: SUCCESS");
    Ok(())
}

pub(super) fn run(phase: &str, fixture: &Path, root: &Path) -> EngineResult<()> {
    if !fixture.is_absolute() || !root.is_absolute() { return Err(fail("paths must be absolute")); }
    if !fixture.join("fixture.torrent").is_file() || !fixture.join("seed/bundle").is_dir() { return Err(fail("owned T0.3 fixture is missing")); }
    if phase == "orchestrate" { return orchestrate(fixture, root); }
    if !root.is_dir() || !root.join("download").is_dir() { return Err(fail("parent run directory is missing")); }
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_time().build()?;
    match phase {
        "snapshot-metadata" => runtime.block_on(snapshot_metadata(fixture, root)),
        "snapshot-payload" => runtime.block_on(snapshot_payload(fixture, root)),
        "restore-payload" => runtime.block_on(restore_payload(fixture, root)),
        _ => Err(fail("unknown T0.8 phase")),
    }
}
