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
