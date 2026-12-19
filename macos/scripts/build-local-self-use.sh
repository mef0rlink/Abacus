#!/usr/bin/env bash
# Use an existing free development identity, with no expiring provisioning profile.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
OUTPUT="$ROOT/.p7-artifacts/local-self-use"
DERIVED="$OUTPUT/derived"
mkdir -p "$OUTPUT"
IDENTITY="$(security find-identity -v -p codesigning | awk '/"Apple Development:/ { print $2; exit }')"
if [[ -z "$IDENTITY" ]]; then
  printf '%s\n' 'An Apple Development identity is required to build an update; create a free Personal Team certificate in Xcode.' >&2
  exit 1
fi
bash "$ROOT/scripts/render-app-icons.sh"
xcodebuild build -project "$ROOT/Abacus.xcodeproj" -scheme Abacus \
  -configuration Release -destination 'generic/platform=macOS' \
  -derivedDataPath "$DERIVED" -packageCachePath "$ROOT/.spm-cache/deps" \
  -clonedSourcePackagesDirPath "$ROOT/.xcode-deriveddata/SourcePackages" \
  'ARCHS=arm64 x86_64' ONLY_ACTIVE_ARCH=NO CODE_SIGN_STYLE=Manual \
  "CODE_SIGN_IDENTITY=$IDENTITY" 'DEVELOPMENT_TEAM=' 'CODE_SIGN_ENTITLEMENTS=' CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO \
  'OTHER_CODE_SIGN_FLAGS=--timestamp' \
  > "$OUTPUT/build.log" 2>&1
APP="$DERIVED/Build/Products/Release/Abacus.app"
test ! -e "$APP/Contents/embedded.provisionprofile"
codesign --verify --deep --strict --verbose=2 "$APP" 2> "$OUTPUT/signature.log"
codesign -d --verbose=4 --entitlements :- "$APP" >> "$OUTPUT/signature.log" 2>&1
python3 - "$APP" <<'PY'
import plistlib, subprocess, sys
from pathlib import Path
app = Path(sys.argv[1])
signature = subprocess.run(['codesign', '-d', '--verbose=4', str(app)], capture_output=True, check=True).stderr.decode()
assert 'Authority=Apple Development:' in signature and 'Timestamp=' in signature, signature
assert 'runtime' in signature and 'TeamIdentifier=not set' not in signature, signature
raw = subprocess.run(['codesign', '-d', '--entitlements', ':-', str(app)], capture_output=True, check=True).stdout
entitlements = plistlib.loads(raw) if raw.strip() else {}
for key in ('com.apple.application-identifier', 'keychain-access-groups', 'com.apple.security.get-task-allow',
            'com.apple.security.cs.disable-library-validation'):
    assert not entitlements.get(key), (key, entitlements)
assert not list(app.rglob('*.provisionprofile'))
team = next(line for line in signature.splitlines() if line.startswith('TeamIdentifier='))
for framework in (app / 'Contents/Frameworks').glob('*.framework'):
    details = subprocess.run(['codesign', '-d', '--verbose=4', str(framework)], capture_output=True, check=True).stderr.decode()
    assert team in details and 'Timestamp=' in details, details
print('Timestamped local signature verified; runtime and library validation retained; no provisioning profile.')
PY
ditto -c -k --keepParent "$APP" "$OUTPUT/Abacus-本机长期自用版.zip"
shasum -a 256 "$OUTPUT/Abacus-本机长期自用版.zip" > "$OUTPUT/package-sha256.txt"
printf 'Package: %s\n' "$OUTPUT/Abacus-本机长期自用版.zip"
