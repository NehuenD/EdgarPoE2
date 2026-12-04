Edgar
=====

Windows desktop companion and overlay tool for Path of Exile 2.


Running it
----------

Double-click Edgar.exe. The control window opens above the game and can be moved, resized,
and typed into; overlays toggle on with hotkeys or from the dock.

Everything is self-contained in this folder: the campaign route, regex presets, crafting
catalogue, and Well of Souls catalogue are compiled into the executable.
Delete the folder to uninstall; there is no installer, service, autostart entry, or registry key.


Hotkeys
-------

  F1           control window on/off
  Ctrl+F1      panic hide (hide control window and all overlays)
  F2           campaign HUD on/off
  F3           next route step
  Shift+F3     previous route step
  F4           regex cheatsheet on/off
  F5           notes on/off
  F6           speedrun timer on/off
  F7           timer start / stop
  Shift+F7     timer reset
  F8           scroll wheel down (one notch)
  Shift+F8     scroll wheel up (one notch)
  F9           selection wheel
  F10          whiteboard (draw on the game)
  F11          keybinding map
  F12          read the hovered item (Ctrl+C, parse clipboard)
  Shift+F12    hide the item panel
  Ctrl+F12     read text off the screen (OCR) and show it beside the game
  Ctrl+Shift+F focus in-game stash/vendor search and paste

  Shift+1..8        paste regex slot N into the game's search box
  Ctrl+Shift+1..9   send chat macro N

Every hotkey can be customized on the Settings page or in config.json. Invalid or duplicate
bindings are reported rather than silently ignored.


Data & Privacy
--------------

This build runs locally on your PC: no sockets are opened, and nothing leaves your machine
(no account login, no telemetry, no update checks).


Where files go
--------------

Written under %APPDATA%\Edgar\ :

  config.json             settings and hotkeys
  progress.json           current campaign step and completed steps
  state.json              build, overlay layout, speedrun bests
  edgar.log               diagnostic log (rotates at 1 MB)
  notes.txt               notes editor contents
  regex-presets.json      saved regex presets
  guides\                 imported or local Markdown guides
  filter\                 managed loot filter backups

If %APPDATA% is not writable, an Edgar folder beside Edgar.exe is used instead, then %TEMP%.

The only file written outside those folders is the loot filter you explicitly apply, which
is written to the game's filter directory as "Edgar.filter".


Troubleshooting
---------------

Check edgar.log (next to Edgar.exe or under %APPDATA%\Edgar) for client log detection, OCR
status, hotkey dispatch, and tray icon status.

  Hotkeys do nothing   If Path of Exile 2 runs as Administrator, run Edgar as Administrator
                       too so Windows permits global hotkeys and input synthesis.
  No tray icon         Windows 11 hides new icons under the "^" chevron in the notification
                       area. To test tray registration directly, run:
                         Edgar.exe --check-tray


License
-------

Edgar's source code is licensed under the MIT License; see the bundled LICENSE file for
full terms and THIRD_PARTY_LICENSES for dependency and embedded-font notices. The Edgar
name, crow mascot, icons, and bundled game assets are not licensed under the MIT license;
see ASSETS.md for details.


Disclaimer
----------

This product isn't affiliated with or endorsed by Grinding Gear Games in any way.

Edgar is an independent community project. Path of Exile and Path of Exile 2 are trademarks
of Grinding Gear Games.
