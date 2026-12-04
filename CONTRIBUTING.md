# Contributing

## Bug reports

- Include your Windows version, Edgar version, and relevant lines from `%APPDATA%\Edgar\edgar.log` (or the **Copy report** output on the Diagnostics page).
- **Never share `config.json` if you have a `POESESSID` configured**, as it is stored in plaintext.

## Pull requests

- Keep changes focused and include unit tests where practical.
- Follow existing module conventions (`app/src/`).

## License

All source code contributions to Edgar are accepted under the **MIT License (`MIT`)** (see [LICENSE](LICENSE)). By opening a pull request, you agree that your contribution is licensed under the MIT License. Reserved branding and third-party asset terms are described in [ASSETS.md](ASSETS.md).

No Contributor License Agreement (CLA) is required.

## Building locally

Building requires Windows, Rust 1.99.1, and the Visual Studio C++ build tools. The pinned
[Rune](https://github.com/anomalyco/rune) checkout and the crates from `app/Cargo.lock` are
fetched into `.deps/` **inside the clone** by `tools/bootstrap.ps1`; there is no sibling
folder to prepare. See [README § Build from source](README.md#build-from-source) and
[SOURCE.md](SOURCE.md) for exact versions and the release procedure.

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\build.ps1 -Test
```

`tools\check.ps1` runs the same gate (tests, then a release build). The first bootstrap
needs network access; after that the build is offline and `--locked`.

`cargo test` skips the tests that capture the live desktop. Set `EDGAR_SCREEN_TESTS=1` on a
machine with an interactive session to run them; outside one those calls fault instead of
returning an error.

## Releases

Only `tools/release.ps1` should produce a binary for other people. It refuses a dirty tree
or a tag that does not point at `HEAD`, embeds the tag and commit in the binary, and writes
the matching source archive. See [README § Releases and source identity](README.md#releases-and-source-identity).

### Dev loop

`tools\dev.cmd` builds the debug binary, stops the running copy, starts the new one with
its console hidden, and then keeps rebuilding and restarting on every save under
`app/src`, `app/assets` and `app/data`:

```powershell
.\tools\dev.cmd              # watch + restart; Ctrl+C stops watching, the app stays up
.\tools\dev.ps1 -NoWatch     # one build + launch, no watcher
.\tools\dev.cmd -ForceRestart  # restart even while the game has focus
```

A detected change is **held back while Path of Exile 2 is the foreground window**: starting
the app activates its control window, and losing focus mid-fight is not a price a dev loop
should charge. Leave the game and the restart happens then. Starting the watcher itself is
explicit, so its first build/launch is immediate.

The app is started detached (through WMI), so it survives the watcher, and its console is
hidden so no black window parks behind the game. Cargo's
output goes to `app\.dev\build.out.log` and `app\.dev\build.err.log`; the app's own log
stays at `%APPDATA%\Edgar\edgar.log` (or `<exe dir>\Edgar\edgar.log` when AppData is not
writable). The machine's execution policy is `AllSigned`, so the `.cmd` wrapper passes a
process-scoped `-ExecutionPolicy Bypass` for the local script; nothing about the machine
changes.
