# Developing AppRunner

## Stack
Tauri 2 (Rust) + React/TypeScript. Each app runs in a pseudo-terminal (ConPTY on Windows)
so Spring Boot and Vite colour themselves; output is rendered by xterm.js.

- `crates/runner-core` – data model, profiles, launch builder, config store, process manager (unit-tested, UI-free)
- `src-tauri` – thin Tauri shell exposing commands/events
- `src` – React UI

## Build and test
Development requires Rust, Node 22.18+, WebView2 on Windows (preinstalled on Windows 11), and Xcode command-line tools on macOS.

```
npm ci
npm run tauri dev      # run the app
npm run lint
npm test
npm run build
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
npm run benchmark:console  # compare xterm buffers in isolated Node processes
npm run tauri build    # optimized build and installer(s) in target/release/bundle
```

For an isolated build, set `CARGO_TARGET_DIR` to a separate folder before running the Tauri
build. Build artifacts and `node_modules` are development files. Move any live launcher out of
the build folder and close it before running `cargo clean`.

Config is stored in `%APPDATA%\dev.apprunner.app\apps.json` on Windows or `~/Library/Application Support/dev.apprunner.app/apps.json` on macOS.

## Adding a profile
Profiles are data (`crates/runner-core/src/profiles.rs`): detection rules, launcher,
ready/URL regexes, default env and selector fields (port, select, multiselect, text, toggle),
each delivered to the app as an env var or a command-line argument.

## Starting and stopping apps

The launcher saves pending settings before a launch, restart or update. If saving fails, it keeps
the draft for retry. A damaged configuration file disables edits until you repair it and reopen the
launcher. Ordered groups wait up to three minutes for each readiness expression. A failed launch,
crash or timeout stops the sequence and shows an error. Stopping a member cancels the queued
remainder of its batch. Use **Stop all** to stop the other running members too.

Spring Boot projects with a Maven descriptor use Maven. Gradle-only projects use `bootRun`.
The launcher prefers the project's wrapper. Generic commands run as a program and arguments.
On Windows, only batch files and supported shims go through `cmd`. Use an executable or environment
variable for special characters that a batch command cannot safely accept.

On macOS and Linux, an app opened from the desktop does not inherit the terminal's `PATH`. The
launcher reads it once from an interactive login shell, so tools set up in `.zshrc` (nvm, Homebrew)
are found. Reopen the launcher after changing it. A `PATH` set in a configuration takes precedence.

## Keeping apps running across restarts and updates

Enable **Keep apps running** and restart the launcher to start using the background host.
It runs a copy of the executable in the configuration directory and listens on a local port.
Closing the launcher leaves managed apps running. Reopening it restores their states and recent
console output. One-off terminals always close. The host exits when idle.

Turn the setting off to stop those apps on the next close or update. The launcher stays connected
until then. During an update, **Continue** is available only with the host connected and enabled.
This build uses host protocol 2. An old protocol 1 host requires confirmation to stop its apps
before starting new ones. AppRunner checks the host identity again before sending shutdown.

## Logs, ports and Docker

Only the visible console renders logs. Each configuration retains up to 512 KiB of recent text in
memory. The visible console keeps up to 4,000 scrollback rows, or 1,500 at 1,000 columns. Switching
views rebuilds it from recent text and resets the scroll position and selection. If a selection
pauses the display long enough to exceed the history limit, the console resumes from the available
tail. **Clear** also clears the stored history. Removing a configuration releases its history.

The Ports view checks live TCP listeners and compares configured ports. If inventory is unavailable,
it can still detect duplicate declarations. Docker service status comes from Compose. The launcher
checks the displayed Compose path again before starting or stopping services.

`src/ports.ts` groups conflicts and reads the port from a crash. A port can be moved from the Ports
view or the crash notice only when the configuration's port field decides it. A custom command, or a
variable or argument that overrides the field, sends you to **Settings** instead. AppRunner skips
ports claimed by other configurations and checks the new one again before saving it.

## Interface styles

`src/theme/tokens.css` holds the colours, sizes and type. `components.css` and `icons.css` build the
shared `ar-` classes from them, and `src/styles.css` contains only this window's layout. The console
palette in `src/terminals.ts` repeats the `--ansi` tokens because xterm.js needs plain values.

## Git and settings

Pull uses a fast-forward to the fetched commit. Git checks additions and deletions for local
collisions. AppRunner refuses overlapping staged source edits. When it reconciles local changes,
it keeps recovery entries in `git stash list` with `AppRunner` in their names. Review these entries
before deleting them. A conflicted restore leaves the recovery stash available. The
`generatedFilePatterns` setting controls which modified tracked generated files may be replaced.

Environment variables are stored in `apps.json`. Tick **Secret** for a new credential, or use the
lock button for an existing plain value. These use macOS Keychain or Windows Credential Manager
and save a reference in the configuration. Removing a reference leaves the OS credential intact.
Copies omit custom variables and detected sensitive values until you opt in. Credentials stored by
the OS are never included in copied scripts. Programs can still print their own secrets to stdout.

## Release workflow

The Release GitHub Actions workflow normally runs on pushes to the integration branch and builds and tests the exact pushed commit on Windows and macOS. It publishes a new version using the workflow run number:

- A feature or other branch merged into `main` (currently `master`) publishes `v0.1.<run>-dev` as a GitHub prerelease.
- The repository's `release` or `release/*` branch merged into `main`/`master` publishes `v0.1.<run>` as a production release.
- Direct pushes default to development. Use a pull request for promotion to production so GitHub records the source branch, including squash merges. You can also run the **Release** workflow manually on the default branch and select the channel.

Before the builds start, the workflow reserves the version tag on the triggering commit. Another push can start its own release while the first one builds. After both platforms pass, the workflow checks that the tag still points to the tested commit and publishes from that tag. If a build fails or is cancelled, the tag can remain without a release. Rerun the workflow to reuse the same tag and commit. A tag that points to a different commit stops publication.

Each release contains the installer, signed updater packages and a `latest.json` manifest for both platforms. In-app updates use the manifest and verify each package and its version against the pinned Tauri public key. The workflow requires the repository secret `TAURI_SIGNING_PRIVATE_KEY` and, if the key has a password, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Keep a secure backup of the private key for future releases. Apple Developer ID signing and notarization can be configured separately for distribution outside this machine.
