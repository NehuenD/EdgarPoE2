# Feature Gating â€” Hiding Unfinished or Unrevised Features

Edgar uses a centralized compile-time feature-gate module at [`app/src/features.rs`](../app/src/features.rs) so features that are not yet finished or revised stay out of the UI, global hotkey hook, and background network/worker paths without deleting their underlying modules, data parsers, or unit tests.

## How it works

1. **Single source of truth (`app/src/features.rs`)**
   All hidden feature toggles live as `pub const bool` flags in `app/src/features.rs`:
   - `ECONOMY: bool = false` â€” gates the Economy & Trade2 page, `Ctrl+E` live price check, Online Tools settings, and startup economy sync.
   - `CRAFTING_ESSENCES: bool = false` â€” gates the inert Essence crafting controls on the Crafting page.
   - `TREE: bool = false` — gates the Passive Skill Tree viewer (`Page::Tree`), dedicated `Edgar Tree` window, `Ctrl+3`, Selection Wheel `page:tree`, and Build Import passive-name lookup / plan diffing.
   - `LIQUIDS: bool = false` — gates the Liquids / Distilled Emotions anoint page (`Page::Liquids`), Selection Wheel `page:liquids`, and built-in anoint recipe loading.
   - `CLASS_PICKER: bool = false` — gates the Class / Ascendancy radial picker (`Shift+K`, `Mode::ClassPicker`, dock `Classes` button, and Selection Wheel `toggle:class_picker`).

2. **Non-destructive persistence & schema stability**
   User configuration (`%APPDATA%\Edgar\config.json`) and saved state (`state.json`) keep their full schemas:
   - `config.json` fields (`onlineEnabled`, `league`, `poesessid`, `tradeLinks`, `hotkeys.priceCheck`, `wheelItems`) continue to serialize and deserialize untouched.
   - `settings_page::FIELDS` retains all 24 indices so `settings_edits` indices and `draft()` never shift; hidden fields are filtered out at render and validation time via `field_enabled(index)` so a hidden hotkey cannot fail validation or block saving Settings.
   - `state.json` pages saved as `"economy"` or `"tree"` fall back to `Page::Campaign` on startup (`main.rs`) and inside `State::page()` / `State::open_page()` (`app.rs`).
   - Selection Wheel configs containing `"page:economy"` or `"page:tree"` remap cleanly via `wheel::is_action_enabled` and `wheel::action_label` to `"Campaign"` (`Page::Campaign`).

3. **No dead hotkeys or background network calls**
   - `main.rs::build_binds` skips `Action::PriceCheck` while `!features::ECONOMY`, so `Ctrl+E` is never intercepted by the global keyboard hook.
   - `main.rs` skips `economy::load_cached()`, the `economy-startup` background HTTP thread, and sets `hud.online_enabled` to `false` while `!features::ECONOMY`.
   - `app.rs::poll` skips `economy_page::poll` and `poll_economy_label`.

---

## Currently hidden features

### 1. Economy & Live Trade2 Price Check (`features::ECONOMY = false`)

**Why it is hidden:**
Not yet revised:
- `poe.ninja` item names are read from `core.items` instead of top-level `items`, causing ~35% lookup misses (e.g. Orb of Alchemy, Mirror of Kalandra, Uncut Gems).
- `api.poe2scout.com` uniques endpoints/schema/pagination return 404/0 rows.
- `Category::Fragment` queries `"Fragment"` instead of `"Fragments"`.
- `Ctrl+E` (`Action::PriceCheck`) is an unconditional global hook that steals the chord outside the game and clears the clipboard.
- Trade2 price summaries mix currencies without normalization, apply `iLvl` filters to uniques, and Heatmap/Flipping metrics surface uncalibrated/inverted values.

