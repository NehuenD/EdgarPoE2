<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/02-design1-brass.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/brand/02-design1-brass-light.svg">
    <img alt="Edgar — a companion for Path of Exile 2" src="docs/brand/02-design1-brass.svg" width="520">
  </picture>
</p>

Windows desktop companion and overlay tool for Path of Exile 2, built with Rust and [Rune](https://github.com/anomalyco/rune).

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#features">Features</a> ·
  <a href="#data--network">Data &amp; Network</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="#known-issues">Known issues</a> ·
  <a href="#layout">Layout</a> ·
  <a href="#license">License</a> ·
  <a href="#support">Support</a> ·
  <a href="#disclaimer">Disclaimer</a>
</p>

> **TODO:** New screenshots of the current UI are needed before launch (previous screenshots in `docs/screenshots/` were removed).

## Download

Grab the latest `Edgar-<version>.zip` from [Releases](https://github.com/NehuenD/EdgarPoE2/releases), extract it anywhere and run `Edgar.exe`. Windows 10/11, x64. No installer, no account, no signup.

The build is unsigned, so Windows may warn the first time. Click "More info", then "Run anyway". Source is public if you'd rather build it yourself.

## Features

- **Campaign** — Route tracker and click-through HUD following `Client.txt`, with a timed zone-story companion
- **Builds** — Path of Building code import, gear comparison, and passive/gem summary
- **Search** — Saved regex presets (`Shift+1..8`) and modifier search composer (Tablets, Waystones, Relics, Vendor)
- **Crafting, Filter & Reference** — Weighted crafting bench (Roll, Chaos, Exalt, Annul, Desecrate, Omens, 1,000× Chaos sim), loot filter editor, chat macros (`Ctrl+Shift+1..9`), and local Markdown guides viewer
- **Capture** — Screen OCR scanner and Well of Souls modifier matcher (`Ctrl+F12`)
- **Overlays & Diagnostics** — Notes, speedrun timer, whiteboard, selection wheel, keybinding map, and Diagnostics report

## Data & Network

- Reads `Client.txt` for campaign and split tracking; reads clipboard or screen (Windows OCR) only on hotkey.
- Does not read or inject into game memory.
- Runs completely local/offline in the current build (no sockets opened; Economy & Trade2 tools are gated off in `app/src/features.rs`).
- Settings, state, and logs are stored locally in `%APPDATA%\Edgar`.

## Build from source

Every distributed binary is built from an annotated tag `v<version>` in this repository for
reproducible builds and source traceability. The build is self-contained:
`tools/bootstrap.ps1` fetches the pinned Rune checkout and vendors the crates pinned by
`app/Cargo.lock` into `.deps/` **inside the clone**. There is no sibling `rune-workspace`
requirement and nothing is installed globally.

The first build downloads about 1.6 GB into `.deps/` (the pinned Rune checkout plus the
vendored crate sources) and therefore needs network access. Later builds reuse `.deps/`
and run fully offline with `--locked`.

If you build from GitHub's plain source ZIP rather than a git checkout, the build still
works but has no git history; the About card will read `untagged · unknown`. That is
expected. Official release binaries are built from the annotated tag and carry the real
tag and commit.

### Prerequisites

- Windows 10 or 11, x64.
- [Git for Windows](https://git-scm.com/download/win).
- [Rust 1.99.1](https://rustup.rs) through rustup. `rust-toolchain.toml` pins it, so
  `rustup` selects it automatically; run `rustup toolchain install 1.99.1` if prompted.
- Visual Studio 2022 Build Tools with **Desktop development with C++** (MSVC v143 and a
  Windows 10/11 SDK). `link.exe` is required. `rc.exe` is optional; without it the build
  succeeds but the executable icon is not embedded.
- PowerShell 5.1 or later. If your execution policy is `AllSigned`, pass
  `-ExecutionPolicy Bypass` (process-scoped only) or use `tools\build.cmd`.
- About 8 GB free disk: `.deps/` is about 1.6 GB, and `app/target/` grows with debug and
  release builds.

### One command

```powershell
git clone https://github.com/NehuenD/EdgarPoE2.git
cd EdgarPoE2
powershell -ExecutionPolicy Bypass -File .\tools\build.ps1 -Test
```

Or double-click / run `.\tools\build.cmd -Test`. The release binary lands at
`app\target\release\edgar.exe`.

Useful variants:

```powershell
.\tools\build.ps1                 # release build, no tests
.\tools\build.ps1 -DebugBuild     # debug binary at app\target\debug\edgar.exe
.\tools\build.ps1 -Test           # cargo test --offline --locked, then release build
.\tools\check.ps1                 # release gate: same as -Test
```

To prepare `.deps/` without building:

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\bootstrap.ps1
```

### Pinned inputs

`tools/bootstrap.ps1` is the single source of truth; `SOURCE.md` records the same facts.

- **Rune:** `https://github.com/anomalyco/rune.git` at commit
  `911058d72b96ae49664bee8b5afd9222012acd4e` (`911058d7`). The script fetches that exact
  commit, verifies `git rev-parse HEAD`, and checks that Rune's own patched
  `vendor/{wgpu-hal,naga,winit,sctk-adwaita,parley_engine}` trees are present.
- **Rust:** `1.99.1`, pinned by `rust-toolchain.toml`.
- **Crates:** `app/Cargo.lock`, vendored with `cargo vendor --locked`. Every vendored
  package carries Cargo's `.cargo-checksum.json`.
- **Configuration:** `app/.cargo/config.toml` redirects crates.io to `.deps/vendor` and
  sets `offline = true`, so a resolved build never touches the network.

Manual equivalent of the bootstrap, if you need to audit or mirror it:

```powershell
git init .deps\rune
git -C .deps\rune remote add origin https://github.com/anomalyco/rune.git
git -C .deps\rune fetch --depth 1 origin 911058d72b96ae49664bee8b5afd9222012acd4e
git -C .deps\rune checkout --detach 911058d72b96ae49664bee8b5afd9222012acd4e
cargo vendor --locked --manifest-path app\Cargo.toml .deps\vendor
```

Then, from `app/`:

```powershell
cargo build --release --offline --locked
```

### Releases and source identity

Releases are cut from an annotated tag, never from a dirty tree. The tag, commit, Rune
commit and `Cargo.lock` digest are written into `BUILD.txt` in the release zip, and the
tag plus commit are embedded in the binary. The **Settings → About** card shows
`Build: v<version> · <commit>`; the Diagnostics **Copy report** includes the full commit.

```powershell
# From a clean, committed tree whose app/Cargo.toml version is 0.8.5:
git tag -a v0.8.5 -m "Edgar 0.8.5"
git push origin v0.8.5

powershell -ExecutionPolicy Bypass -File .\tools\release.ps1
```

`tools/release.ps1` refuses to run unless `v<version>` is an annotated tag pointing at
`HEAD` and the tree is clean. It runs the release gate, builds, stages `dist/Edgar/`,
creates `dist/Edgar-<version>.zip`, and writes `dist/Edgar-<version>-source.zip` from the
same tag via `git archive`.

`tools/package.ps1` also refuses an untagged tree by default, so a binary cannot be
packaged without a matching release tag. For a local smoke-test zip, pass
`-AllowUntagged`; its `BUILD.txt` is marked as modified/untagged.

A build from GitHub's plain source ZIP has no `.git` directory, so the About card shows
`Build: untagged · unknown`. That is expected: use a git checkout at the release tag (or
the release source archive) when you need the stamped identity; official binaries are
built from the tag.

### Troubleshooting the build

- **`cargo vendor` or the first build cannot reach crates.io:** the first bootstrap needs
  network access. On a closed network, run `tools/bootstrap.ps1` on a connected machine
  and copy the resulting `.deps/` folder with the clone.
- **`link.exe` not found:** install the VS 2022 Build Tools C++ workload and run the build
  from a normal PowerShell, not a stripped-down environment.
- **`LNK1104: cannot open file ...lnk{...}.tmp`:** the MSVC linker needs a writable `TMP`.
  The scripts set `TMP`/`TEMP`/`TMPDIR` to `.deps\tmp`; if you invoke `cargo` by hand, set
  them yourself.
- **Execution policy blocks the script:** use `tools\build.cmd` or run
  `powershell -ExecutionPolicy Bypass -File .\tools\build.ps1`.
- **Rune checkout was modified:** `tools/bootstrap.ps1 -Force` discards `.deps/rune` and
  re-fetches the pinned commit. `-Force` also re-runs `cargo vendor`.
- **Rust version mismatch:** run the build from the repository root so `rustup` reads
  `rust-toolchain.toml`, or run `rustup toolchain install 1.99.1`. The bootstrap accepts
  `-AllowToolchainMismatch` when you deliberately use another toolchain.

## Known issues

- **Hidden unrevised features:** Passive Skill Tree (`Ctrl+3`), Liquids anoint calculator, Class/Ascendancy picker (`Shift+K`), Economy & Trade2 (`Ctrl+E`), and Crafting Essences (`CRAFT-1` in `app/src/crafting.rs` — every essence-sourced modifier carries only a `default: 0` spawn weight with no essence-to-base mapping) are hidden behind feature gates in `app/src/features.rs` (see [docs/feature-gating.md](docs/feature-gating.md)). Tree-based features are disabled pending a clear data license.
- **Live-screen tests are opt-in.** The tests that capture the desktop run only when
  `EDGAR_SCREEN_TESTS=1`. Outside an interactive session the desktop calls fault rather than
  return an error, and `cargo test` should not read a contributor's screen by default.

## Layout

- `app/` — Rust application (`src/`, `data/`, `assets/`, `tests/`)
- `tools/` — Bootstrap, build, packaging, release, and dev-loop scripts
- `ASSETS.md` — branding, font, and game-data notices
- `CONTRIBUTING.md` — contribution and local build guide
- `SOURCE.md` — build provenance and release-tag record
- `docs/build-audit.md` — build-reproducibility and bundled-asset audit
- `docs/feature-gating.md` — feature-gate inventory and re-enabling guide
- `THIRD_PARTY_LICENSES` — third-party dependency and embedded-asset notices

## License

[MIT License](LICENSE) (`MIT`)

Edgar's source code is licensed under the MIT License. The **Edgar** name, crow mascot, and application icons belong to NehuenD and are **not** licensed under the MIT license for use as a project name or brand by forks — see [ASSETS.md](ASSETS.md) for branding, font, and game-asset notices, and [THIRD_PARTY_LICENSES](THIRD_PARTY_LICENSES) for dependency notices.

Contributions are welcome under the MIT License; see [CONTRIBUTING.md](CONTRIBUTING.md) for details.

## Support

Edgar is free and always will be. If it helps your run, a coffee keeps it going.

<a href="https://ko-fi.com/nehuend">
  <img src="https://img.shields.io/badge/Support%20on%20Ko--fi-Buy%20Me%20a%20Coffee-C9A227?style=for-the-badge&logo=ko-fi&logoColor=white&labelColor=15141B" alt="Buy Me a Coffee on Ko-fi">
</a>

## Disclaimer

This product isn't affiliated with or endorsed by Grinding Gear Games in any way.

Edgar is an independent community project. Path of Exile and Path of Exile 2 are trademarks of Grinding Gear Games.
