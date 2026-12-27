//! Durable list of banned peer IP addresses, as a plain text file.
//!
//! The list lives in `bans.txt` next to `tasks.json` in the engine state
//! directory: one IP address per line, `#` comments and blank lines
//! allowed. It is a file the user edits by hand (Settings opens it in
//! the default editor), so the format stays exactly that simple. The
//! engine watches the file's stamp and reloads it without a restart;
//! lines that are not an address are skipped and reported, never fatal.
//!
//! Banning from the Peers tab appends one line; unbanning rewrites the
//! file without the matching lines, keeping comments and everything
//! else as the user wrote it.

use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::EngineError;
use crate::store::write_atomic;

const FILE_NAME: &str = "bans.txt";

/// Header written when the file is first created, so a user opening an
/// empty list learns the format from the file itself.
const HEADER: &str = "\
# ANOVA - zbanowane adresy IP / banned IP addresses
# Jeden adres IP na linię, np. 203.0.113.7 albo 2001:db8::1
# One IP address per line. Lines starting with # are comments.
# Zmiany działają bez restartu ANOVA. / Changes apply without a restart.
";

/// Parses one address to ban, in canonical form.
///
/// Accepts IPv4 and IPv6 text (surrounding whitespace is trimmed). An
/// IPv4-mapped IPv6 address (`::ffff:1.2.3.4`) is stored as the IPv4
/// address it names, so it matches the peer however the engine reports
/// it and cannot be banned twice under two spellings. The unspecified
/// address (`0.0.0.0` / `::`) is refused: it names no peer, and banning
/// it would only look like it did something.
pub fn parse_ban_ip(text: &str) -> Result<IpAddr, EngineError> {
    let parsed: IpAddr = text
        .trim()
        .parse()
        .map_err(|_| EngineError::invalid_input("ip", format!("{text:?} is not an IP address")))?;
    let canonical = match parsed {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        IpAddr::V4(v4) => IpAddr::V4(v4),
    };
    if canonical.is_unspecified() {
        return Err(EngineError::invalid_input(
            "ip",
            "the unspecified address cannot be banned",
        ));
    }
    Ok(canonical)
}

/// One parsed `bans.txt`: the bans that apply, plus the lines that were
/// skipped so the caller can report them in the activity log.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedBans {
    pub bans: Vec<IpAddr>,
    pub invalid: Vec<String>,
}

/// Parses the text format: one address per line, blank lines and `#`
/// comments (whole-line or trailing) ignored, duplicates collapsed.
pub fn parse_bans_text(text: &str) -> ParsedBans {
    let mut parsed = ParsedBans::default();
    for line in text.lines() {
        let entry = line.split('#').next().unwrap_or("").trim();
        if entry.is_empty() {
            continue;
        }
        match parse_ban_ip(entry) {
            Ok(ip) => {
                if !parsed.bans.contains(&ip) {
                    parsed.bans.push(ip);
                }
            }
            Err(_) => parsed.invalid.push(entry.to_owned()),
        }
    }
    parsed
}

/// File identity for change detection: modification time plus length.
/// Editors that save within the same timestamp tick almost always change
/// the length too; together they are reliable enough for a hand-edited
/// list, and far simpler than a filesystem watcher.
type Stamp = Option<(SystemTime, u64)>;

