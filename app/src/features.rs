//! Compile-time feature gates for surfaces that are not yet finished or revised.
//!
//! # Why gates live here instead of deleting code
//!
//! Unfinished or unrevised features remain in the repository so their data models,
//! parsers, tests, and UI layouts stay intact for follow-up work while users only
//! see features that are verified and ready.
//!
//! Every entry point that surfaces a gated feature — navigation rail, keyboard
//! shortcuts, saved-state restoration, settings panels, global hotkey bindings,
//! keybinding overlay, selection wheel, startup background tasks, and sub-controls
//! inside pages — checks the constants in this module.
//!
//! # Re-enabling a feature
//!
//! Flip the corresponding `pub const` flag from `false` to `true`, run
//! `.\tools\check.ps1`, and update `README.md` / `tools\README.txt` /
//! `docs\feature-gating.md`.

/// Live Economy & Trade2 Price Check (`Page::Economy`, `Ctrl+E`, `Online Tools`).
///
/// Hidden until the Economy/Trade2 revision is complete:
/// - `poe.ninja` item names missing from `core.items` (~35% miss rate)
/// - `poe2scout` uniques endpoint/schema/pagination returning 0 rows
/// - `Category::Fragment` querying `"Fragment"` instead of `"Fragments"`
/// - `Ctrl+E` global hook swallowing the chord and clearing the clipboard off-game
/// - Trade currency normalization, iLvl filtering, and Heatmap/Flipping metrics
pub const ECONOMY: bool = false;

/// Crafting simulator Essence action (`CRAFT-1` in `app/src/crafting.rs`).
///
/// Hidden because every essence-sourced modifier in the bundled crafting catalogue
/// carries only a `default: 0` spawn weight and no essence-to-base mapping ships in
/// the repository, leaving `Catalog::essence_mods` empty for every base.
pub const CRAFTING_ESSENCES: bool = false;

/// Passive Skill Tree viewer and planner (`Page::Tree`, dedicated Tree window, `Ctrl+3`).
///
/// Hidden until a clear data license is available for the passive tree snapshot and
/// the passive tree view is revised and finished.
pub const TREE: bool = false;

/// Liquids / Distilled Emotions anoint calculator (`Page::Liquids`).
///
/// Hidden because built-in anoint recipes previously came from the passive tree snapshot.
pub const LIQUIDS: bool = false;

/// Class / Ascendancy radial picker (`Shift+K`, dock button, Selection Wheel toggle).
///
/// Hidden because class and ascendancy lists come from the passive tree snapshot.
pub const CLASS_PICKER: bool = false;
