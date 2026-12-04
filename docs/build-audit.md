# Reproducible build and asset audit

Date: 2026-12-03. Scope: the source needed to build a distributed Edgar binary, and the
third-party material bundled with it. This is an engineering audit, not legal advice.

## 1. Build reproducibility

### Before

A plain clone could not build. `app/Cargo.toml` pointed at
`../../rune-workspace/rune.911058d7` and `app/.cargo/config.toml` at
`../../rune-workspace/vendor`; neither exists in a source ZIP or a fresh clone. The README
told the builder to obtain a sibling `rune-workspace` with a pinned Rune checkout, the
`cargo vendor` output, and optional toolchain homes. `tools/package.ps1` and
`tools/check.ps1` also hard-failed when that sibling was absent.

### After

The dependencies now live in `.deps/` **inside the clone**:

- `tools/bootstrap.ps1` fetches Rune at the full commit
  `911058d72b96ae49664bee8b5afd9222012acd4e`, verifies `git rev-parse HEAD`, and checks the
  patched `vendor/*` trees Rune requires.
- It runs `cargo vendor --locked` against `app/Cargo.lock`, so the crate graph is fixed and
  every vendored package has Cargo's `.cargo-checksum.json`.
- `tools/build.ps1` is one command for a fresh clone; `tools/package.ps1` and
  `tools/release.ps1` build on it.
- `rust-toolchain.toml` pins Rust 1.99.1.
- `CARGO_HOME` and `TMP` stay under `.deps/`, so the build does not depend on a writable
  user profile or install anything globally.

Verified on this machine with a gitless copy of the tree, no `.deps/`, no sibling
`rune-workspace`:

```text
tools/build.ps1 -Test
  bootstrap: Rune 911058d7 verified, 349 packages vendored
  cargo test: 465 passed, 0 failed, 1 ignored
  cargo build --release: ok
```

The one environment caveat found here is that `cargo` could not create directories directly
under `%TEMP%`; the clean-room test therefore ran in an ignored directory under
`app/target/`. The scripts themselves use `.deps/` inside the clone and do not depend on
`%TEMP%` placement. On a normal Windows account the documented commands work from any clone
location.

## 2. Release tags and source identity

- The clean repository history starts at the initial public release (`v<Cargo.toml version>`).
- `tools/release.ps1` refuses a dirty tree, a lightweight tag, or a tag that does not point
  at `HEAD`. It embeds the tag and full commit in the binary, writes them to `BUILD.txt`,
  and creates `dist/Edgar-<version>-source.zip` with `git archive` from the same tag.
- `tools/package.ps1` refuses an untagged tree by default; `-AllowUntagged` is for local
  smoke builds and labels the result untagged/modified.
- The About card shows `Build: <tag> · <short commit>`; the Diagnostics copy report adds the
  full commit and tag.

## 3. Bundled third-party material

`ASSETS.md` now lists the bundled data files below under the same
Path of Exile 2 / Grinding Gear Games wording. The provenance review below is still
pending a licensing decision; listing a file does not itself grant a licence.

| Path | What it is | Shipped in binary |
| --- | --- | --- |
| `app/data/campaign-lore-poe2.json` | Condensed PoE2 story/quest text (`source` field names a campaign story overview) | yes (`include_str!`) |
| `app/data/campaign-route-poe2.json` | Zone names, quest steps and route annotations | yes (`include_str!`) |
| `app/data/campaign-zones-poe2.json` | Zone IDs and display names | yes (`include_str!`) |
| `app/data/regex/Generated.Tablet.min.json` | Tablet modifier text and value ranges | yes (`include_str!`) |
| `app/data/regex/Generated.Waystone.min.json` | Waystone modifier text and value ranges | yes (`include_str!`) |
| `app/data/regex/Generated.Relic.json` | Relic modifier text and value ranges | yes (`include_str!`) |
| `app/data/regex/regex-presets.json` | Original Edgar default presets for waystones, tablets, and relics built from repo generators | yes (`include_str!`) |
| `app/tests/fixtures/pob-*.txt`, `app/tests/fixtures/regex-golden.json` | Synthetic Path of Building and generated regex test vectors; source-only | no |

Removed binary/third-party assets replaced by code:

- `app/assets/rewards/skill-gem.png` and `skill-gem.rgba` were deleted and replaced by an original vector `Icon::Gem` glyph in `app/src/ui.rs`.
- `app/assets/tree/atlas.rgba`, `atlas.json`, and `backdrop.rgba` were deleted; tree-based features are gated off and the external passive-tree snapshot files were removed pending a clear data license.

Also covered by `ASSETS.md`:
`app/data/crafting/crafting-sandbox-catalog.json`,
`app/data/souls/well-of-souls-repoe.json`, the branding files under `app/assets/` and
`docs/brand/`, and the OFL fonts supplied through Rune.

### Provenance notes found in the files

- `app/data/campaign-lore-poe2.json` is a condensed summary/rewrite, not a raw game export;
  its `source` field names an unnamed "PoE2 Campaign Story Overview".
- `app/data/campaign-route-poe2.json` is a compiled/generated route. Zone and quest names
  are game facts, but the route prose does not record an external source.
- `app/data/campaign-zones-poe2.json` is a reformatted table of game zone IDs and names.
- The `Generated.*.json` files carry verbatim game modifier `rawText` plus generated
  regex/generalized forms. No generator for them is in the repository.
- `app/data/regex/regex-presets.json` contains original default presets authored for Edgar
  from the repo's own waystone, tablet, and relic regex generators.
- `app/data/crafting/crafting-sandbox-catalog.json` says "Local RePoE game export".
- `app/data/souls/well-of-souls-repoe.json` contains only the local RePoE game export
  (all PoE2DB category weights, tier overrides, and validation fields were removed).
- `app/tests/fixtures/pob-*.txt` is synthetic (generic Ranger build, no account/character
  data). `app/tests/fixtures/regex-golden.json` is regenerated from the Rust implementation
  by the ignored `regenerate_golden_fixture` test; the old external reference generator
  and its ignore rule are gone, and no external generator ships.

These are separate from the MIT code license: game data and artwork remain GGG/third-party
material and are not licensed under the MIT license. The recommendation is to keep, attribute,
replace, or remove each item after reviewing its terms.