fn stamp_of(path: &Path) -> Stamp {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

#[derive(Debug)]
pub struct BanStore {
    path: PathBuf,
    bans: Vec<IpAddr>,
    stamp: Stamp,
}

impl BanStore {
    /// Opens the ban list in `dir`. A missing file is an empty list and
    /// opening does not create it; [`BanStore::ensure_file`] does that
    /// when the user asks to edit it. Invalid lines from the first read
    /// come back in the second value for the activity log.
    pub fn open(dir: impl AsRef<Path>) -> Result<(BanStore, Vec<String>), EngineError> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir).map_err(|error| {
            storage(&format!(
                "could not create the state directory {}: {error}",
                dir.display()
            ))
        })?;
        let path = dir.join(FILE_NAME);
        let (bans, invalid) = match fs::read_to_string(&path) {
            Ok(text) => {
                let parsed = parse_bans_text(&text);
                (parsed.bans, parsed.invalid)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Vec::new(), Vec::new()),
            Err(error) => {
                return Err(storage(&format!(
                    "could not read {}: {error}",
                    path.display()
                )));
            }
        };
        let stamp = stamp_of(&path);
        Ok((BanStore { path, bans, stamp }, invalid))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Creates the file with its header comment if it does not exist
    /// yet, so opening it in an editor never shows a blank mystery.
    pub fn ensure_file(&mut self) -> Result<PathBuf, EngineError> {
        if !self.path.exists() {
            write_atomic(&self.path, HEADER.as_bytes())?;
            self.stamp = stamp_of(&self.path);
        }
        Ok(self.path.clone())
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        self.bans.contains(&ip)
    }

    /// Banned addresses in file order, as canonical text for the UI.
    pub fn list(&self) -> Vec<String> {
        self.bans.iter().map(ToString::to_string).collect()
    }

    /// Banned addresses as single-address ranges for the IP filter.
    pub fn ranges(&self) -> Vec<(IpAddr, IpAddr)> {
        self.bans.iter().map(|ip| (*ip, *ip)).collect()
    }

    /// Appends one address as a new line. `Ok(false)` means it was
    /// already banned and nothing was written.
    pub fn add(&mut self, ip: IpAddr) -> Result<bool, EngineError> {
        if self.contains(ip) {
            return Ok(false);
        }
        self.ensure_file()?;
        // A hand-edited file may not end with a newline; the appended
        // address must start on its own line either way.
        let needs_newline = fs::read(&self.path)
            .map(|bytes| !bytes.is_empty() && !bytes.ends_with(b"\n"))
            .unwrap_or(false);
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&self.path)
            .map_err(|error| {
                storage(&format!(
                    "could not open {} for writing: {error}",
                    self.path.display()
                ))
            })?;
        let line = if needs_newline {
            format!("\n{ip}\n")
        } else {
            format!("{ip}\n")
        };
        file.write_all(line.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| {
                storage(&format!(
                    "could not write {}: {error}",
                    self.path.display()
                ))
            })?;
        drop(file);
        self.bans.push(ip);
        self.stamp = stamp_of(&self.path);
        Ok(true)
    }

    /// Removes every line naming this address, keeping comments, blank
    /// lines and other entries exactly as written. `Ok(false)` means it
    /// was not banned.
    pub fn remove(&mut self, ip: IpAddr) -> Result<bool, EngineError> {
        if !self.contains(ip) {
            return Ok(false);
        }
        let text = fs::read_to_string(&self.path).map_err(|error| {
            storage(&format!(
                "could not read {}: {error}",
                self.path.display()
            ))
        })?;
        let kept: Vec<&str> = text
            .lines()
            .filter(|line| {
                let entry = line.split('#').next().unwrap_or("").trim();
                parse_ban_ip(entry).ok() != Some(ip)
            })
            .collect();
        let mut next = kept.join("\n");
        if !next.is_empty() {
            next.push('\n');
        }
        write_atomic(&self.path, next.as_bytes())?;
        self.bans.retain(|banned| *banned != ip);
        self.stamp = stamp_of(&self.path);
        Ok(true)
    }

    /// Reloads the file when its stamp changed since the last read
    /// (a hand edit, or the file appearing/disappearing). `Ok(None)`
    /// means nothing changed. The returned invalid lines are for the
    /// activity log; the caller reapplies the filter either way.
    pub fn reload_if_changed(&mut self) -> Result<Option<Vec<String>>, EngineError> {
        let stamp = stamp_of(&self.path);
        if stamp == self.stamp {
            return Ok(None);
        }
        let (bans, invalid) = match fs::read_to_string(&self.path) {
            Ok(text) => {
                let parsed = parse_bans_text(&text);
                (parsed.bans, parsed.invalid)
            }
            // Deleting the file clears the list; that is a deliberate
            // edit like any other.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Vec::new(), Vec::new()),
            Err(error) => {
                // Remember this stamp so a snapshot poll does not retry
                // (and re-report) the same unreadable file every second;
                // the next edit changes the stamp and tries again.
                self.stamp = stamp;
                return Err(storage(&format!(
                    "could not read {}: {error}",
                    self.path.display()
                )));
            }
        };
        self.bans = bans;
        self.stamp = stamp;
        Ok(Some(invalid))
    }
}

