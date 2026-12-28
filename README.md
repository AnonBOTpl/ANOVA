<div align="center">

<img src="app/src-tauri/icons/icon.png" alt="ANOVA" width="128">

# ANOVA

**A calm, modern BitTorrent client for Windows**
Built with Rust, Tauri 2 and Vue 3 on top of the libtorrent engine.

[![Release](https://img.shields.io/github/v/release/AnonBOTpl/ANOVA?label=release&color=f5a623)](https://github.com/AnonBOTpl/ANOVA/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/AnonBOTpl/ANOVA/total?label=downloads&color=f5a623)](https://github.com/AnonBOTpl/ANOVA/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white)](#download)
[![Rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app/)

**[English](README.md) · [Polski](README.pl.md)**

**🌐 Website: [anonbotpl.github.io/ANOVA](https://anonbotpl.github.io/ANOVA/)**

</div>

## ⬇️ Download

👉 **[Download the latest Windows installer](https://github.com/AnonBOTpl/ANOVA/releases/latest)**

The installer (`ANOVA_<version>_x64-setup.exe`) installs per user — no
administrator rights needed. See [CHANGELOG.md](CHANGELOG.md) for what
changed in each version.

> **SmartScreen note:** the installer is not code-signed yet, so Windows
> SmartScreen may warn that it does not recognise the app. This is expected
> for a new, unsigned installer. If you downloaded it from the official
> Releases page above, choose **More info → Run anyway** to continue.

> **Status: 1.0.1.** The first stable release, now with its own installer.

## 📸 Screenshots

![Files, priorities, progress](docs/screenshots/anova-files-en.png)

![Task summary](docs/screenshots/anova-summary-en.png)

![Peers, flags, bans](docs/screenshots/anova-peers-en.png)

![Themes, tray, updates](docs/screenshots/anova-settings-en.png)

## ✨ Features

- Add torrents from magnet links and `.torrent` files, with a preview of
  the contents and per-file selection before anything downloads. Magnet
  links open the standard add window immediately, with a metadata progress
  line and an "Add now" button; trackers pasted in the window help fetch
  the metadata.
- Polish/English interface: pick the language in settings, or let ANOVA
  follow the system language.
- Pause and resume tasks; downloads survive restarts, including resume
  data, so they continue where they left off.
- Sequential download per task, so the start of a film can be previewed
  before the whole file arrives.
- Categories with optional destination folders, assigned from the task
  menu or the add window, with category filter pills.
- Global and per-torrent download/upload limits. Per-torrent limits can be
  set right in the add dialog.
- Live tracker status: every tracker shows whether it works, warns or
  fails, how many peers it returned, and seed/leecher counts when
  available. Trackers are sorted by state and can be removed in bulk.
  ANOVA announces to every tracker tier, so a pasted public tracker list
  contributes peers from all of its entries, not just the first one.
- Peers tab: connected peers of the selected task with sortable columns,
  right-click IP banning into a plain text `bans.txt`, and optional
  eMule-style `ipfilter.dat` blocklist support.
- Detailed activity log with categories, levels and filters; repeated
  events merge into one entry instead of flooding the log.
- Move a task's data to another folder, or point a task at data that is
  already on disk and let ANOVA verify it.
- Per-file download priorities and per-file progress in the Files tab,
  where the progress bar shows which parts of a file are downloaded.
- Copy a task's magnet link and export its `.torrent` file from the task
  menu.
- Multi-select tasks with Ctrl/Shift click or by dragging a frame, then
  pause, resume or remove them together.
- Customisable columns across the app: reorder by dragging headers, choose
  visible columns with a right-click, resize by dragging edges. The layout
  is remembered between runs.
- System tray with background running, and an optional check for new
  releases on startup.
- Colour themes, with a warm graphite and amber default and a readable
  light theme.
- Context menu with recheck and reannounce, and tracker editing.

ANOVA is a regular BitTorrent client: like other clients, it connects to
peers directly and does not hide your IP address.

## 🗺️ Roadmap

Planned, not yet implemented:

- More interface languages beyond Polish and English.
- A built-in torrent search.
- Task priority that shares bandwidth between downloads.

## 🔨 Building from source

ANOVA currently builds on **Windows only**. You need:

- Rust (stable, MSVC toolchain)
- Node.js and npm
- Visual Studio 2022 or newer (Build Tools or Community) with the
  Desktop development with C++ workload (MSVC, CMake, Ninja). The build
  scripts locate the installation automatically via `vswhere`, so the
  edition, version and install drive do not matter.

### The engine dependencies are not in this repository

This is the honest part: a fresh clone **does not build out of the box**.
The libtorrent engine and its native dependencies (vcpkg packages such as
libtorrent and OpenSSL, libclang, the Rust bindings and a local Cargo home)
live in `poc/libtorrent/deps/`, which is roughly 15 GB and deliberately
kept out of git. The build scripts expect that directory to exist:

- `app/app.bat` drives the build and calls
  `app/scripts/build-engine.ps1`, which points the toolchain at
  `poc/libtorrent/deps/` (vcpkg prefix `x64-windows-static-md`, libclang,
  local `CARGO_HOME`).
- The scripts that originally fetched and built those dependencies are in
  `poc/libtorrent/scripts/` (`prepare-deps.ps1`, `clone-rsbtd.ps1`,
  `build-binding.ps1`), but they were written for the author's machine and
  are not yet a turnkey setup for a fresh clone.

Until the engine dependencies are reproducible from a clean checkout,
building ANOVA requires recreating that `deps/` directory yourself, which
is neither quick nor documented end to end. The first engine build also
takes a long time, because libtorrent and its dependencies compile from
source. For most people the installer from the Releases page is the way in.

### Commands

Once the dependencies above are in place, from the repository root:

```bat
cd app
npm install
app.bat build
```

`app.bat` modes include `build` (debug), `release` (optimised binary),
`installer` (legacy NSIS setup, kept as a fallback), `test`, `test-core`, `test-engine`, `test-shell`,
`test-web`, `fmt` and `clippy`. Run `app.bat help` for the full list. Each
run writes a log under `app/logs/`.

The frontend alone (no Rust, no engine) can be previewed in a browser with
mock data:

```bat
cd app
npm install
npm run dev:mock
```

then open `http://127.0.0.1:5173/?mock=1`. The mock never activates inside
the real app.

## 📦 Versioning and changelog

ANOVA follows [Semantic Versioning](https://semver.org/). The version is
bumped at release time, not per commit; changes collect under
`Unreleased` between releases. See [CHANGELOG.md](CHANGELOG.md) for what
changed in each version.

## 🤝 Contributing

Issues and small pull requests are welcome; please keep changes focused and
include tests where practical. See [CONTRIBUTING.md](CONTRIBUTING.md).
There is no support SLA — this is a personal project.

## 📄 License

ANOVA is licensed under the [MIT License](LICENSE). Third-party components
(libtorrent, the Rust bindings, Tauri, Vue and others) keep their own
licenses; see [THIRD-PARTY.md](app/src-tauri/THIRD-PARTY.md).
