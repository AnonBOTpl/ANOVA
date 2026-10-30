#[path = "../src/engine.rs"]
mod engine;
use engine::{LibtorrentEngine, TorrentEngine};
use std::error::Error;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let phase = args.next().ok_or("usage: t08 <phase> <t03-fixture> <new-root>")?;
    let fixture = PathBuf::from(args.next().ok_or("missing fixture")?);
    let root = PathBuf::from(args.next().ok_or("missing run root")?);
    if args.next().is_some() { return Err("unexpected extra argument".into()); }
    let phase = phase.to_str().ok_or("phase must be UTF-8")?;
    let engine: Box<dyn TorrentEngine> = Box::new(LibtorrentEngine);
    engine.run_t08(phase, &fixture, &root)
}
