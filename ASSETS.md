# Assets, Branding, and Third-Party Notices

## Edgar Name, Mascot, and Branding

Edgar's **source code** is licensed under the MIT License (`MIT`; see [LICENSE](LICENSE)).

The following branding and original artwork files are **Copyright (c) 2026 NehuenD** and are **not licensed under the MIT license** (All Rights Reserved for branding and identity use):

- The **Edgar** project name and wordmark (`app/assets/wordmark.*`)
- The **crow mascot** artwork (`app/assets/mascot.*`, `app/assets/mascot_blink.*`)
- The **application icons and logos** (`app/assets/app-icon.png`, `app/assets/app.ico`, `app/assets/logo*.png`, `app/assets/logo*.rgba`, `docs/brand/*`)

You may fork and redistribute Edgar's source code under the terms of the MIT License, **provided that you do not use the Edgar name, crow mascot, or application logo/icons as the name or brand identity of your fork or derivative product**.

## Third-Party Game Data

The remaining PoE 2 derived data files are game data owned by **Grinding Gear Games** and exported via **RePoE** (MIT License):

- `app/data/crafting/crafting-sandbox-catalog.json` (local RePoE crafting game data export)
- `app/data/souls/well-of-souls-repoe.json` (local RePoE desecration modifier and pool export; PoE2DB fields removed)
- `app/data/regex/Generated.Tablet.min.json`, `app/data/regex/Generated.Waystone.min.json`, and `app/data/regex/Generated.Relic.json` (generated modifier regex tables derived from game modifier data)
- `app/data/campaign-lore-poe2.json`, `app/data/campaign-route-poe2.json`, and `app/data/campaign-zones-poe2.json` (campaign route, zone names, and story summaries derived from game data)

The original default search presets in `app/data/regex/regex-presets.json`, along with the procedural skill-gem line icon and passive-tree geometry drawn in code, were authored for Edgar and are licensed under the repository's MIT License.

RePoE attribution: modifier and catalog exports derived from **RePoE** (Copyright (c) 2017–present RePoE contributors, licensed under the MIT License).

Tree-based features (Passive Skill Tree, Liquids built-in anoint recipes, and Class/Ascendancy picker) are disabled pending a clear data license.

All Path of Exile 2 trademarks, artwork, and game data remain the property of **Grinding Gear Games** and are not licensed under the MIT license.

This product isn't affiliated with or endorsed by Grinding Gear Games in any way.

## Embedded Fonts & Third-Party Dependencies

UI fonts embedded through [Rune](https://github.com/anomalyco/rune) (`Inter` and `IBM Plex Mono`) are licensed under the **SIL Open Font License, Version 1.1 (`OFL-1.1`)**. See [THIRD_PARTY_LICENSES](THIRD_PARTY_LICENSES) for dependency and embedded-asset notices.
