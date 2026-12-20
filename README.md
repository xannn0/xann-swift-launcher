# Swift Mobile

Android version of [Swift Launcher](https://github.com/xannn0/xann-swift-launcher). It runs Minecraft: Java Edition on a phone by building on the
open-source [PojavLauncher](https://github.com/PojavLauncherTeam/PojavLauncher) Android runtime (LGPL-3.0), with the Swift engine added as patches.

```
android/patches/0001-swift-launcher.patch   Swift changes to PojavLauncher (branding, tuning hooks, settings, new swift/ package)
android/UPSTREAM_COMMIT                     the exact upstream commit the patch is built against
android/tests/SwiftTest.java                unit tests for the Swift Java classes
core/                                       Rust core (swift_core): the same engine as a library, for sharing with the Windows launcher
.github/workflows/build-apk.yml             tests, builds the APK, publishes it as the latest GitHub Release
```

## Get the APK
1. Push this repo to GitHub.
2. Pushing to the `swift-mobile` branch starts the build (or Actions -> **Build Swift Launcher APK** -> Run workflow).
3. When it finishes, the `.apk` and its `.sha256` are on the repo's **Releases** page, published as a pre-release (the Windows launcher keeps the Latest badge).

## What Swift changes in the app
| Area | Change |
|---|---|
| Heap | default RAM by total-RAM tier (1-5 GB), capped by free RAM minus 1.2 GB, floor 768 MB (was a flat 2 GB max) |
| JVM | ParallelGC + JIT sizing for phones (skipped if you set your own collector); toggle "Swift JVM tuning" |
| Video | new profiles get video settings for the phone's tier, uncapped FPS, VSync off; an existing options.txt is never touched |
| Mods | on **Fabric** profiles, installs Sodium, Lithium, FerriteCore, Entity Culling, ImmediatelyFast, ModernFix (+ More Culling, Sodium Extra) from Modrinth before launch; SHA-512 verified, refreshed weekly, only removes jars Swift installed |
| Defaults | sustained-performance and forced VSync now default off (they cost frame rate and heat) |
| Identity | app name "Swift Launcher", package `dev.swift.mobile` (installs next to PojavLauncher) |

All Swift options are under Settings -> Video -> "Swift performance".

## Known limits (read before expecting it to work)
- **Never run on a device from here.** The build sandbox has no Android SDK/NDK and blocks Google/Maven, so the patch is verified only by
  applying cleanly to upstream and by JVM unit tests of the Swift classes. The first CI run may need a fix.
- The CI takes the Android Java runtimes (8, 17, 21) from the last PojavLauncher release APK (`gladiolus`, pinned by SHA-256), because upstream is archived and its build artifacts expired.
  `android-openjdk-build-multiarch` workflow must be re-run once.
- The APK is signed with PojavLauncher's public debug key, so it is installable but not release-signed. Add your own keystore before distributing widely.
- Mods are installed only for Fabric profiles; create a Fabric profile in the launcher first. Microsoft sign-in, controls, renderers and
  multi-runtime handling are upstream's.
- The Java port in the app and `core/` (Rust) implement the same rules; a change in one must be mirrored in the other.
- Upstream is LGPL-3.0: keep the license, and publish changes to its files (the patch does that). Swift's own new files are in `.../swift/`.
