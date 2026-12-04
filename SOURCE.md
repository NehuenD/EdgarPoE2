# Source for Edgar binaries

Edgar is released under the **MIT License (`MIT`)**. This file records how distributed
binaries are tied to exact repository tags and reproducible build inputs for source
traceability across beta ZIPs, supporter builds, and public releases.

## The rule

Every distributed `Edgar.exe` must be built from an **annotated git tag** named
`v<version>`, where `<version>` matches `app/Cargo.toml`. The tag must point at the exact
clean commit that produced the binary. `tools/release.ps1` enforces this and refuses to
package anything else.

The binary records that identity:

- **Settings → About** shows `Build: v<version> · <short commit>`.
- The Diagnostics page's **Copy report** includes the full commit and tag.
- The release zip contains `BUILD.txt` with the tag, full commit, Rune commit,
  `Cargo.lock` SHA-256, and the rustc version.

To check a binary:

```powershell
git rev-parse "v0.8.4^{commit}"   # must equal the commit in BUILD.txt / About
```

## Where the complete source is

1. This repository at the release tag, e.g.
   <https://github.com/NehuenD/EdgarPoE2/tree/v0.8.4>. The release script also writes
   `dist/Edgar-<version>-source.zip` with `git archive` from that tag.
2. The pinned third-party inputs, fetched reproducibly by `tools/bootstrap.ps1`:
   - **Rune:** <https://github.com/anomalyco/rune> at commit
     `911058d72b96ae49664bee8b5afd9222012acd4e`. Rune carries its own patched
     `vendor/{wgpu-hal,naga,winit,sctk-adwaita,parley_engine}` trees, plus its
     `THIRD_PARTY_NOTICES.md` and `LICENSE`.
   - **Crates.io graph:** every version is pinned in `app/Cargo.lock`; `cargo vendor
     --locked` places the exact sources in `.deps/vendor/`, each with Cargo's
     `.cargo-checksum.json`.
   - **Rust toolchain:** `1.99.1`, pinned in `rust-toolchain.toml`.

The release source archive contains the Edgar tree at the tag, including the build scripts
(`tools/bootstrap.ps1`, `tools/build.ps1`, `tools/package.ps1`, `tools/release.ps1`),
`app/Cargo.lock`, `rust-toolchain.toml`, and all Edgar build inputs. It does not bundle the
Rune checkout or the vendored crate sources; `tools/bootstrap.ps1` fetches those exact
revisions. Running it on a connected machine reproduces the dependency tree, after which the
build is offline and `--locked`.

## Not covered by the MIT license

The Edgar name, wordmark, crow mascot, and application icons are reserved branding, and
bundled Path of Exile 2 derived game data is third-party material. They are **not** licensed
under the MIT license. See [ASSETS.md](ASSETS.md) for the current notices and
[THIRD_PARTY_LICENSES](THIRD_PARTY_LICENSES) for third-party dependency notices. The
engineering audit in [docs/build-audit.md](docs/build-audit.md) documents build
reproducibility and bundled data provenance.

## Toolchain and platform

- Windows 10/11 x64.
- Rust 1.99.1 with the MSVC target (`x86_64-pc-windows-msvc`).
- Visual Studio 2022 Build Tools, Desktop development with C++ (MSVC v143 and Windows SDK).
- First bootstrap needs network access; subsequent builds are offline and `--locked`.
