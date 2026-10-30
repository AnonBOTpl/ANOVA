//! T0.5: measured loopback tests; no trackers, discovery, public peers or deletion.
use super::EngineResult;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const LIMIT: i32 = 256 * 1024; // bytes per second, not bits per second
const SELECTED_BYTES: i64 = 4 * 1024 * 1024;

fn fail(message: impl Into<String>) -> Box<dyn std::error::Error> {
    io::Error::other(message.into()).into()
}

fn local_session(upload: i32, download: i32) -> EngineResult<rbtorrent::Session> {
    let mut settings = super::local_settings()?;
    settings.alert_mask((rbtorrent::AlertCategory::ERROR | rbtorrent::AlertCategory::STATUS).bits_i32());
    settings.upload_rate_limit(upload).download_rate_limit(download).rate_limit_ip_overhead(false);
    let session = rbtorrent::Session::new(
        rbtorrent::SessionParams::new().settings(&settings).default_extensions(true, false, false),
    )?;
    // The upstream Rust wrapper lacks this method; the local documented patch
    // exposes an already-present C shim. In this context the IP-filter value is
    // a *peer-class bitmask*: true is bit 0 = the global peer class, not an
    // IP block. Apply before creating peer connections, to both v4 and v6.
    let mut classes = rbtorrent::IpFilter::new()?;
    classes.add_rule(IpAddr::V4(Ipv4Addr::UNSPECIFIED), IpAddr::V4(Ipv4Addr::BROADCAST), true)?;
    classes.add_rule(IpAddr::V6(Ipv6Addr::UNSPECIFIED), IpAddr::V6(Ipv6Addr::from(u128::MAX)), true)?;
    session.set_peer_class_filter(&classes)?;
    let actual = session.settings()?;
    if actual.get_upload_rate_limit() != Some(upload) || actual.get_download_rate_limit() != Some(download) {
        return Err(fail("effective global limit differs from requested setting"));
    }
    println!("T05_SETTINGS: upload_limit_Bps={} download_limit_Bps={} ip_overhead=false peer_class=global_all_ips patched_rust_wrapper=true", upload, download);
    Ok(session)
}

fn print_alerts(label: &str, batch: &rbtorrent::Batch<'_, '_>) {
    for alert in batch.iter() {
        let raw = alert.raw();
        println!("T05_ALERT: session={} type={:?} message={}", label, raw.alert_type(), raw.message());
    }
}

async fn listening(label: &str, session: &rbtorrent::Session) -> EngineResult<u16> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if session.is_listening()? {
            let port = session.listen_port()?;
            if port != 0 {
                println!("T05_LISTEN: session={} address=127.0.0.1:{}", label, port);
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
            result = alerts.next_batch() => { print_alerts(label, &result?); }
            _ = &mut timeout => return Err(fail(format!("{label} add timeout"))),
        }
    }
}

fn torrent_params(torrent: &Path, save: &Path, seed: bool, paused: bool) -> EngineResult<rbtorrent::AddTorrentParams> {
    let mut p = rbtorrent::AddTorrentParams::from_torrent_file(torrent)?;
    p.set_save_path(save.to_str().ok_or_else(|| fail("save path is not UTF-8"))?);
    let mut flags = (p.flags() | rbtorrent::TorrentFlags::DISABLE_DHT
        | rbtorrent::TorrentFlags::DISABLE_LSD | rbtorrent::TorrentFlags::DISABLE_PEX)
        & !rbtorrent::TorrentFlags::AUTO_MANAGED & !rbtorrent::TorrentFlags::PAUSED;
    if seed { flags |= rbtorrent::TorrentFlags::SEED_MODE; }
    if paused { flags |= rbtorrent::TorrentFlags::PAUSED; }
    p.set_flags(flags);
    Ok(p)
}

