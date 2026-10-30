#[path = "magnet.rs"]
mod magnet;
#[path = "t05.rs"]
mod t05;
#[path = "t07.rs"]
mod t07;
#[path = "t08.rs"]
mod t08;
#[path = "rate_governor.rs"]
pub mod rate_governor;

use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub type EngineResult<T> = Result<T, Box<dyn Error>>;

/// Engine-neutral information returned by the adapter.
#[derive(Debug)]
pub struct EngineInfo {
    pub version: String,
    pub version_number: u32,
    pub abi_version: u32,
}

/// Paths and status are plain application data, not libtorrent types.
#[derive(Debug)]
pub struct LocalTransferReport {
    pub root: PathBuf,
    pub source_files: Vec<PathBuf>,
    pub downloaded_files: Vec<PathBuf>,
    pub total_bytes: i64,
    pub final_state: String,
    pub final_progress: f32,
}

/// Owned application data copied while the alert batch is valid.
#[derive(Debug, Clone)]
pub struct OwnedMetadataAlert {
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct MagnetFile {
    pub index: i32,
    pub path: String,
    pub bytes: i64,
    pub priority: u8,
}

#[derive(Debug)]
pub struct MagnetMetadataReport {
    pub files: Vec<MagnetFile>,
    pub event: OwnedMetadataAlert,
    pub payload_bytes: i64,
    pub verified_done_bytes: i64,
    pub directory_logical_bytes: u64,
}

/// All engine operations used by the PoC pass through this boundary.
pub trait TorrentEngine {
    fn info(&self) -> EngineInfo;
    fn run_local_torrent_test(&self, root: &Path) -> EngineResult<LocalTransferReport>;
    fn prepare_magnet_test(&self, fixture_root: &Path, run_root: &Path) -> EngineResult<()>;
    fn resume_magnet_test(&self, fixture_root: &Path, run_root: &Path) -> EngineResult<MagnetMetadataReport>;
    fn run_t05_case(&self, case: &str, fixture_root: &Path, run_root: &Path) -> EngineResult<()>;
    fn run_t07(&self, fixture_root: &Path, run_root: &Path) -> EngineResult<()>;
    fn run_t08(&self, phase: &str, fixture_root: &Path, run_root: &Path) -> EngineResult<()>;
}

pub struct LibtorrentEngine;

impl TorrentEngine for LibtorrentEngine {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            version: rbtorrent::libtorrent_version().to_owned(),
            version_number: rbtorrent::libtorrent_version_num(),
            abi_version: rbtorrent::libtorrent_abi_version(),
        }
    }

    fn prepare_magnet_test(&self, fixture_root: &Path, run_root: &Path) -> EngineResult<()> {
        magnet::prepare(fixture_root, run_root)
    }

    fn resume_magnet_test(&self, fixture_root: &Path, run_root: &Path) -> EngineResult<MagnetMetadataReport> {
        magnet::resume(fixture_root, run_root)
    }

    fn run_t05_case(&self, case: &str, fixture_root: &Path, run_root: &Path) -> EngineResult<()> {
        t05::run(case, fixture_root, run_root)
    }

    fn run_t07(&self, fixture_root: &Path, run_root: &Path) -> EngineResult<()> {
        t07::run(fixture_root, run_root)
    }

    fn run_t08(&self, phase: &str, fixture_root: &Path, run_root: &Path) -> EngineResult<()> {
        t08::run(phase, fixture_root, run_root)
    }

    fn run_local_torrent_test(&self, root: &Path) -> EngineResult<LocalTransferReport> {
        // create_dir, not create_dir_all: never reuse or overwrite a test run.
        fs::create_dir(root)?;
        let seed_base = root.join("seed");
        let bundle = seed_base.join("bundle");
        let download_base = root.join("download");
        fs::create_dir_all(&bundle)?;
        fs::create_dir(&download_base)?;

        let sizes = [("file-a.bin", 4 * 1024 * 1024usize), ("file-b.bin", 2 * 1024 * 1024usize)];
        let mut source_files = Vec::new();
        let mut downloaded_files = Vec::new();
        let mut expected_bytes = 0_i64;
        for (index, (name, size)) in sizes.iter().enumerate() {
            let source = bundle.join(name);
            write_fixture(&source, *size, 0x9e37_79b9_7f4a_7c15_u64 ^ (index as u64 + 1))?;
            source_files.push(source);
            downloaded_files.push(download_base.join("bundle").join(name));
            expected_bytes += *size as i64;
        }

        let entries = rbtorrent::list_files(&bundle, rbtorrent::CreateFlags::V1_ONLY)?;
        if entries.len() != sizes.len() {
            return Err(io::Error::other(format!("expected {} files, got {}", sizes.len(), entries.len())).into());
        }
        let mut creator = rbtorrent::CreateTorrent::new(&entries, 256 * 1024, rbtorrent::CreateFlags::V1_ONLY)?;
        rbtorrent::set_piece_hashes(&mut creator, &seed_base, None::<fn(u32) -> bool>)?;
        let torrent_path = root.join("fixture.torrent");
        fs::write(&torrent_path, creator.generate()?)?;
        println!("T03_ROOT: {}", root.display());
        println!("T03_TORRENT: {}", torrent_path.display());
        println!("T03_FIXTURE: files={} bytes={} pieces={} piece_bytes={}", entries.len(), expected_bytes, creator.num_pieces(), creator.piece_length());
        println!("T03_NETWORK: loopback only; DHT/LSD/UPnP/NAT-PMP/PEX disabled; no trackers");

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()?;
        let (final_state, final_progress, done) = runtime.block_on(run_sessions(
            &torrent_path,
            &seed_base,
            &download_base,
            expected_bytes,
        ))?;
        Ok(LocalTransferReport {
            root: root.to_path_buf(),
            source_files,
            downloaded_files,
            total_bytes: done,
            final_state,
            final_progress,
        })
    }
}

