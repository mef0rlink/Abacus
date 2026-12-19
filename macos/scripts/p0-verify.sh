#!/usr/bin/env bash
#
# P0 verification entry point.
#
# Executes every gate required by the P0 exit criteria in Abacus-开发计划.md:
#   * AbacusCore tests (pure Swift, Swift Testing)
#   * root package tests (real file-backed SQLCipher + key envelope + export)
#   * plutil / xmllint structural checks on the Xcode project and scheme
#   * pbxproj reference-integrity + dependency pinning check
#   * dependency-boundary grep over the pure-Swift core and the two manifests
#   * when a full Xcode is active: arm64 `xcodebuild build` and `xcodebuild test`
#     for the real Xcode bundles (AbacusAppTests XCTest + AbacusUITests XCUITest)
#
# Exit status:
#   * 0        every gate above ran and passed.
#   * non-zero any gate failed, and also when no full Xcode is active: without
#              xcodebuild the Xcode build/test gates cannot run, so P0 is
#              reported INCOMPLETE rather than successful.
#
# Xcode environment:
#   * Derived data always defaults to a unique temporary directory under /tmp
#     (never the Desktop workspace): the XCUITest runner fails to bootstrap
#     when derived data lives inside the sandboxed workspace — see
#     docs/P0-技术可行性报告.md. Reuse a fixed directory with
#     ABACUS_XCODE_DERIVED=/some/dir.
#   * Set ABACUS_XCODE_CLONES to pass -clonedSourcePackagesDirPath and reuse an
#     existing package checkout cache, e.g. the workspace's
#     .xcode-deriveddata/SourcePackages3.
#   * Package resolution uses -packageCachePath "$ROOT/.spm-cache/deps".
#   * The script never rewrites package URLs (no file:// mirroring) and never
#     disables test code signing.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

export CLANG_MODULE_CACHE_PATH="$ROOT/.spm-cache/clang"
export SWIFT_MODULECACHE_PATH="$ROOT/.spm-cache/swift"
export TMPDIR="$ROOT/.spm-cache/tmp"
mkdir -p "$CLANG_MODULE_CACHE_PATH" "$SWIFT_MODULECACHE_PATH" "$TMPDIR" "$ROOT/.spm-cache/deps"

SPM=(--disable-sandbox --cache-path "$ROOT/.spm-cache/deps")

section() { printf '\n========== %s ==========\n' "$1"; }

section "1. AbacusCore tests (pure Swift)"
swift test --package-path "$ROOT/AbacusCore" "${SPM[@]}"

section "2. Root tests (real SQLCipher, Swift Testing)"
swift test --package-path "$ROOT" "${SPM[@]}"

section "3. Xcode project / scheme plist structure"
plutil -lint "$ROOT/Abacus.xcodeproj/project.pbxproj"
xmllint --noout "$ROOT/Abacus.xcodeproj/xcshareddata/xcschemes/Abacus.xcscheme"
xmllint --noout "$ROOT/Abacus.xcodeproj/project.xcworkspace/contents.xcworkspacedata"

section "4. Xcode project reference integrity + dependency pinning"
python3 "$ROOT/scripts/check_xcodeproj.py"

section "5. AbacusCore dependency boundary (must be empty)"
set +e
violations=$(grep -RInE '^[[:space:]]*import[[:space:]]+(GRDB|SQLCipher|Security|LocalAuthentication|SwiftUI|AppKit|CryptoKit|CommonCrypto)' \
  "$ROOT/AbacusCore/Sources" || true)
set -e
if [[ -n "$violations" ]]; then
  echo "$violations"
  echo "BOUNDARY VIOLATION: AbacusCore imported a forbidden module"
  exit 1
fi
echo "no forbidden imports under AbacusCore/Sources"

section "6. External dependency surface (only GRDB + SQLCipher, exact)"
grep -n 'sqlcipher/GRDB.swift' "$ROOT/Package.swift"
grep -n 'sqlcipher/SQLCipher.swift' "$ROOT/Package.swift"
if grep -qE 'github.com' "${ROOT}/AbacusCore/Package.swift"; then
  echo "BOUNDARY VIOLATION: AbacusCore/Package.swift has external dependencies"
  exit 1
fi
echo "AbacusCore/Package.swift has no external dependencies"

section "7. Full Xcode detection"
XCODE_FULL=0
if command -v xcodebuild >/dev/null 2>&1 && xcodebuild -version >/dev/null 2>&1; then
  XCODE_FULL=1
fi

if [[ "$XCODE_FULL" -ne 1 ]]; then
  echo "Full Xcode is not active: 'xcodebuild -version' did not succeed."
  echo "The xcodebuild build/test gates (XCTest + XCUITest) could not run."
  echo
  echo "P0 INCOMPLETE: the Xcode gates of the Abacus-开发计划.md P0 exit criteria"
  echo "have NOT run, so P0 must not be reported as passed."
  echo "Select a full Xcode and re-run, e.g.:"
  echo "  sudo xcode-select -s /Applications/Xcode.app/Contents/Developer"
  exit 1
fi

xcodebuild -version
echo "active developer directory: $(xcode-select -p)"
echo "xctest: $(xcrun --find xctest)"
if [[ "$(uname -m)" != "arm64" ]]; then
  echo "P0 requires arm64 (macOS 15 on Apple silicon); this host is $(uname -m)."
  exit 1
fi

# Derived data must default to a unique /tmp directory: an XCUITest run whose
# derived data lives inside the Desktop workspace fails to bootstrap
# ("mktemp: Operation not permitted" for AbacusUITests-Runner.app).
if [[ -n "${ABACUS_XCODE_DERIVED:-}" ]]; then
  XCODE_DERIVED="$ABACUS_XCODE_DERIVED"
  mkdir -p "$XCODE_DERIVED"
else
  XCODE_DERIVED="$(mktemp -d /tmp/abacus-xcode-derived.XXXXXX)"
fi
export TMPDIR="$XCODE_DERIVED/tmp"
mkdir -p "$TMPDIR"
echo "derived data: $XCODE_DERIVED"

XCODEBUILD=(
  xcodebuild
  -project "$ROOT/Abacus.xcodeproj"
  -scheme Abacus
  -destination 'platform=macOS,arch=arm64'
  -derivedDataPath "$XCODE_DERIVED"
  -packageCachePath "$ROOT/.spm-cache/deps"
)

if [[ -n "${ABACUS_XCODE_CLONES:-}" ]]; then
  XCODEBUILD+=(-clonedSourcePackagesDirPath "$ABACUS_XCODE_CLONES")
  echo "cloned source packages: $ABACUS_XCODE_CLONES"
fi

section "8. Xcode build (arm64: Abacus + AbacusAppTests + AbacusUITests)"
"${XCODEBUILD[@]}" build

section "9. Xcode test (arm64: AbacusAppTests XCTest + AbacusUITests XCUITest)"
"${XCODEBUILD[@]}" test

section "10. P0 summary"
printf '%s\n' \
  "P0 verification PASSED:" \
  "  * SwiftPM AbacusCore tests + root SQLCipher tests" \
  "  * Xcode project static structure + dependency-boundary checks" \
  "  * arm64 xcodebuild build and test (XCTest + XCUITest)"
