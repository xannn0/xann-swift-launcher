# Swift Launcher

A standalone Windows launcher for installing and starting a Swift Minecraft profile. Written in Rust.

The window app installs the selected Minecraft version, Fabric, the required Java runtime, and compatible performance mods into a separate `swift` game folder. It can then start the installed game directly with an offline/local player profile; the official Minecraft Launcher is not required.

## Programs

- `swift-launcher` - the window app (double-click it)
- `swift-launcher-cli` - text mode, for scripts (`--yes`, `--list`, `--uninstall`)

## Install and play

1. Open Swift Launcher.
2. Select a Minecraft version from the supported-version list.
3. Choose the RAM allocation and performance mods.
4. Click **Install** and wait for Minecraft, Fabric, Java, and the mods to finish installing.
5. Enter an offline player name and click **Launch Minecraft**.

Swift stores the game instance, worlds, settings, and mods in the separate `.minecraft/swift` folder. Installing or updating the launcher does not remove that folder.

### Offline account limitations

The current Stage 1 account mode creates a local offline player identity. It is useful for local single-player testing, but it is not a Microsoft-authenticated Minecraft account. Online-mode servers and other services that require official account authentication will reject offline identities. Microsoft and Ely.by authentication are planned separately and are not included in this build.

## Swift Performance Engine

The Performance page detects installed and currently available system RAM, then recommends a conservative Minecraft heap size. Automatic mode refreshes the recommendation when you install or launch a game; manual RAM allocation remains available. Swift previews and applies a small set of broadly compatible JVM memory and G1 garbage-collector arguments.

- Automatic heap size follows your hardware tier (entry-level, balanced or high-performance).

- Benchmark (Performance page, or `swift-launcher-cli --benchmark`): runs each flag set in one of your worlds, records average FPS and 1% low, and can reuse the winner. See [Benchmarking](#benchmarking).
- While Minecraft runs, the launcher waits for the game to exit instead of polling it from the window, and (by default) stops its animations. It can stay open, minimize until the game exits, or close; after closing it can no longer track or stop the game.
- Windows tweaks: the game can run at high CPU priority (off by default) and is set to the high-performance GPU unless you already chose one in Windows (on by default).
- A new Swift profile starts with video settings matched to its hardware tier and GPU age. An existing `options.txt` is never overwritten, and modpacks keep their own defaults.
- More Culling and Sodium Extra are part of the Fabric performance mod set (can be turned off on the Performance page).
- Three selectable JVM flag sets: conservative G1 (default), tuned G1, and generational ZGC on Java 21 or newer. On older Java, ZGC falls back to tuned G1.
- Interface performance (Performance page): Auto picks Lite on entry-level hardware (shorter animations, no glow, smaller hero image); Smooth and Lite can be forced. Windows that open over the main screen use a blur-behind glass look in Smooth, and a dimmed screen in Lite. Set `SWIFT_GLASS=off` to turn the blur off.
- Every profile (vanilla-account, offline and modpack) starts through one code path, so launch settings apply the same way everywhere.

JVM tuning cannot guarantee a specific FPS. Actual frame rate depends on the player's CPU, GPU, resolution, Minecraft version, world, render distance, and mods. Swift's performance mods (including Sodium and Lithium) handle graphics and game-logic optimization separately from JVM memory settings.

## Benchmarking

Swift compares conservative G1, tuned G1 and (on Java 21+) generational ZGC with the same heap. For each set it opens your world, waits 45 seconds, records 30 seconds of frame times and closes the game.

- **You provide PresentMon.** Download the console application from [GameTechDev/PresentMon](https://github.com/GameTechDev/PresentMon/releases) and set its path on the Performance page, or put the `.exe` in the launcher data folder. Swift never downloads it.
- **Permissions.** Recording needs your account in the "Performance Log Users" group, or administrator rights. Swift never elevates itself.
- **Requirements.** Minecraft 1.20 or later, a Swift profile (not a modpack), and a singleplayer world. Use a test world, because the game is force-closed after each run.
- **1% low** is the average FPS of the slowest 1% of frames. The best set has the highest 1% low, then the highest average FPS.
- **Limits.** Keep the game window focused. A standing-still scene mostly measures frame-time stability, not the full effect of the garbage collector. Minecraft uses OpenGL, so PresentMon reports its runtime as "Other". A frame cap or v-sync hides differences.
- Results are kept per computer (CPU, RAM, GPU, Java and Minecraft version) in `benchmarks.json` in the launcher data folder.

    swift-launcher-cli --benchmark [--world NAME] [--presentmon PATH] [--seconds N]

## Supported versions and mods

Swift lists stable Minecraft versions that have a compatible Fabric Sodium build. It installs Fabric and the selected compatible performance mods from Modrinth. Required dependencies are resolved automatically where available. Downloads with missing or mismatched published checksums are refused.

## Build from source

1. Install Rust from https://rustup.rs
2. Run `cargo build --release`.
3. Run `target/release/swift-launcher.exe` on Windows.

The GitHub Actions workflow currently packages Windows x64 executables.

## Text-mode options

    swift-launcher-cli --list            show supported Minecraft versions
    swift-launcher-cli --yes             install newest supported version, defaults
    swift-launcher-cli -v 1.21.4 -r 4    pick version and RAM (GB)

## Safety and data

- Swift uses a separate `swift` game directory and keeps your existing worlds/settings outside it.
- The current installer does not require an existing official-launcher profile.
- The **Remove Swift** action removes Swift-managed mod files and its install manifest; it is intended to preserve your worlds and settings in the `swift` folder.
- The updater downloads releases from this repository and verifies SHA-256 checksums before replacing the running executable.
- Updates need the launcher to be in a folder you can write to (not `Program Files`).

## Publishing a new version (maintainers)

1. Update `version` in `Cargo.toml` and add a matching section to `CHANGELOG.md`.
2. Commit and push to `main`.
3. In GitHub Actions, run **Build Swift Launcher** with `publish_release` enabled and `release_tag` matching the Cargo version (for example, `v1.2.0`).

The workflow tests and builds Windows x64, then publishes both executables and `SHA256SUMS.txt` with the matching changelog section. Installed launchers can then check GitHub Releases for updates.
