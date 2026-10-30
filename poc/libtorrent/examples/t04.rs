#[path = "../src/engine.rs"]
mod engine;

use engine::{LibtorrentEngine, TorrentEngine};
use std::error::Error;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let phase = args.next().ok_or("usage: t04 <prepare|resume> <t03-fixture> <new-run-root>")?;
    let fixture = PathBuf::from(args.next().ok_or("missing T0.3 fixture root")?);
    let root = PathBuf::from(args.next().ok_or("missing T0.4 run root")?);
    if args.next().is_some() { return Err("unexpected extra argument".into()); }
    let engine: Box<dyn TorrentEngine> = Box::new(LibtorrentEngine);
    match phase.to_str() {
        Some("prepare") => engine.prepare_magnet_test(&fixture, &root)?,
        Some("resume") => {
            let report = engine.resume_magnet_test(&fixture, &root)?;
            println!("T04_REPORT: files={} alert={} payload_bytes={} done_bytes={} directory_logical_bytes={}",
                report.files.len(), report.event.kind, report.payload_bytes, report.verified_done_bytes, report.directory_logical_bytes);
        }
        _ => return Err("phase must be prepare or resume".into()),
    }
    Ok(())
}
