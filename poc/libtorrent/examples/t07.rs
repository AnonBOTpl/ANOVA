#[path = "../src/engine.rs"]
mod engine;
use engine::{LibtorrentEngine, TorrentEngine};
use std::error::Error;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let fixture = PathBuf::from(args.next().ok_or("usage: t07 <t03-fixture> <new-root>")?);
    let root = PathBuf::from(args.next().ok_or("missing new run root")?);
    if args.next().is_some() { return Err("unexpected extra argument".into()); }
    let engine: Box<dyn TorrentEngine> = Box::new(LibtorrentEngine);
    engine.run_t07(&fixture, &root)
}
