# Changelog

## 1.15.0

- Microsoft sign-in is now remembered. Swift Launcher keeps your login in Windows Credential Manager (macOS Keychain) and signs you back in automatically when you open it, so you don't have to log in every time. Sign out removes the saved login.

## 1.14.0

- Installed mods now follow the selected profile or modpack. The Installed list, mod search, install and remove all use that profile's own mods folder, and a modpack uses its own loader and Minecraft version instead of Fabric. The Installed filter also lists every .jar in the profile's mods folder.
- Dialogs now blur the whole launcher behind them (the dialog stays sharp and centered) instead of only dimming it. Blur also works in Lite mode and while a game is running; a minimized launcher, `SWIFT_GLASS=off` or a graphics error still use the dimmed screen. The blur also uses less video memory.
- Every download and install progress bar is now slim (at most 380 points wide) with the percentage beside them.
- Headings and labels use real Inter SemiBold and Bold instead of the plain weight, card titles are easier to read, and buttons and title bars follow the purple theme instead of flat grey.
- The launcher uses less memory: it gives unused memory back to Windows after start-up, shortly after Minecraft launches, and while it is in the background. The install log and mod icon cache are now capped.
- More performance for low-end computers. Lite mode now skips edge smoothing, which means less work for the CPU on every frame, and loads smaller mod pictures.
- The launcher stops all animation and frame updates while its window is in the background or minimized, so it uses almost no CPU when you are not looking at it.
- The launcher uses less CPU: the install bar animates at 30 fps on Lite and only twice a second while the window is in the background, and on Windows the launcher runs at lower priority while Minecraft is running or the window is in the background, so the game and your other programs get the CPU first.
- New installs now close the launcher when Minecraft starts, so it uses no memory or CPU while you play. You can change this under "After Minecraft starts" in Settings (Keep open, Minimize or Close). Existing settings are not changed.
- Mod pictures are freed when Minecraft starts so the game can use that memory.
- New automatic RAM clean-up (Performance > Memory, on by default). When the computer is 90% full or has under 800 MB free, Swift drops its cached pictures and lists and gives that memory back to Windows, at most once a minute. It only frees Swift's own memory and never touches Minecraft or other programs.

## 1.11.0

- The install progress bar is smoother: it eases toward the real progress, never moves backwards, shows a moving highlight while it is waiting, and shows the current step under the bar.
- New "Interface performance" setting (Auto, Smooth, Lite). Lite is chosen automatically on entry-level hardware: shorter animations, no glow rings and a smaller hero image.
- Windows that open over the main screen (Account, Stop Minecraft) now look like frosted glass: the screen behind them is blurred and tinted. Lite, a minimized launcher, a running game, `SWIFT_GLASS=off` or any graphics error use a dimmed screen and a solid tinted panel instead.

## 1.10.1

- Fixed Microsoft browser sign-in not returning to the launcher: the local callback connection is now read in blocking mode (a Windows socket from a non-blocking listener is non-blocking too, so the redirect was dropped) and listens on 127.0.0.1.
- Added tests that simulate the browser redirect, a stray favicon request, a denied sign-in, and a timeout.

## 1.10.0

- Added selectable JVM flag sets: conservative G1 (default), tuned G1, and generational ZGC on Java 21 or newer.
- Added More Culling and Sodium Extra to the Fabric performance mods (optional).
- New Swift profiles start with video settings matched to the hardware; an existing options.txt is never overwritten.
- Added Windows tweaks: optional high CPU priority and a high-performance GPU preference.
- The launcher now waits for the game to exit instead of polling, can pause its animations while Minecraft runs, and can stay open, minimize, or close after launch.
- Added a benchmark (Performance page and `swift-launcher-cli --benchmark`) that compares flag sets using an external PresentMon and can reuse the best set for your machine.

## 1.9.0

- Added hardware-aware performance recommendations using detected CPU, memory, and GPU information.
- Added conservative, hardware-aware Minecraft RAM allocation and a JVM argument preview.
- Added an optional FPS graphics profile with lighter settings for older GPUs, including a legacy-GPU profile.
- Added a safe video-options update flow that preserves the existing Minecraft options and creates a one-time backup before applying the profile.
- Kept performance changes opt-in and preserved manual RAM and graphics controls.
- Preserved the existing purple animated interface, Microsoft sign-in flow, profiles, Fabric support, and Modrinth downloads.

## 1.8.0

- Restored Claude's purple animated launcher interface, including the sidebar, profile cards, and Explore Content experience.
- Added Microsoft browser sign-in with authenticated Minecraft Java launching.
- Kept the Installed Mods panel collapsed by default so it does not cover mod search results.
- Added a per-user Windows installer and release checksums.

