# Changelog

All notable changes to ANOVA are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and ANOVA follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
## [1.0.1] - 2026-12-28

ANOVA 1.0.1 ships with a brand-new installer: Anon Installer, built
for ANOVA instead of the generic NSIS setup.

### Changed

- New installer and uninstaller with the ANOVA look: one dark window,
  automatic Polish/English, per-user install with no administrator
  rights, and in-place updates that detect the previous installation
  (including installs made by the old NSIS installer).
- The uninstaller can optionally remove settings and data, and asks
  for administrator confirmation only if Windows-protected leftover
  folders need cleaning up.
- Honest trade-off: the new installer is larger than the old one
  (about 16 MB instead of 5.5 MB).

### Fixed

- The engine test suite compiles and passes again: several tests
  still used the pre-0.12 snapshot shape and missed the newer
  `select_all` and `sequential` fields. Application behaviour is
  unchanged.

## [1.0.0] - 2026-12-27

ANOVA 1.0.0: the first stable release. Peers and IP bans, tray and
update checks, polished screenshots and a social preview, plus the
fixes below.

### Added

- After an update, a banner offers the release notes of the new
  version ("Updated to X.Y.Z — see what's new"), fetched from GitHub
  Releases and shown in a dialog. Closing it records the version as
  seen; a first install stays silent.

### Fixed

- The per-file fragment bar is gone: Files now shows a plain progress
  bar proportional to the downloaded share, and the file percent shows
  one decimal below 10%.
- A completed, seeding task reports zero download speed immediately
  instead of keeping the last average; upload is unchanged.
- English UI leftovers: tracker statuses, the Summary seed/peers/
  leeches label and "selected of total", the added date locale, and
  several smaller labels now translate.

## [0.13.0] - 2026-12-27

### Added

- Peers tab in the details panel: connected peers of the selected task
  with IP, port, connection type, flags, client, progress, rates and
  totals, in sortable, resizable columns.
- Ban a peer IP from the Peers tab (right-click a row). Bans live in
  a plain text `bans.txt` (one IP per line, `#` comments) that
  Settings opens in your editor; hand edits apply without a restart,
  invalid lines are skipped and reported in the activity log, and
  unbanning is deleting the line.
- Optional eMule-style `ipfilter.dat` blocklist chosen in Settings:
  its ranges (level below 127) join `bans.txt` in the same session
  IP filter, the rule count is shown, and editing the file reloads
  it without a restart.

### Fixed

- Right-clicking empty areas no longer shows the WebView's native
  menu; ANOVA's own menus and text fields (paste/copy) still work.
- The Settings dialog is wider and lays its sections out in two
  columns, so it stops scrolling on a normal window.
- Launching ANOVA again while it is already running (for example in
  the tray) now brings the existing window back instead of opening a
  second copy.

## [0.12.0] - 2026-12-26

### Added

- System tray: closing the window now hides ANOVA to the tray and it
  keeps running in the background. The tray menu shows the window again
  or quits the app; hiding can be turned off in Settings.
- Update check: on startup ANOVA asks GitHub whether a newer release
  exists and shows a small banner linking to it. Can be turned off in
  Settings.
- The Summary tab now also shows the category, working trackers,
  piece count and size, the date the task was added and its info-hash.
- A separate % column in the Files tab, next to the piece bar.

### Changed

- The file tree is virtualized and task snapshots carry the file list
  only for the selected task, so torrents with thousands of files no
  longer freeze the interface, in the add window or in the Files tab.
- Speed columns are now labelled Download / Upload with arrows in the
  colour of the values.
- The Trackers tab uses fixed columns (Tracker, State, Peers, Updated);
  the always-empty seed/leech field and the tier number are gone.
- The window remembers its size, position and maximized state across
  restarts.
- Built with Rust 1.101.

### Fixed

- The piece bar in the Files tab now matches the downloaded percentage.
- Pausing a task zeroes its speed display immediately instead of
  letting it decay over several seconds.
- Adding a task whose files already sit in the default download folder
  no longer shows phantom progress before anything is added; the add
  preview works in an empty folder and the chosen destination is
  checked on commit, so existing data is adopted deliberately and an
  empty folder starts at 0%.
- Task names survive a restart even for tasks that are not selected.
- Resizing the add window with a large file tree expanded is smooth.
- Clicking anywhere in a column header sorts, not only on its label.

## [0.11.1] - 2026-12-23

### Changed

- The title bar mark is now a small galaxy drawn in the theme colours
  instead of the letter A.

### Fixed

- Pausing a busy download now stops it immediately. Peer connect and
  disconnect events no longer flood the activity log and the window's
  event queue, and closing the app during a download no longer spams
  the console with window errors.
- Removing a task whose engine handle was already gone now deletes its
  downloaded data too, instead of leaving the files behind.
- Trackers with schemes ANOVA does not announce to (anything but http,
  https, udp and ws/wss) are skipped with a note in Activity when they
  come from a .torrent file or magnet link, and rejected when typed in.
- Opening a file from the Files tab is confined to the tasks' download
  folders, and the window runs under a strict content security policy.