fn write_fixture(path: &Path, size: usize, mut state: u64) -> EngineResult<()> {
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut writer = BufWriter::new(file);
    let mut remaining = size;
    let mut buf = [0_u8; 8192];
    while remaining > 0 {
        let take = remaining.min(buf.len());
        for byte in &mut buf[..take] {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = state as u8;
        }
        writer.write_all(&buf[..take])?;
        remaining -= take;
    }
    writer.flush()?;
    Ok(())
}

fn local_settings() -> EngineResult<rbtorrent::SettingsPack> {
    let mut settings = rbtorrent::SettingsPack::new();
    settings.listen_interfaces(&[rbtorrent::ListenEndpoint::new("127.0.0.1", 0)])?;
    settings.outgoing_interfaces(&["127.0.0.1"])?;
    settings.enable_dht(false).enable_lsd(false).enable_upnp(false).enable_natpmp(false);
    settings.enable_incoming_utp(false).enable_outgoing_utp(false);
    settings.enable_incoming_tcp(true).enable_outgoing_tcp(true);
    Ok(settings)
}

fn print_alerts(label: &str, batch: &rbtorrent::Batch<'_, '_>) {
    for alert in batch.iter() {
        let raw = alert.raw();
        println!("T03_ALERT: session={} type={:?} message={}", label, raw.alert_type(), raw.message());
    }
}

async fn wait_listening(label: &str, session: &rbtorrent::Session) -> EngineResult<u16> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if session.is_listening()? {
            let port = session.listen_port()?;
            if port != 0 {
                println!("T03_LISTEN: session={} address=127.0.0.1:{}", label, port);
                return Ok(port);
            }
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{} listen timeout", label)).into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn add_torrent<'s>(
    label: &str,
    session: &'s rbtorrent::Session,
    alerts: &mut rbtorrent::Alerts<'s>,
    params: &rbtorrent::AddTorrentParams,
) -> EngineResult<rbtorrent::TorrentHandle<'s>> {
    let add = session.add_torrent(params, Arc::new(()));
    tokio::pin!(add);
    let timeout = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(timeout);
    loop {
        tokio::select! {
            result = &mut add => return Ok(result?),
            result = alerts.next_batch() => {
                let batch = result?;
                print_alerts(label, &batch);
            }
            _ = &mut timeout => return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{} add timeout", label)).into()),
        }
    }
}

fn display_status(label: &str, status: &rbtorrent::TorrentStatus) {
    println!(
        "T03_STATUS: session={} state={:?} progress={:.6} done_bytes={} peers={} payload_rate_Bps={}",
        label, status.state(), status.progress(), status.total_done(), status.num_peers(), status.download_payload_rate()
    );
}

