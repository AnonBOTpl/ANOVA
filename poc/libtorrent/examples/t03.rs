#[path = "../src/engine.rs"]
mod engine;

use engine::{LibtorrentEngine, TorrentEngine};
use std::error::Error;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let root = std::env::args_os().nth(1).map(PathBuf::from)
        .ok_or("usage: t03 <new absolute run directory>")?;
    if !root.is_absolute() { return Err("the run directory must be absolute".into()); }
    let engine: Box<dyn TorrentEngine> = Box::new(LibtorrentEngine);
    let report = engine.run_local_torrent_test(&root)?;
    println!("T03_TRANSFER_FINISHED: root={} state={} progress={:.6} bytes={}", report.root.display(), report.final_state, report.final_progress, report.total_bytes);
    for (source, downloaded) in report.source_files.iter().zip(&report.downloaded_files) {
        println!("T03_FILE_PAIR: source={} downloaded={}", source.display(), downloaded.display());
    }
    Ok(())
}