fn storage(message: &str) -> EngineError {
    EngineError::Storage {
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(a, b, c, d))
    }

    #[test]
    fn parses_v4_and_v6_and_canonicalizes() {
        assert_eq!(parse_ban_ip("203.0.113.7").expect("v4"), v4(203, 0, 113, 7));
        assert_eq!(
            parse_ban_ip("  2001:0db8:0000::0001 ").expect("v6"),
            IpAddr::V6("2001:db8::1".parse::<Ipv6Addr>().expect("literal"))
        );
        // The mapped spelling names the same peer as the plain v4 one.
        assert_eq!(
            parse_ban_ip("::ffff:203.0.113.7").expect("mapped"),
            v4(203, 0, 113, 7)
        );
    }

    #[test]
    fn rejects_anything_that_is_not_one_address() {
        for text in [
            "",
            "   ",
            "not-an-ip",
            "999.1.1.1",
            "203.0.113.7:6881",
            "203.0.113.0/24",
            "0.0.0.0",
            "::",
        ] {
            assert!(parse_ban_ip(text).is_err(), "{text:?} must be refused");
        }
    }

    #[test]
    fn text_format_skips_comments_blanks_and_duplicates() {
        let parsed = parse_bans_text(
            "# naglowek\n\
             \n\
             203.0.113.7\n\
             2001:db8::1   # ten tez\n\
             ::ffff:203.0.113.7\n\
             bogus-line\n\
             999.1.1.1\n\
               198.51.100.23  \n",
        );
        assert_eq!(
            parsed.bans,
            vec![
                v4(203, 0, 113, 7),
                IpAddr::V6("2001:db8::1".parse::<Ipv6Addr>().expect("literal")),
                v4(198, 51, 100, 23),
            ]
        );
        assert_eq!(parsed.invalid, vec!["bogus-line", "999.1.1.1"]);
    }

    #[test]
    fn a_missing_file_is_an_empty_list_and_opening_does_not_write() {
        let dir = temp_dir("bans-empty");
        let (store, invalid) = BanStore::open(&dir).expect("open");
        assert!(store.list().is_empty());
        assert!(invalid.is_empty());
        assert!(
            !dir.join(FILE_NAME).exists(),
            "opening must not create the file"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_file_creates_the_header_once() {
        let dir = temp_dir("bans-ensure");
        let (mut store, _) = BanStore::open(&dir).expect("open");
        let path = store.ensure_file().expect("ensure");
        let text = fs::read_to_string(&path).expect("read");
        assert!(text.starts_with('#'), "header comment first: {text:?}");
        assert!(parse_bans_text(&text).bans.is_empty());
        // A second ensure must not clobber edits.
        fs::write(&path, "203.0.113.7\n").expect("edit");
        store.ensure_file().expect("ensure again");
        assert_eq!(
            fs::read_to_string(&path).expect("read again"),
            "203.0.113.7\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adding_appends_a_line_and_survives_reopening() {
        let dir = temp_dir("bans-append");
        let (mut store, _) = BanStore::open(&dir).expect("open");
        assert!(store.add(v4(203, 0, 113, 7)).expect("add v4"));
        let v6 = parse_ban_ip("2001:db8::1").expect("v6");
        assert!(store.add(v6).expect("add v6"));
        assert!(!store.add(v4(203, 0, 113, 7)).expect("duplicate"));
        let text = fs::read_to_string(dir.join(FILE_NAME)).expect("read");
        assert!(text.contains("203.0.113.7\n"), "one IP per line: {text:?}");
        assert!(text.contains("2001:db8::1\n"));
        drop(store);

        let (reopened, invalid) = BanStore::open(&dir).expect("reopen");
        assert_eq!(reopened.list(), vec!["203.0.113.7", "2001:db8::1"]);
        assert!(invalid.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adding_to_a_file_without_trailing_newline_starts_a_new_line() {
        let dir = temp_dir("bans-no-newline");
        fs::write(dir.join(FILE_NAME), "# komentarz").expect("write");
        let (mut store, _) = BanStore::open(&dir).expect("open");
        store.add(v4(203, 0, 113, 7)).expect("add");
        let text = fs::read_to_string(dir.join(FILE_NAME)).expect("read");
        assert_eq!(text, "# komentarz\n203.0.113.7\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn removal_keeps_comments_and_other_lines() {
        let dir = temp_dir("bans-remove");
        fs::write(
            dir.join(FILE_NAME),
            "# moje bany\n203.0.113.7 # zly peer\n\n198.51.100.23\n",
        )
        .expect("write");
        let (mut store, _) = BanStore::open(&dir).expect("open");
        assert!(store.remove(v4(203, 0, 113, 7)).expect("remove"));
        assert!(!store.remove(v4(203, 0, 113, 7)).expect("remove again"));
        let text = fs::read_to_string(dir.join(FILE_NAME)).expect("read");
        assert_eq!(text, "# moje bany\n\n198.51.100.23\n");
        assert_eq!(store.list(), vec!["198.51.100.23"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hand_edit_is_reloaded_and_a_delete_clears_the_list() {
        let dir = temp_dir("bans-reload");
        let (mut store, _) = BanStore::open(&dir).expect("open");
        store.add(v4(203, 0, 113, 7)).expect("add");
        assert!(
            store.reload_if_changed().expect("no change").is_none(),
            "our own append is not a hand edit"
        );

        // The user edits the file: one ban swapped, one broken line.
        fs::write(dir.join(FILE_NAME), "198.51.100.23\nnie-ip\n").expect("hand edit");
        let invalid = store
            .reload_if_changed()
            .expect("reload")
            .expect("changed");
        assert_eq!(invalid, vec!["nie-ip"]);
        assert_eq!(store.list(), vec!["198.51.100.23"]);

        fs::remove_file(dir.join(FILE_NAME)).expect("delete");
        assert!(store.reload_if_changed().expect("reload").is_some());
        assert!(store.list().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
