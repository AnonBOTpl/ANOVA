//! Parser for eMule-style `ipfilter.dat` files, as qBittorrent reads
//! them: one range per line, `start - end , level , description`.
//!
//! A level below 127 blocks the range; 127 and above leaves it alone
//! (the eMule convention, where the level is a trust score). Blank
//! lines and `#` / `//` comments are skipped, and so are lines that do
//! not parse — a community blocklist with a few broken lines must still
//! load the rest. Skipped lines are counted for the activity log.

use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::EngineError;
use crate::bans::parse_ban_ip;

/// Levels below this block; the eMule/qBittorrent convention.
const BLOCK_BELOW_LEVEL: i64 = 127;

/// One parsed file: the ranges that block, plus how many lines were
/// skipped as unparseable (comments and trusted ranges do not count).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedIpFilter {
    pub ranges: Vec<(IpAddr, IpAddr)>,
    pub invalid: usize,
}

pub fn parse_ipfilter_text(text: &str) -> ParsedIpFilter {
    let mut parsed = ParsedIpFilter::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        match parse_line(line) {
            // A trusted range is a valid line that simply does not block.
            Ok(Some(range)) => parsed.ranges.push(range),
            Ok(None) => {}
            Err(()) => parsed.invalid += 1,
        }
    }
    parsed
}

/// `Ok(Some(range))` blocks, `Ok(None)` is trusted, `Err` is broken.
fn parse_line(line: &str) -> Result<Option<(IpAddr, IpAddr)>, ()> {
    // The description may contain commas and dashes, so only the first
    // two comma fields are structural.
    let mut fields = line.splitn(3, ',');
    let range = fields.next().ok_or(())?.trim();
    let level: i64 = fields
        .next()
        .ok_or(())?
        .trim()
        .parse()
        .map_err(|_| ())?;
    if level >= BLOCK_BELOW_LEVEL {
        return Ok(None);
    }
    let (first, last) = range.split_once('-').ok_or(())?;
    let first = parse_filter_ip(first.trim())?;
    let last = parse_filter_ip(last.trim())?;
    // Both ends must be the same family (the filter rejects mixed
    // ranges) and in order.
    let ordered = match (first, last) {
        (IpAddr::V4(a), IpAddr::V4(b)) => a <= b,
        (IpAddr::V6(a), IpAddr::V6(b)) => a <= b,
        _ => false,
    };
    if !ordered {
        return Err(());
    }
    Ok(Some((first, last)))
}

/// Range endpoints as blocklists write them: IPv4 octets are often
/// zero-padded (`001.002.003.000`, which the standard parser rejects)
/// and a range may legitimately start at `0.0.0.0`, so this is not
/// [`parse_ban_ip`].
fn parse_filter_ip(text: &str) -> Result<IpAddr, ()> {
    if text.contains(':') {
        return parse_ban_ip(text).map_err(|_| ());
    }
    let mut octets = [0_u8; 4];
    let mut parts = text.split('.');
    for octet in &mut octets {
        let part = parts.next().ok_or(())?.trim();
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(());
        }
        // Integer parsing accepts the zero padding ("001" is 1, "000"
        // is 0); anything above 255 fails the conversion.
        *octet = part.parse::<u16>().map_err(|_| ())?.try_into().map_err(|_| ())?;
    }
    if parts.next().is_some() {
        return Err(());
    }
    Ok(IpAddr::V4(Ipv4Addr::from(octets)))
}

/// The chosen ipfilter file and its current ranges, with the same
/// stamp-based change detection as `bans.txt`.
#[derive(Debug, Default)]
pub struct IpFilterFile {
    path: Option<PathBuf>,
    ranges: Vec<(IpAddr, IpAddr)>,
    stamp: Option<(SystemTime, u64)>,
}

impl IpFilterFile {
    pub fn new() -> IpFilterFile {
        IpFilterFile::default()
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn ranges(&self) -> &[(IpAddr, IpAddr)] {
        &self.ranges
    }

    pub fn count(&self) -> usize {
        self.ranges.len()
    }

    /// Points at a new file (or clears the choice with `None`) and
    /// loads it. On a read failure the previous file and ranges stay,
    /// so a typo never silently drops the whole blocklist. Returns how
    /// many lines were skipped.
    pub fn set_path(&mut self, path: Option<PathBuf>) -> Result<usize, EngineError> {
        let Some(path) = path else {
            self.path = None;
            self.ranges = Vec::new();
            self.stamp = None;
            return Ok(0);
        };
        let parsed = read_and_parse(&path)?;
        self.stamp = stamp_of(&path);
        self.path = Some(path);
        self.ranges = parsed.ranges;
        Ok(parsed.invalid)
    }

    /// Reloads when the file changed on disk. `Ok(None)` means no
    /// change; `Ok(Some(invalid))` means new ranges are in.
    pub fn reload_if_changed(&mut self) -> Result<Option<usize>, EngineError> {
        let Some(path) = self.path.clone() else {
            return Ok(None);
        };
        let stamp = stamp_of(&path);
        if stamp == self.stamp {
            return Ok(None);
        }
        // Remember the stamp even on failure, like bans.txt, so the
        // snapshot poll does not retry the same broken file each second.
        self.stamp = stamp;
        if stamp.is_none() {
            // The file was deleted or moved away: no ranges, but the
            // choice stays so putting it back reloads it.
            self.ranges = Vec::new();
            return Ok(Some(0));
        }
        let parsed = read_and_parse(&path)?;
        self.ranges = parsed.ranges;
        Ok(Some(parsed.invalid))
    }
}

fn read_and_parse(path: &Path) -> Result<ParsedIpFilter, EngineError> {
    // Blocklists in the wild are not always UTF-8 (descriptions carry
    // legacy encodings); lossy decoding keeps the ASCII ranges intact
    // and only mangles description text we never show.
    let bytes = fs::read(path).map_err(|error| EngineError::Storage {
        message: format!("could not read {}: {error}", path.display()),
    })?;
    Ok(parse_ipfilter_text(&String::from_utf8_lossy(&bytes)))
}

fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;
    use std::net::Ipv4Addr;

    fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(a, b, c, d))
    }

    const FIXTURE: &str = "\
# ipfilter.dat fixture
// another comment

001.002.003.000 - 001.002.003.255 , 000 , Example range, with a comma
010.000.000.000 - 010.255.255.255 , 126 , Still blocking
192.168.000.000 - 192.168.255.255 , 127 , Trusted, level 127
172.016.000.000 - 172.031.255.255 , 200 , Trusted too
203.0.113.7 - 203.0.113.7 , 0 , Single address
2001:db8:: - 2001:db8::ffff , 0 , IPv6 range
not a range at all
999.1.1.1 - 999.1.1.9 , 0 , Broken address
10.0.0.9 - 10.0.0.1 , 0 , Descending
10.0.0.1 - 2001:db8::1 , 0 , Mixed families
10.0.0.1 - 10.0.0.9 , abc , Broken level
10.0.0.1 - 10.0.0.9
";

    #[test]
    fn fixture_ranges_levels_and_broken_lines() {
        let parsed = parse_ipfilter_text(FIXTURE);
        assert_eq!(
            parsed.ranges,
            vec![
                (v4(1, 2, 3, 0), v4(1, 2, 3, 255)),
                (v4(10, 0, 0, 0), v4(10, 255, 255, 255)),
                (v4(203, 0, 113, 7), v4(203, 0, 113, 7)),
                (
                    "2001:db8::".parse::<IpAddr>().expect("v6 start"),
                    "2001:db8::ffff".parse::<IpAddr>().expect("v6 end"),
                ),
            ],
            "only levels below 127 block"
        );
        assert_eq!(parsed.invalid, 6, "broken lines are counted, not fatal");
    }

    #[test]
    fn empty_and_comment_only_files_block_nothing() {
        let parsed = parse_ipfilter_text("# nic tu nie ma\n\n// pusto\n");
        assert!(parsed.ranges.is_empty());
        assert_eq!(parsed.invalid, 0);
    }

    #[test]
    fn file_choice_loads_reloads_and_clears() {
        let dir = temp_dir("ipfilter-file");
        let path = dir.join("ipfilter.dat");
        fs::write(&path, "10.0.0.0 - 10.0.0.255 , 0 , test\n").expect("write");

        let mut file = IpFilterFile::new();
        assert_eq!(file.set_path(Some(path.clone())).expect("set"), 0);
        assert_eq!(file.count(), 1);
        assert!(file.reload_if_changed().expect("unchanged").is_none());

        fs::write(
            &path,
            "10.0.0.0 - 10.0.0.255 , 0 , test\n192.0.2.0 - 192.0.2.255 , 0 , more\nbad\n",
        )
        .expect("hand edit");
        assert_eq!(file.reload_if_changed().expect("reload"), Some(1));
        assert_eq!(file.count(), 2);

        // A missing file keeps the previous ranges instead of dropping
        // the blocklist on a typo.
        let missing = dir.join("nie-ma.dat");
        assert!(file.set_path(Some(missing)).is_err());
        assert_eq!(file.count(), 2);
        assert_eq!(file.path(), Some(path.as_path()));

        assert_eq!(file.set_path(None).expect("clear"), 0);
        assert_eq!(file.count(), 0);
        assert!(file.path().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_the_file_clears_ranges_but_keeps_the_choice() {
        let dir = temp_dir("ipfilter-deleted");
        let path = dir.join("ipfilter.dat");
        fs::write(&path, "10.0.0.0 - 10.0.0.255 , 0 , test\n").expect("write");
        let mut file = IpFilterFile::new();
        file.set_path(Some(path.clone())).expect("set");
        fs::remove_file(&path).expect("delete");
        assert_eq!(file.reload_if_changed().expect("reload"), Some(0));
        assert_eq!(file.count(), 0);
        assert_eq!(file.path(), Some(path.as_path()));
        let _ = fs::remove_dir_all(&dir);
    }
}
