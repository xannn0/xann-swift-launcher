#!/usr/bin/env bash
# Local build (needs JDK 17+21, Android SDK + NDK 25.2.9519653, gradle 8.11). CI does the same steps.
set -euo pipefail
cd "$(dirname "$0")/.."
UP=$(cat android/UPSTREAM_COMMIT)
[ -d pojav ] || git clone https://github.com/PojavLauncherTeam/PojavLauncher.git pojav
git -C pojav checkout -q "$UP"
git -C pojav apply --check ../android/patches/0001-swift-launcher.patch 2>/dev/null && git -C pojav apply ../android/patches/0001-swift-launcher.patch || echo "patch already applied"
echo "Now fetch LTW + the three JREs exactly as .github/workflows/build-apk.yml does, then:"
echo "  (cd pojav && gradle :jre_lwjgl3glfw:build && gradle :app_pojavlauncher:assembleDebug)"