async fn run_sessions(
    torrent_path: &Path,
    seed_base: &Path,
    download_base: &Path,
    expected_bytes: i64,
) -> EngineResult<(String, f32, i64)> {
    let seed_settings = local_settings()?;
    let downloader_settings = local_settings()?;
    let seed = rbtorrent::Session::new(rbtorrent::SessionParams::new().settings(&seed_settings).default_extensions(true, false, false))?;
    let downloader = match rbtorrent::Session::new(rbtorrent::SessionParams::new().settings(&downloader_settings).default_extensions(true, false, false)) {
        Ok(session) => session,
        Err(error) => { seed.close().await; return Err(error.into()); }
    };

    let outcome: EngineResult<(String, f32, i64)> = async {
        let mut seed_alerts = seed.alerts();
        let mut downloader_alerts = downloader.alerts();
        let seed_port = wait_listening("seed", &seed).await?;
        let _downloader_port = wait_listening("downloader", &downloader).await?;

        let mut seed_params = rbtorrent::AddTorrentParams::from_torrent_file(torrent_path)?;
        seed_params.set_save_path(seed_base.to_str().ok_or_else(|| io::Error::other("seed path is not UTF-8"))?);
        let seed_flags = (seed_params.flags() | rbtorrent::TorrentFlags::SEED_MODE
            | rbtorrent::TorrentFlags::DISABLE_DHT | rbtorrent::TorrentFlags::DISABLE_LSD
            | rbtorrent::TorrentFlags::DISABLE_PEX)
            & !rbtorrent::TorrentFlags::PAUSED & !rbtorrent::TorrentFlags::AUTO_MANAGED;
        seed_params.set_flags(seed_flags);
        let seed_handle = add_torrent("seed", &seed, &mut seed_alerts, &seed_params).await?;
        let seed_initial = seed_handle.status(0)?;
        display_status("seed", &seed_initial);
        if let Some(error) = seed_initial.error() { return Err(io::Error::other(format!("seed error: {error}")).into()); }
        drop(seed_initial);

        let mut downloader_params = rbtorrent::AddTorrentParams::from_torrent_file(torrent_path)?;
        downloader_params.set_save_path(download_base.to_str().ok_or_else(|| io::Error::other("download path is not UTF-8"))?);
        let downloader_flags = (downloader_params.flags() | rbtorrent::TorrentFlags::DISABLE_DHT
            | rbtorrent::TorrentFlags::DISABLE_LSD | rbtorrent::TorrentFlags::DISABLE_PEX)
            & !rbtorrent::TorrentFlags::PAUSED & !rbtorrent::TorrentFlags::AUTO_MANAGED;
        downloader_params.set_flags(downloader_flags);
        let downloader_handle = add_torrent("downloader", &downloader, &mut downloader_alerts, &downloader_params).await?;
        let initial = downloader_handle.status(0)?;
        display_status("downloader-before-connect", &initial);
        if let Some(error) = initial.error() { return Err(io::Error::other(format!("downloader error: {error}")).into()); }
        drop(initial);

        let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, seed_port));
        println!("T03_CONNECT_PEER: {}", peer);
        downloader_handle.connect_peer(peer)?;
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        let deadline = tokio::time::sleep(Duration::from_secs(90));
        tokio::pin!(deadline);
        let result = loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let status = downloader_handle.status(0)?;
                    display_status("downloader", &status);
                    if let Some(error) = status.error() { return Err(io::Error::other(format!("downloader error: {error}")).into()); }
                    if status.is_finished() && status.is_seeding() {
                        if status.total_done() != expected_bytes {
                            return Err(io::Error::other(format!("downloaded {} bytes, expected {}", status.total_done(), expected_bytes)).into());
                        }
                        break (format!("{:?}", status.state()), status.progress(), status.total_done());
                    }
                }
                batch = seed_alerts.next_batch() => { print_alerts("seed", &batch?); }
                batch = downloader_alerts.next_batch() => { print_alerts("downloader", &batch?); }
                _ = &mut deadline => return Err(io::Error::new(io::ErrorKind::TimedOut, "local transfer timed out after 90 seconds").into()),
            }
        };
        Ok(result)
    }.await;
    downloader.close().await;
    seed.close().await;
    outcome
}