## 1.7.0

- Rebuilt the home screen and sidebar: artwork, current profile, profile cards and Explore Content.
- Added a Profiles page. Each installed Minecraft version and modpack keeps its own worlds, and you can switch between them.
- Simple animations: smooth hover and press effects, a sliding sidebar and tab highlight, and pages and results that fade in.

## 1.6.0

- Reworked the desktop interface with Swift purple branding, a dedicated left navigation rail, account access in the top-right, and a larger Play/Stop action.
- Added profile overview cards with Explore and Settings shortcuts, plus an Explore entry beneath the main Play action.
- Brought the existing Modrinth content browser onto the home screen after installation while preserving the dedicated Explore page and existing download/install flows.
- Retained the initial setup controls for users who have not installed the Swift profile yet.

## 1.5.0

- Added a Profiles window for managing the local offline player profile and saving the player name.
- Added real download progress based on bytes received instead of an animated placeholder for mods and dependencies.
- Added download activity and progress reporting for resource packs and modpacks.
- Streamed downloads in bounded chunks, enforced download-size limits, checked declared content lengths, and retained checksum verification before installing files.
- Microsoft and Ely.by sign-in remain unavailable; the Profiles window clearly explains that online authentication requires registered OAuth applications.

## 1.4.1

- Fixed buttons being cut off on the Downloads page in smaller windows.
- Fixed resource pack and modpack installs, which were requesting the wrong Modrinth address.
- Added icons for resource packs, modpacks and installed items.
- Added a progress bar for modpack file downloads.
- Refreshed the launcher interface with a darker emerald visual theme, clearer panels, improved spacing, and animated pixel-terrain effects on the home screen.
- Renamed the Mods navigation area to Downloads and added separate Mods, Resource Packs, and Modpacks sections.
- Added Modrinth resource-pack search, compatible-version filtering, installation, and removal.
- Added Modrinth modpack search and .mrpack installation with support for Fabric, Quilt, Forge, and NeoForge, plus isolated modpack instances.
- Added Play/Stop controls, with a warning before force-stopping Minecraft. The home animation pauses while the game runs.
- Fixed the memory setting, which was not being passed to Minecraft.
- Your player name and memory choice are now remembered.
- Modpacks can be removed, with a confirmation because their worlds are deleted too.

## 1.3.0

- Launch Minecraft with the Windows `javaw.exe` runtime where available, avoiding the separate Java console window when pressing Play.
- Added Modrinth project icons to the Mods browser, with a clean fallback when an icon is unavailable.
- Improved mod installation feedback with named download/dependency stages and an animated in-progress indicator.
- Added a visible "Starting Minecraft..." state while the game process is being started.

## 1.2.1

- Improved the self-updater flow: after **Download Update** finishes and verifies the new executable, the action changes to **Relaunch Launcher** to apply it safely.
- Clarified the update status so users know when the download is ready to apply.

Release notes for each version. When a release is published, the matching section becomes the GitHub release notes shown to users.

## 1.2.0

- Added a standalone Minecraft installation and launch flow; the official Minecraft Launcher is no longer required.
- Installs the selected Minecraft version, Fabric loader, required libraries/assets, and the matching Java runtime.
- Added offline/local player-name support for launching the installed game.
- Keeps the Swift game instance, worlds, settings, and mods in a separate `swift` game folder.
- Added a Mods browser powered by Modrinth, with Fabric and Minecraft-version compatibility filtering.
- Automatically selects the newest compatible stable mod build, falling back to beta when no stable build exists.
- Installs required dependencies and tracks browser-installed mods separately from Swift's built-in performance mods.
- Re-syncs browser-installed mods when the Minecraft version changes and safely removes unused mod files.
- Windows x64 release builds include both the windowed launcher and CLI executable.
- Note: offline identities are not Microsoft-authenticated and cannot join servers that require online account authentication. Microsoft and Ely.by login are not included yet.

## 1.1.0

- Automatic updates: Swift Launcher checks GitHub for a newer version when it starts, and you can also press
  **Check for Updates** in Settings.
- One-click **Update Now**: the download is verified with SHA-256 before anything is installed, and
  **Restart Now** swaps in the new version safely. If the new version fails to start, your previous version is restored.
- New Settings page: update options, interface size and about information.
- Redesigned window that fits small laptop screens: the Install button stays in view and the page scrolls.
- Your Minecraft profiles, worlds and mods are never touched by an update.

## 1.0.0

- First release: one-click Fabric + Sodium performance profile for the official Minecraft Launcher.
