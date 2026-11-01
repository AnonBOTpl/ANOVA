# Third-party notices — ANOVA

ANOVA is distributed together with the components below. Each is used as
published, except the BitTorrent binding, which carries a local patch (see
MPL-2.0 below). This file is installed next to `anova.exe`.

## BitTorrent engine

| Component | Version | License |
|---|---|---|
| libtorrent-rasterbar | 2.1.2 | BSD-3-Clause |
| rbtorrent and libctorrent-sys (`namazso/rsbtd`, locally patched) | workspace version | MPL-2.0 |

- libtorrent: <https://github.com/arvidn/libtorrent> — Copyright (c) 2003-2020,
  Arvid Norberg and contributors. The BSD-3-Clause notice and the notices of
  the components libtorrent embeds are reproduced in
  `licenses/libtorrent-copyright.txt`.
- rbtorrent: <https://github.com/namazso/rsbtd> — Copyright (C) 2026 namazso.
  Licensed under the Mozilla Public License 2.0, with a local patch applied by
  this project. MPL-2.0 requires the source of the covered files to be
  available: it is <https://github.com/namazso/rsbtd> plus the patch kept in
  the build environment, and the license text is at
  <https://mozilla.org/MPL/2.0/>.

## Desktop shell and frontend

| Component | Version | License |
|---|---|---|
| Tauri | 2.x | MIT or Apache-2.0 |
| WebView2 runtime (Microsoft Edge) | installed by Windows | Microsoft license |
| Vue | 3.5.x | MIT |
| Vite | 8.x | MIT |
| TypeScript | 6.x | Apache-2.0 |

The WebView2 runtime is not part of this package: on Windows 11 it is a
system component, and the installer only requires it to be present.

## Rust crates linked into the application

| Component | License |
|---|---|
| serde, serde_json | MIT or Apache-2.0 |
| tokio | MIT |
| OpenSSL | Apache-2.0 |
| Boost (libtorrent dependency) | BSL-1.0 |

The authoritative list with versions is `Cargo.lock` in the application
workspace; the licenses of all transitive crates are the ones published by
those crates.

## UI icons and artwork

The ANOVA mark, the application icon and the toolbar glyphs are the project's
own work. No third-party icon set is bundled.
