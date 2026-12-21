# ANOVA

ANOVA is a calm, modern BitTorrent client for Windows, built with Rust,
Tauri 2 and Vue 3 on top of the libtorrent engine.

> **Status: pre-release (0.9.0).** There is no installer yet and no
> downloadable build. Version 1.0.0 will be the first installable release.
> Until then ANOVA is built from source (see below), and behaviour may
> still change between minor versions.

<!-- Screenshots: add images under docs/screenshots/ and reference them here,
     e.g. ![Main window](docs/screenshots/main-window.png)
     ![Tracker status](docs/screenshots/trackers.png) -->

## Features

- Add torrents from magnet links and `.torrent` files, with a preview of
  the contents and per-file selection before anything downloads.
- Pause and resume tasks; downloads survive restarts, including resume
  data, so they continue where they left off.
- Global and per-torrent download/upload limits. Per-torrent limits can be
  set right in the add dialog.
- Live tracker status: every tracker shows whether it works, warns or
  fails, how many peers it returned, and seed/leecher counts when
  available. Trackers are sorted by state and can be removed in bulk.
  ANOVA announces to every tracker tier, so a pasted public tracker list
  contributes peers from all of its entries, not just the first one.
- Multi-select tasks with Ctrl/Shift click or by dragging a frame, then
  pause, resume or remove them together.
- Customisable task columns: reorder by dragging headers, choose visible
  columns with a right-click, resize by dragging edges. The layout is
  remembered between runs.
- Colour themes, with a warm graphite and amber default and a readable
  light theme.
- Context menu with recheck and reannounce, and tracker editing.

ANOVA is a regular BitTorrent client: like other clients, it connects to
peers directly and does not hide your IP address.

## Roadmap

Planned, not yet implemented:

- Installer and the first public release (1.0.0).
- More detailed activity events.
- Changing a task's download folder after adding it.
- Force start, queue ordering, categories/tags, exporting `.torrent` files
  and copying magnet links, and per-file priorities.

## Building from source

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

Making the engine dependencies reproducible from a clean checkout is a
prerequisite for the first public release. Until then, building ANOVA
requires recreating that `deps/` directory yourself, which is neither
quick nor documented end to end. The first engine build also takes a long
time, because libtorrent and its dependencies compile from source.

### Commands

Once the dependencies above are in place, from the repository root:

```bat
cd app
npm install
app.bat build
```

`app.bat` modes include `build` (debug), `release` (optimised binary),
`test`, `test-core`, `test-engine`, `test-shell`, `test-web`, `fmt` and
`clippy`. Run `app.bat help` for the full list. Each run writes a log
under `app/logs/`.

The frontend alone (no Rust, no engine) can be previewed in a browser with
mock data:

```bat
cd app
npm install
npm run dev:mock
```

then open `http://127.0.0.1:5173/?mock=1`. The mock never activates inside
the real app.

## Versioning and changelog

ANOVA follows [Semantic Versioning](https://semver.org/). The version is
bumped at release time, not per commit; changes collect under
`Unreleased` between releases. See [CHANGELOG.md](CHANGELOG.md) for what
changed in each version.

## Contributing

ANOVA is pre-release and developed in the open only from the first public
release onwards. Once the repository is public, issues and small pull
requests are welcome; please keep changes focused and include tests where
practical. There is no support SLA — this is a personal project.

## License

License to be decided before the first public release.
