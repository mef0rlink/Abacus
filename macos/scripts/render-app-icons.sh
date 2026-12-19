#!/usr/bin/env bash
# Export the default bundle icon and theme previews with the app's own renderer.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ICON_EXPORT_DIR="$(mktemp -d "${TMPDIR:-/tmp}/abacus-icon-export.XXXXXX")"
trap 'rm -rf "$ICON_EXPORT_DIR"' EXIT
xcrun swiftc -parse-as-library -swift-version 6 -module-name AbacusIconExport \
  "$ROOT/AbacusApp/SharedUI/Theme/ThemeID.swift" \
  "$ROOT/AbacusApp/SharedUI/Theme/DesignTokens.swift" \
  "$ROOT/AbacusApp/SharedUI/Theme/ThemePalette.swift" \
  "$ROOT/AbacusApp/SharedUI/Theme/ApplicationIcon.swift" \
  "$ROOT/scripts/render-app-icons.swift" -o "$ICON_EXPORT_DIR/export"
"$ICON_EXPORT_DIR/export" "$ROOT"
