# Changelog

## 1.7.1

- Your Microsoft sign-in is now remembered. Swift Launcher signs you back in when it starts.
- The saved sign-in is encrypted for your Windows account. **Sign out** deletes it.

## 1.7.0

- Added Microsoft account sign-in through your browser, so Play can launch with your Minecraft Java profile.

- Added a Windows installer with Start Menu and optional desktop shortcuts.
- Installs per-user under Local AppData, so the built-in updater can replace the launcher without administrator access.
- Release assets include the installer, standalone executables, and SHA-256 checksums for verified in-app updates.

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