- A storage move the engine does not confirm within three minutes no
  longer hangs the task forever; it reports that the move may still be
  running and keeps the task locked until the engine answers.

## [0.11.0] - 2026-12-23

### Added

- Magnet links open the standard add window immediately, with a metadata
  progress line and an "Add now" button that adds the task before metadata
  arrives; trackers pasted in the window help fetch the metadata.
- Sequential download per task, from the task menu or the add window;
  pieces arrive in order so the start of a film can be previewed.
- Polish/English interface: pick the language in settings, or let ANOVA
  follow the system language. English is the fallback for anything not
  yet translated.
- Double-clicking a task opens its destination folder.
- The Files tab progress bar shows which parts of a file are downloaded,
  not just a percentage.
- Categories with optional destination folders: assign from the task menu
  or the add window, filter by category pills, manage in settings.
- A Windows installer (NSIS) with the new galaxy artwork; it installs
  per user, no administrator rights needed.
- New application icon.

### Changed

- The Remaining column now shows the size still to download instead of
  the ETA, which is already shown in the task name line.

### Fixed

- Double-clicking a file in the Files tab opens it again (the selection
  frame was swallowing the double click).
- A destination folder chosen in the add window is now honoured by the
  engine too; data no longer lands in the default folder while the task
  points elsewhere.
- Opening a task folder goes inside the torrent's own top folder.

## [0.10.0] - 2026-12-22

### Added

- Detailed activity log: task, tracker, peer, piece, hash and error
  events with times and categories. Repeats merge into one entry with a
  count instead of flooding the log, peers and pieces are opt-in filters,
  and warnings and errors stand out in colour.
- Move a task's data to another folder: the download keeps its state,
  pauses only for the move, and never overwrites files that are already
  at the destination.
- Point a task at data that is already on disk ("Point to existing
  data…"): nothing is moved, the files found there are verified piece
  by piece, and whatever is missing downloads again.
- A system folder picker ("Browse…") for the destination folder,
  the download folder in settings, and the destination when adding a
  task.
- Copy a task's magnet link, and export its `.torrent` file to a chosen
  location, from the task context menu.
- Per-file download priorities in the Files tab: right-click a file, a
  folder or a highlighted group to set High, Normal, Low or Do not
  download (which unchecks it). A Priority column shows the state and
  sorts on click; priorities survive restarts.
- Files tab shows per-file progress (bar and percent, sortable), and a
  double-click opens the file; the context menu also offers Open and
  Show in Explorer. Opening an incomplete executable asks first.

### Fixed

- Dialogs with a form no longer close when the backdrop is clicked, so
  selecting a path cannot throw the dialog away.

### Changed

- One column rule across the app: headers and values align left, headers
  sit exactly above their values, columns are anchored left at exact
  widths and widening a column reveals more content and shifts the rest.
  File columns reorder, resize and hide like the task table's, layouts
  are remembered, separators show only in header rows, and the resize
  cursor appears on every column edge.
- The app version now also shows next to the name in the title bar.

## [0.9.0] - 2026-12-22

The first versioned release. ANOVA was developed without public releases
before this point, so this entry also summarizes what the app already did.

### Added

- Live tracker status: every tracker shows whether it works, warns or
  fails, how many peers it returned, and seed/leecher counts when available.
  Trackers are sorted by state and can be removed in bulk with Ctrl/Shift
  selection, right-click or Delete.
- Multi-select for tasks: Ctrl/Shift click and drag a frame to select many
  tasks at once, then pause, resume or remove them together.
- Customisable task columns: drag headers to reorder, right-click to choose
  which columns are visible, drag edges to resize. The layout is remembered.
- Per-torrent download and upload limits, set right in the add dialog.
- The app version is shown in Settings.

### Changed

- A new look: warm graphite with an amber accent, calmer rows with the
  progress bar under the task name, status in words, session limits in the
  status bar and dialogs that fit their content. All colour themes were
  reworked around the same roles, including a readable light theme.
- Adding a torrent is shorter: choosing a `.torrent` file goes straight to
  file selection, and the magnet dialog no longer leaves empty space.
- Public tracker lists work as expected: ANOVA announces to every tracker
  tier, so a pasted list of trackers all contribute peers instead of only
  the first one.

### Fixed

- Tasks added from a `.torrent` file no longer lose their name and fail to
  start after restarting the app.
- Tracker statuses no longer flip to a false error a minute after starting
  a task.
- The activity log is no longer flooded with tracker status entries.
- Editing session or task limits is no longer overwritten while typing.

### Before 0.9.0

Developed without public releases; summarized here for completeness:

- Add torrents from magnet links and `.torrent` files, with a preview of
  the contents and per-file selection before downloading.
- Pause and resume, global and per-torrent speed limits, tracker editing.
- Tasks survive restarts, including resume data, so downloads continue
  where they left off.
- Colour themes, a classic table layout and a context menu with recheck
  and reannounce.

<!-- When the project gets a public repository, add compare links here, e.g.
[Unreleased]: https://example.com/anova/compare/v0.9.0...HEAD
[0.9.0]: https://example.com/anova/releases/tag/v0.9.0
-->
