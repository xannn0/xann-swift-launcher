# Swift Launcher

One-step FPS profile for the **official Minecraft Launcher**. Written in Rust, no background process.

Two programs, same engine:
- `swift-launcher` - the window app (double-click it)
- `swift-launcher-cli` - text mode, for scripts (`--yes`, `--list`, `--uninstall`)

It installs Fabric + Sodium, Lithium, FerriteCore, EntityCulling, ImmediatelyFast, ModernFix and Dynamic FPS
(whichever have a build for your version) into a separate `swift` game folder, checks every download's SHA-512,
writes FPS-friendly video settings, and adds a **Swift** profile with tuned Java arguments.
Then you open the normal Minecraft Launcher, choose **Swift**, press Play. You sign in with your own account.

## Build (Windows / macOS / Linux)
1. Install Rust from https://rustup.rs
2. `cargo build --release`
3. Run `target/release/swift-launcher` (`.exe` on Windows).

Or push this folder to GitHub: the included workflow builds Windows, macOS and Linux files under Actions -> Artifacts.

Open the official launcher once before the first run so it creates its profile file.

## Text-mode options
    swift-launcher-cli --list            show supported Minecraft versions
    swift-launcher-cli --yes             install newest supported version, defaults
    swift-launcher-cli -v 1.21.4 -r 4    pick version and RAM (GB)

## Safety
- Your other profiles, worlds and mods are untouched. A copy of the launcher's original profile file is saved as
  `launcher_profiles.json.swift-backup`.
- A mod with no published checksum, or a checksum mismatch, is refused and nothing is changed.
- **Remove Swift** (button, or `--uninstall`) deletes the Swift profile and the mods Swift installed. Your worlds, settings and
  your own mods stay in the `swift` folder inside `.minecraft`.
- The window uses OpenGL. If it won't open on an old PC or VM, use `swift-launcher-cli` instead.

## Updates

Swift Launcher updates itself from this repository's GitHub Releases.

- It checks when it starts (turn this off in **Settings**) and you can press **Check for Updates** any time.
- **Update Now** downloads the Windows x64 build and `SHA256SUMS.txt`, verifies the SHA-256, and only then offers **Restart Now**.
- A helper copy of the current program waits for the launcher to close, swaps in the new version, starts it, and watches it for
  a few seconds. If the new version crashes, the previous version is restored automatically and you see a notice.
- Only `github.com/xannn0/xann-swift-launcher` is trusted, over HTTPS. Your Minecraft profiles, worlds and mods are never touched.
- Updates need the launcher to be in a folder you can write to (not `Program Files`).
- Version 1.0.0 had no updater: download 1.1.0 once by hand, then it updates itself from then on.

## Publishing a new version (maintainers)

1. Change `version` in `Cargo.toml` (for example `1.2.0`) and add a `## 1.2.0` section to `CHANGELOG.md`.
2. Commit and push to `main`.
3. Tag and push: `git tag v1.2.0 && git push origin v1.2.0`.

The workflow refuses to publish if the tag and `Cargo.toml` version differ. Otherwise it tests, builds Windows x64, and publishes
`swift-launcher-windows-x64.exe`, `swift-launcher-cli-windows-x64.exe` and `SHA256SUMS.txt` with the changelog section as release notes.
Installed launchers will then offer the update.

If an update ever fails badly, a leftover `swift-launcher.exe.old` next to the program is the previous version: rename it back.
The updater writes `update.log` to `%APPDATA%\SwiftLauncher\updates`.