async fn wait_priority(handle: &rbtorrent::TorrentHandle<'_>, index: i32, value: u8) -> EngineResult<()> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let actual = handle.file_priority(index).value();
        if actual == value { return Ok(()); }
        if Instant::now() >= end { return Err(fail(format!("priority {index}: expected {value}, observed {actual}"))); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn queue_and_priorities(fixture: &Path, root: &Path) -> EngineResult<()> {
    let seed_base = fixture.join("seed");
    let entries = rbtorrent::list_files(seed_base.join("bundle"), rbtorrent::CreateFlags::V1_ONLY)?;
    let sizes = [128 * 1024, 256 * 1024, 512 * 1024];
    let mut torrents = Vec::new();
    let mut saves = Vec::new();
    for (i, piece) in sizes.iter().enumerate() {
        let mut creator = rbtorrent::CreateTorrent::new(&entries, *piece, rbtorrent::CreateFlags::V1_ONLY)?;
        rbtorrent::set_piece_hashes(&mut creator, &seed_base, None::<fn(u32) -> bool>)?;
        let path = root.join(format!("queue-{i}.torrent"));
        let mut file = OpenOptions::new().create_new(true).write(true).open(&path)?;
        file.write_all(&creator.generate()?)?;
        let save = root.join(format!("queue-save-{i}"));
        fs::create_dir(&save)?;
        println!("T05_QUEUE_FIXTURE: index={} piece_bytes={} torrent={}", i, piece, path.display());
        torrents.push(path);
        saves.push(save);
    }
    let session = local_session(0, 0)?;
    let result: EngineResult<()> = async {
        let _port = listening("queue", &session).await?;
        let mut alerts = session.alerts();
        let mut handles = Vec::new();
        for i in 0..3 {
            let params = torrent_params(&torrents[i], &saves[i], false, true)?;
            handles.push(add("queue", &session, &mut alerts, &params).await?);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let before = loop {
            let p: Vec<i32> = handles.iter().map(|h| h.queue_position()).collect();
            let mut sorted = p.clone(); sorted.sort();
            if sorted == [0, 1, 2] { break p; }
            if Instant::now() >= deadline { return Err(fail(format!("three queued torrents not observed: {p:?}"))); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        println!("T05_QUEUE_BEFORE: positions={:?}", before);
        handles[2].queue_position_top();
        let deadline = Instant::now() + Duration::from_secs(10);
        let after = loop {
            let p: Vec<i32> = handles.iter().map(|h| h.queue_position()).collect();
            let mut sorted = p.clone(); sorted.sort();
            if p[2] == 0 && sorted == [0, 1, 2] && p != before { break p; }
            if Instant::now() >= deadline { return Err(fail(format!("queue top did not move: before={before:?}; after={p:?}"))); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        println!("T05_QUEUE_AFTER: operation=third_to_top positions={:?} changed=true", after);
        for value in 0_u8..=7 {
            let priority = rbtorrent::DownloadPriority::new(value).ok_or_else(|| fail("valid priority rejected"))?;
            handles[0].set_file_priority(0, priority)?;
            wait_priority(&handles[0], 0, value).await?;
            println!("T05_PRIORITY: file_index=0 requested={} observed={}", value, handles[0].file_priority(0).value());
        }
        if rbtorrent::DownloadPriority::new(8).is_some() { return Err(fail("priority 8 should be rejected")); }
        println!("T05_PRIORITY_OUT_OF_RANGE: 8=rejected");
        Ok(())
    }.await;
    session.close().await;
    result
}

async fn wait_seed(handle: &rbtorrent::TorrentHandle<'_>) -> EngineResult<()> {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let s = handle.status(0)?;
        if let Some(e) = s.error() { return Err(fail(format!("seed: {e}"))); }
        if s.is_seeding() { return Ok(()); }
        if Instant::now() >= end { return Err(fail(format!("seed not ready: {:?}", s.state()))); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_payload_above(handle: &rbtorrent::TorrentHandle<'_>, bytes: i64, limit_secs: u64) -> EngineResult<i64> {
    let end = Instant::now() + Duration::from_secs(limit_secs);
    loop {
        let s = handle.status(0)?;
        if let Some(e) = s.error() { return Err(fail(format!("downloader: {e}"))); }
        if s.total_payload_download() > bytes { return Ok(s.total_payload_download()); }
        if Instant::now() >= end { return Err(fail(format!("payload stalled at {} B", s.total_payload_download()))); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn pause_resume(handle: &rbtorrent::TorrentHandle<'_>, peer: SocketAddr) -> EngineResult<()> {
    wait_payload_above(handle, 0, 20).await?;
    handle.pause(0);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !handle.is_paused() {
        if Instant::now() >= deadline { return Err(fail("pause flag not observed")); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await; // let in-flight bytes settle
    let before = handle.status(0)?.total_payload_download();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = handle.status(0)?.total_payload_download();
    println!("T05_PAUSE: paused=true payload_before={} payload_after={} observation_seconds=2", before, after);
    if after != before { return Err(fail(format!("payload changed during pause: {before}->{after}"))); }
    handle.resume();
    let deadline = Instant::now() + Duration::from_secs(10);
    while handle.is_paused() {
        if Instant::now() >= deadline { return Err(fail("resume flag not observed")); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (resumed, reconnect) = match wait_payload_above(handle, after, 5).await {
        Ok(value) => (value, "automatic"),
        Err(_) => {
            handle.connect_peer(peer)?;
            (wait_payload_above(handle, after, 20).await?, "manual_connect_peer")
        }
    };
    println!("T05_RESUME: paused=false payload_before={} payload_after={} increased=true reconnect={}", after, resumed, reconnect);
    Ok(())
}

async fn measure_window(label: &str, seed: &rbtorrent::TorrentHandle<'_>, download: &rbtorrent::TorrentHandle<'_>) -> EngineResult<()> {
    wait_payload_above(download, 0, 20).await?;
    tokio::time::sleep(Duration::from_secs(1)).await; // exclude connection startup
    let d0 = download.status(0)?.total_payload_download();
    let u0 = seed.status(0)?.total_payload_upload();
    let start = Instant::now();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let seconds = start.elapsed().as_secs_f64();
    let d1 = download.status(0)?.total_payload_download();
    let u1 = seed.status(0)?.total_payload_upload();
    let down_rate = (d1 - d0) as f64 / seconds;
    let up_rate = (u1 - u0) as f64 / seconds;
    println!("T05_RATE: case={} configured_limit_Bps={} seconds={:.3} downloaded_bytes={} uploaded_bytes={} mean_download_Bps={:.1} mean_upload_Bps={:.1}", label, LIMIT, seconds, d1-d0, u1-u0, down_rate, up_rate);
    let measured = if label == "download-limit" { down_rate } else { up_rate };
    if measured < f64::from(LIMIT) * 0.25 || measured > f64::from(LIMIT) * 1.45 {
        return Err(fail(format!("measured {label} rate {measured:.1} B/s outside 25%-145% of limit {LIMIT}")));
    }
    Ok(())
}

async fn transfer_case(label: &str, fixture: &Path, root: &Path) -> EngineResult<()> {
    let download_path = root.join("download");
    fs::create_dir(&download_path)?;
    let seed_limit = if label == "upload-limit" { LIMIT } else { 0 };
    let download_limit = if label == "download-limit" { LIMIT } else { 0 };
    let seed = local_session(seed_limit, 0)?;
    let downloader = match local_session(0, download_limit) {
        Ok(s) => s,
        Err(e) => { seed.close().await; return Err(e); }
    };
    let result: EngineResult<()> = async {
        let seed_port = listening("seed", &seed).await?;
        let _port = listening("downloader", &downloader).await?;
        let mut seed_alerts = seed.alerts();
        let mut alerts = downloader.alerts();
        let torrent = fixture.join("fixture.torrent");
        let seed_params = torrent_params(&torrent, &fixture.join("seed"), true, false)?;
        let seed_handle = add("seed", &seed, &mut seed_alerts, &seed_params).await?;
        wait_seed(&seed_handle).await?;
        let mut params = torrent_params(&torrent, &download_path, false, false)?;
        params.set_file_priorities(&[rbtorrent::DownloadPriority::DONT_DOWNLOAD, rbtorrent::DownloadPriority::DONT_DOWNLOAD]);
        let handle = add("downloader", &downloader, &mut alerts, &params).await?;
        handle.prioritize_files(&[rbtorrent::DownloadPriority::DEFAULT, rbtorrent::DownloadPriority::DONT_DOWNLOAD])?;
        wait_priority(&handle, 0, 4).await?;
        wait_priority(&handle, 1, 0).await?;
        let ready = Instant::now() + Duration::from_secs(10);
        loop {
            let s = handle.status(0)?;
            if s.total_wanted() == SELECTED_BYTES { break; }
            if Instant::now() >= ready { return Err(fail(format!("wanted size was {}, expected {SELECTED_BYTES}", s.total_wanted()))); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("T05_SELECTION: case={} priorities=[4,0] wanted_bytes={}", label, SELECTED_BYTES);
        let start = Instant::now();
        let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, seed_port));
        println!("T05_CONNECT: case={} peer={}", label, peer);
        handle.connect_peer(peer)?;
        if label == "download-limit" { pause_resume(&handle, peer).await?; }
        if label == "download-limit" || label == "upload-limit" { measure_window(label, &seed_handle, &handle).await?; }
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let s = handle.status(0)?;
            if let Some(e) = s.error() { return Err(fail(format!("downloader: {e}"))); }
            if s.is_finished() && s.total_wanted_done() == SELECTED_BYTES {
                let selected = (0..16).filter(|&i| handle.have_piece(i)).count();
                let unselected = (16..24).filter(|&i| handle.have_piece(i)).count();
                println!("T05_TRANSFER_FINISHED: case={} elapsed_seconds={:.3} wanted_done_B={} payload_down_B={} payload_up_B={} progress={:.6} seeding={} selected_pieces={}/16 unselected_pieces={}/8", label, start.elapsed().as_secs_f64(), s.total_wanted_done(), s.total_payload_download(), seed_handle.status(0)?.total_payload_upload(), s.progress(), s.is_seeding(), selected, unselected);
                if label == "baseline" {
                    let elapsed = start.elapsed().as_secs_f64();
                    println!("T05_BASELINE_RATE: payload_bytes={} elapsed_seconds={:.3} mean_payload_Bps={:.1}", s.total_payload_download(), elapsed, s.total_payload_download() as f64 / elapsed);
                }
                if selected != 16 || unselected != 0 || s.is_seeding() { return Err(fail("unexpected selected/unselected piece result")); }
                break;
            }
            if Instant::now() >= deadline { return Err(fail(format!("{label} did not finish selected file, done={}", s.total_wanted_done()))); }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Ok(())
    }.await;
    downloader.close().await;
    seed.close().await;
    result
}

async fn aggregate_case(label: &str, fixture: &Path, root: &Path) -> EngineResult<()> {
    let seed_base = fixture.join("seed");
    let entries = rbtorrent::list_files(seed_base.join("bundle"), rbtorrent::CreateFlags::V1_ONLY)?;
    let mut torrent_paths = Vec::new();
    let mut save_paths = Vec::new();
    // Different piece lengths ensure different infohashes while both seeds
    // read the same existing owned fixture. Each downloader has its own path.
    for (i, piece) in [128 * 1024, 256 * 1024].iter().enumerate() {
        let mut creator = rbtorrent::CreateTorrent::new(&entries, *piece, rbtorrent::CreateFlags::V1_ONLY)?;
        rbtorrent::set_piece_hashes(&mut creator, &seed_base, None::<fn(u32) -> bool>)?;
        let path = root.join(format!("aggregate-{i}.torrent"));
        let mut file = OpenOptions::new().create_new(true).write(true).open(&path)?;
        file.write_all(&creator.generate()?)?;
        let save = root.join(format!("download-{i}"));
        fs::create_dir(&save)?;
        println!("T05_AGGREGATE_FIXTURE: index={} piece_bytes={} torrent={}", i, piece, path.display());
        torrent_paths.push(path);
        save_paths.push(save);
    }
    let seed_limit = if label == "aggregate-upload" { LIMIT } else { 0 };
    let download_limit = if label == "aggregate-download" { LIMIT } else { 0 };
    let seed = local_session(seed_limit, 0)?;
    let downloader = match local_session(0, download_limit) {
        Ok(s) => s,
        Err(e) => { seed.close().await; return Err(e); }
    };
    let result: EngineResult<()> = async {
        let port = listening("aggregate-seed", &seed).await?;
        let _download_port = listening("aggregate-downloader", &downloader).await?;
        let mut seed_alerts = seed.alerts();
        let mut alerts = downloader.alerts();
        let mut seed_handles = Vec::new();
        let mut download_handles = Vec::new();
        for i in 0..2 {
            let params = torrent_params(&torrent_paths[i], &seed_base, true, false)?;
            let handle = add("aggregate-seed", &seed, &mut seed_alerts, &params).await?;
            wait_seed(&handle).await?;
            seed_handles.push(handle);
        }
        for i in 0..2 {
            let mut params = torrent_params(&torrent_paths[i], &save_paths[i], false, false)?;
            params.set_file_priorities(&[rbtorrent::DownloadPriority::DEFAULT, rbtorrent::DownloadPriority::DONT_DOWNLOAD]);
            let handle = add("aggregate-downloader", &downloader, &mut alerts, &params).await?;
            wait_priority(&handle, 0, 4).await?;
            wait_priority(&handle, 1, 0).await?;
            download_handles.push(handle);
        }
        let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        for (i, handle) in download_handles.iter().enumerate() {
            println!("T05_AGGREGATE_CONNECT: case={} torrent={} peer={}", label, i, peer);
            handle.connect_peer(peer)?;
        }
        // Both torrents must have actually started before the measurement.
        for handle in &download_handles { wait_payload_above(handle, 0, 30).await?; }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let d0 = [download_handles[0].status(0)?.total_payload_download(), download_handles[1].status(0)?.total_payload_download()];
        let u0 = [seed_handles[0].status(0)?.total_payload_upload(), seed_handles[1].status(0)?.total_payload_upload()];
        let start = Instant::now();
        tokio::time::sleep(Duration::from_secs(10)).await;
        let seconds = start.elapsed().as_secs_f64();
        let d1 = [download_handles[0].status(0)?.total_payload_download(), download_handles[1].status(0)?.total_payload_download()];
        let u1 = [seed_handles[0].status(0)?.total_payload_upload(), seed_handles[1].status(0)?.total_payload_upload()];
        let d = [d1[0] - d0[0], d1[1] - d0[1]];
        let u = [u1[0] - u0[0], u1[1] - u0[1]];
        let down_rate = (d[0] + d[1]) as f64 / seconds;
        let up_rate = (u[0] + u[1]) as f64 / seconds;
        println!("T05_AGGREGATE: case={} torrent_count=2 configured_limit_Bps={} seconds={:.3} downloaded_bytes={:?} uploaded_bytes={:?} sum_download_Bps={:.1} sum_upload_Bps={:.1}", label, LIMIT, seconds, d, u, down_rate, up_rate);
        if d[0] <= 0 || d[1] <= 0 || u[0] <= 0 || u[1] <= 0 {
            return Err(fail(format!("both torrents did not transfer payload in the window: down={d:?} up={u:?}")));
        }
        let measured = if label == "aggregate-download" { down_rate } else { up_rate };
        if measured < f64::from(LIMIT) * 0.15 || measured > f64::from(LIMIT) * 1.20 {
            return Err(fail(format!("aggregate {label} rate {measured:.1} B/s outside 15%-120% of limit {LIMIT}")));
        }
        println!("T05_AGGREGATE_CASE_RESULT: case={} SUCCESS", label);
        Ok(())
    }.await;
    downloader.close().await;
    seed.close().await;
    result
}

// T0.9: measure consecutive overlapping 10-second payload windows with
// two different simultaneously active torrents and no test tolerance.
async fn rolling_aggregate_case(label: &str, fixture: &Path, root: &Path, adaptive: bool) -> EngineResult<()> {
    let sample_seconds: u64 = if adaptive { 40 } else { 25 };
    const WINDOW_SECONDS: usize = 10;
    let seed_base = fixture.join("seed");
    let entries = rbtorrent::list_files(seed_base.join("bundle"), rbtorrent::CreateFlags::V1_ONLY)?;
    let mut torrents = Vec::new();
    let mut saves = Vec::new();
    for (index, piece) in [128 * 1024, 256 * 1024].iter().enumerate() {
        let mut creator = rbtorrent::CreateTorrent::new(&entries, *piece, rbtorrent::CreateFlags::V1_ONLY)?;
        rbtorrent::set_piece_hashes(&mut creator, &seed_base, None::<fn(u32) -> bool>)?;
        let torrent = root.join(format!("rolling-{index}.torrent"));
        let mut file = OpenOptions::new().create_new(true).write(true).open(&torrent)?;
        file.write_all(&creator.generate()?)?;
        file.sync_all()?;
        let save = root.join(format!("download-{index}"));
        fs::create_dir(&save)?;
        torrents.push(torrent);
        saves.push(save);
    }
    let is_upload = label == "rolling-upload" || label == "adaptive-upload";
    let mut governor = if adaptive { Some(super::rate_governor::RateGovernor::new(LIMIT)?) } else { None };
    let engine_initial = governor.as_ref().map_or(LIMIT, |g| g.engine_bps());
    if adaptive {
        // Exercise both feedback directions and libtorrent's special zero=unlimited value.
        let mut probe = super::rate_governor::RateGovernor::new(LIMIT)?;
        let initial = probe.engine_bps();
        let increased = probe.observe(f64::from(LIMIT) * 0.5, f64::from(LIMIT) * 0.5)?;
        let decreased = probe.observe(f64::from(LIMIT) * 1.2, f64::from(LIMIT) * 1.2)?;
        let mut unlimited = super::rate_governor::RateGovernor::new(0)?;
        if increased <= initial || decreased >= increased || unlimited.observe(0.0, 0.0)? != 0
            || super::rate_governor::RateGovernor::new(-1).is_ok() || probe.requested_bps() != LIMIT {
            return Err(fail("adaptive controller self-test failed"));
        }
        println!("T09_CONTROLLER_SELFTEST: increase=true decrease=true zero_unlimited=true negative_rejected=true");
    }
    let seed_limit = if is_upload { engine_initial } else { 0 };
    let download_limit = if !is_upload { engine_initial } else { 0 };
    let seed = local_session(seed_limit, 0)?;
    let downloader = match local_session(0, download_limit) {
        Ok(session) => session,
        Err(error) => { seed.close().await; return Err(error); }
    };
    let result: EngineResult<()> = async {
        let port = listening("rolling-seed", &seed).await?;
        let _ = listening("rolling-downloader", &downloader).await?;
        let mut seed_alerts = seed.alerts();
        let mut alerts = downloader.alerts();
        let mut seed_handles = Vec::new();
        let mut download_handles = Vec::new();
        for torrent in &torrents {
            let params = torrent_params(torrent, &seed_base, true, false)?;
            let handle = add("rolling-seed", &seed, &mut seed_alerts, &params).await?;
            wait_seed(&handle).await?;
            seed_handles.push(handle);
        }
        for index in 0..2 {
            let mut params = torrent_params(&torrents[index], &saves[index], false, false)?;
            // Each stream has 6 MiB available, so both remain active through
            // every overlapping 10-second window at 256 KiB/s aggregate.
            params.set_file_priorities(&[rbtorrent::DownloadPriority::DEFAULT, rbtorrent::DownloadPriority::DEFAULT]);
            let handle = add("rolling-downloader", &downloader, &mut alerts, &params).await?;
            wait_priority(&handle, 0, 4).await?;
            wait_priority(&handle, 1, 4).await?;
            download_handles.push(handle);
        }
        let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        for handle in &download_handles { handle.connect_peer(peer)?; }
        for handle in &download_handles { wait_payload_above(handle, 0, 30).await?; }
        tokio::time::sleep(Duration::from_secs(2)).await;
        println!("T09_POLICY: case={} requested_limit_Bps={} engine_initial_Bps={} algorithm={} metric=aggregate_payload moving_window_s=10 sample_period_s=1 tolerance=0 local_peer_class=global ip_overhead=false", label, LIMIT, engine_initial, if adaptive { "adaptive" } else { "direct" });
        struct Sample { at: Instant, down: [i64; 2], up: [i64; 2] }
        let mut samples: Vec<Sample> = Vec::new();
        let start = Instant::now();
        let mut breaches = 0_u32;
        let mut invalid = 0_u32;
        let mut peak = 0.0_f64;
        let mut window_count = 0_u32;
        let mut adjustments = 0_u32;
        for second in 0..=sample_seconds {
            let when = start + Duration::from_secs(second);
            tokio::time::sleep_until(tokio::time::Instant::from_std(when)).await;
            let down = [download_handles[0].status(0)?.total_payload_download(), download_handles[1].status(0)?.total_payload_download()];
            let up = [seed_handles[0].status(0)?.total_payload_upload(), seed_handles[1].status(0)?.total_payload_upload()];
            let now = Instant::now();
            for handle in &download_handles {
                let status = handle.status(0)?;
                if let Some(error) = status.error() { return Err(fail(format!("rolling transfer: {error}"))); }
                if status.is_finished() { return Err(fail("a torrent finished before rolling-window measurements ended")); }
            }
            samples.push(Sample { at: now, down, up });
            if (second as usize) >= WINDOW_SECONDS {
                let previous = &samples[second as usize - WINDOW_SECONDS];
                let current = &samples[second as usize];
                let seconds = current.at.duration_since(previous.at).as_secs_f64();
                let d = [current.down[0]-previous.down[0], current.down[1]-previous.down[1]];
                let u = [current.up[0]-previous.up[0], current.up[1]-previous.up[1]];
                let down_rate = (d[0] + d[1]) as f64 / seconds;
                let up_rate = (u[0] + u[1]) as f64 / seconds;
                let measured = if is_upload { up_rate } else { down_rate };
                let both_active = d[0] > 0 && d[1] > 0 && u[0] > 0 && u[1] > 0;
                let valid = both_active && seconds >= 9.5 && seconds <= 10.5 && measured >= f64::from(LIMIT) * 0.15;
                let within_limit = measured <= f64::from(LIMIT);
                if !valid { invalid += 1; }
                if !within_limit { breaches += 1; }
                peak = peak.max(measured);
                window_count += 1;
                println!("T09_WINDOW: case={} index={} seconds={:.3} down_bytes={:?} up_bytes={:?} down_Bps={:.1} up_Bps={:.1} measured_Bps={:.1} within_limit={} both_active={} valid={}",
                    label, window_count, seconds, d, u, down_rate, up_rate, measured, within_limit, both_active, valid);
                if let Some(controller) = governor.as_mut() {
                    let recent = &samples[second as usize - 3];
                    let recent_seconds = current.at.duration_since(recent.at).as_secs_f64();
                    let recent_bytes = if is_upload {
                        (current.up[0] - recent.up[0]) + (current.up[1] - recent.up[1])
                    } else {
                        (current.down[0] - recent.down[0]) + (current.down[1] - recent.down[1])
                    };
                    let recent_rate = recent_bytes as f64 / recent_seconds;
                    let previous_limit = controller.engine_bps();
                    let new_limit = controller.observe(measured, recent_rate)?;
                    if new_limit != previous_limit {
                        let controlled_session = if is_upload { &seed } else { &downloader };
                        let mut delta = rbtorrent::SettingsPack::new();
                        if is_upload { delta.upload_rate_limit(new_limit); } else { delta.download_rate_limit(new_limit); }
                        controlled_session.apply_settings(&delta)?;
                        let applied = controlled_session.settings()?;
                        let observed = if is_upload { applied.get_upload_rate_limit() } else { applied.get_download_rate_limit() };
                        if observed != Some(new_limit) { return Err(fail(format!("adaptive limit not applied: requested={new_limit}, observed={observed:?}"))); }
                        adjustments += 1;
                        println!("T09_CONTROLLER: case={} window={} mean_10s_Bps={:.1} mean_3s_Bps={:.1} previous_engine_Bps={} applied_engine_Bps={} verified=true", label, window_count, measured, recent_rate, previous_limit, new_limit);
                    }
                }
            }
        }
        let expected_windows = (sample_seconds as usize - WINDOW_SECONDS + 1) as u32;
        println!("T09_SUMMARY: case={} windows={} window_s=10 peak_Bps={:.1} requested_limit_Bps={} breaches={} invalid={} tolerance=0 algorithm={} adjustments={}", label, window_count, peak, LIMIT, breaches, invalid, if adaptive { "adaptive" } else { "direct" }, adjustments);
        if window_count != expected_windows || breaches != 0 || invalid != 0 {
            return Err(fail(format!("{label}: {breaches} windows over the requested limit, {invalid} invalid windows, {window_count} total")));
        }
        println!("T09_CASE_RESULT: case={} SUCCESS", label);
        Ok(())
    }.await;
    downloader.close().await;
    seed.close().await;
    result
}

pub(super) fn run(case: &str, fixture: &Path, root: &Path) -> EngineResult<()> {
    if !fixture.is_absolute() || !root.is_absolute() { return Err(fail("paths must be absolute")); }
    if !fixture.join("fixture.torrent").is_file() || !fixture.join("seed/bundle").is_dir() { return Err(fail("T0.3 fixture is missing")); }
    fs::create_dir(root)?; // do not overwrite an existing run
    println!("T05_CASE_START: case={} root={} fixture={}", case, root.display(), fixture.display());
    println!("T05_NETWORK: loopback only; DHT/LSD/UPnP/NAT-PMP/PEX disabled; no trackers");
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_time().build()?;
    match case {
        "queue" => runtime.block_on(queue_and_priorities(fixture, root))?,
        "baseline" | "download-limit" | "upload-limit" => runtime.block_on(transfer_case(case, fixture, root))?,
        "aggregate-download" | "aggregate-upload" => runtime.block_on(aggregate_case(case, fixture, root))?,
        "rolling-download" | "rolling-upload" => runtime.block_on(rolling_aggregate_case(case, fixture, root, false))?,
        "adaptive-download" | "adaptive-upload" => runtime.block_on(rolling_aggregate_case(case, fixture, root, true))?,
        _ => return Err(fail("unknown test case")),
    }
    println!("T05_CASE_RESULT: case={} SUCCESS", case);
    Ok(())
}
