#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export JAVA_HOME="${JAVA_HOME:?Please set JAVA_HOME to JDK 21}"
export ANDROID_HOME="${ANDROID_HOME:?Please set ANDROID_HOME to your Android SDK}"

EVIDENCE_DIR="${1:-$ROOT_DIR/docs/p0-evidence}"
mkdir -p "$EVIDENCE_DIR"

echo "== [1/5] :core:test (includes verifyCoreIsolation) =="
./gradlew :core:test 2>&1 | tee "$EVIDENCE_DIR/core-test.txt"

echo "== [2/5] :data:testDebugUnitTest =="
./gradlew :data:testDebugUnitTest 2>&1 | tee "$EVIDENCE_DIR/data-unit-test.txt"

echo "== [3/5] Whitelist, manifest permission checks, debug assemblies =="
./gradlew verifyDependencyWhitelist \
  :app:verifyDebugNoNetworkPermission \
  :app:verifyReleaseNoNetworkPermission \
  :app:assembleDebug \
  :data:assembleDebug 2>&1 | tee "$EVIDENCE_DIR/whitelist-and-debug.txt"

echo "== [4/5] Connected Android tests (requires booted device/emulator) =="
./gradlew :data:connectedAndroidTest :app:connectedAndroidTest 2>&1 | tee "$EVIDENCE_DIR/connected-android-test.txt"

echo "== [5/5] Release APK & apkanalyzer checks =="
./gradlew :app:assembleRelease 2>&1 | tee "$EVIDENCE_DIR/assemble-release.txt"

APK_PATH="$ROOT_DIR/app/build/outputs/apk/release/app-release.apk"
{
  echo "APK_PATH=$APK_PATH"
  echo "stat_bytes=$(stat -f%z "$APK_PATH")"
  echo "apkanalyzer_file_size=$("$ANDROID_HOME/cmdline-tools/latest/bin/apkanalyzer" apk file-size "$APK_PATH")"
  echo "apkanalyzer_download_size=$("$ANDROID_HOME/cmdline-tools/latest/bin/apkanalyzer" apk download-size "$APK_PATH")"
  echo "=== apkanalyzer manifest permissions ==="
  "$ANDROID_HOME/cmdline-tools/latest/bin/apkanalyzer" manifest permissions "$APK_PATH" || true
  echo "=== unzip -lv lib/arm64-v8a/libsqlcipher.so & classes*.dex ==="
  unzip -lv "$APK_PATH" | grep -E "libsqlcipher\.so|classes.*\.dex" || true
} 2>&1 | tee "$EVIDENCE_DIR/release-apk-metrics.txt"
