mod engine;

use engine::{LibtorrentEngine, TorrentEngine};

fn main() {
    let engine: Box<dyn TorrentEngine> = Box::new(LibtorrentEngine);
    let info = engine.info();
    println!("ENGINE: libtorrent");
    println!("LIBTORRENT_VERSION: {}", info.version);
    println!("LIBTORRENT_VERSION_NUM: {}", info.version_number);
    println!("LIBTORRENT_ABI_VERSION: {}", info.abi_version);
    let runtime_matches = info.version == "2.1.2" || info.version.starts_with("2.1.2.");
    if info.version_number != 20102 || !runtime_matches {
        eprintln!("ERROR: expected libtorrent 2.1.2 at runtime and in the headers");
        std::process::exit(1);
    }
}