**Surfaces gated when `ECONOMY == false`:**
- **Navigation rail (`app.rs::sidebar`)**: `Page::is_enabled()` returns `false` for `Page::Economy`, hiding it from the `Play` group; sidebar footer displays `Offline Â· Local only`.
- **Page routing & shortcuts (`app.rs::controls_view`, `State::open_page`, `State::page`, `Page::shortcut_hint`, `main.rs`)**: `Ctrl+0` shortcut is disabled, `shortcut_hint()` returns `None`, `open_page(Page::Economy)` redirects to `Page::Campaign`, and `state.json` restoring `"economy"` falls back to `Page::Campaign`.
- **Titlebar (`app.rs::titlebar`)**: hides the `Online Â· <league>` / `Offline` status pill that opens `Page::Economy`.
- **Global hotkey & map (`main.rs::build_binds`, `keyboard.rs::entries`, `settings_page.rs`)**: `Action::PriceCheck` (`Ctrl+E`) is not registered in the keyboard hook, `"Price"` is omitted from the F11 Keybinding Map overlay, and `"Price check"` is omitted from Settings â†’ Hotkeys.
- **Settings â†’ System (`settings_page.rs`)**: hides the `Online Tools` card (online toggle, league override, `POESESSID`), and updates `About` to show `offline by design` / `No sockets opened`.
- **In-game Item Card (`app.rs::item_card`)**: omits economy price badges, Trade2 summary/note lines, and the `Ctrl+E price` footer hint (leaving `F12` item inspection, build comparison, `Stash search`, and `Hide item` intact).
- **Liquids (`liquids_page.rs`)**: skips `economy::lookup_name` exalted-value badges.
- **Selection Wheel (`wheel.rs`)**: omits `("page:economy", "Economy")` from `AVAILABLE_ACTIONS` / `next_action` and falls back to `Campaign` if present in a saved config.
- **Mascot (`mascot.rs`)**: updates the page-jump tip from `Cmd/Ctrl + 1..0` to `Cmd/Ctrl + 1..9`.

---

### 2. Crafting â†’ Essences (`features::CRAFTING_ESSENCES = false`)

**Why it is hidden:**
Tracked as `CRAFT-1` in [`app/src/crafting.rs`](../app/src/crafting.rs) and `README.md`: every essence-sourced modifier in the bundled `crafting-sandbox-catalog.json` carries only a `default: 0` spawn weight and no essence-to-base mapping (`poe2db-essence-modifiers.json`) is bundled, so `Catalog::essence_mods` returns empty for every base and the Essence button is inert.

**Surfaces gated when `CRAFTING_ESSENCES == false`:**
- **Crafting page (`crafting_page.rs`)**: hides the Essence search field, prev/next chevrons, and `Essence` button row, and adjusts the page subtitle and empty-state copy to describe the working bench tools (Roll, Chaos, Exalt, Annul, Desecrate, Omens, Locks, Browse Pool, Clipboard Import, and 1,000Ã— Chaos simulation).

---

### 3. Tree-Based Features (`features::TREE = false`, `features::LIQUIDS = false`, `features::CLASS_PICKER = false`)

**Why they are hidden:**
Tree-based features are disabled pending a clear data license for a passive tree snapshot (no passive tree snapshot is bundled, so `crate::tree::tree()` returns an empty `Tree`).

**Surfaces gated:**
- **Navigation rail & routing (`app.rs`, `main.rs`)**: `Page::Tree` (`Ctrl+3`) and `Page::Liquids` are hidden (`Page::is_enabled()` returns `false`), `Mode::TreeWindow` and `Mode::ClassPicker` windows are not created, and saved `"tree"` / `"liquids"` state falls back to `Page::Campaign`.
- **Hotkeys & Settings (`main.rs::build_binds`, `keyboard.rs`, `settings_page.rs`)**: `Action::ToggleClassPicker` (`Shift+K`) is not bound, `"Class"` is omitted from the F11 Keybinding Map and Settings → Hotkeys (`field_enabled(19)`), and the dock hides the `Classes` button.
- **Selection Wheel (`wheel.rs`)**: omits `"page:tree"`, `"page:liquids"`, and `"toggle:class_picker"` via `is_action_enabled` / `next_action` and remaps saved slots to `Campaign`.
- **Liquids (`instilling.rs`)**: `builtin_recipes()` returns `&[]`.
- **Build Import, Diagnostics & Settings (`build_page.rs`, `diagnostics.rs`, `diagnostics_page.rs`, `settings_page.rs`)**: Build Import still parses PoB level, class string, gems, and items, while skipping passive-name lookup and plan diffing; Diagnostics and Settings hide zero `passives` / `classes` / `ascendancies` rows.

---

## How to re-enable a hidden feature

1. Finish the fixes/data required for the feature (e.g., complete the `ECONOMY` revision, or bundle the essence-to-base mapping and un-ignore `CRAFT-1` in `crafting.rs` for `CRAFTING_ESSENCES`).
2. Flip the corresponding constant in [`app/src/features.rs`](../app/src/features.rs) from `false` to `true`.
3. Run the release gate:
   ```powershell
   powershell -ExecutionPolicy Bypass -File .\tools\check.ps1
   ```
4. Update [`README.md`](../README.md), [`tools/README.txt`](../tools/README.txt), and this document to reflect the newly enabled feature.
