#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
swift build --product P6AcceptanceProbe
probe="$(swift build --show-bin-path)/P6AcceptanceProbe"
root="$(mktemp -d /tmp/abacus-p6-probe-XXXXXXXX)"
echo "Isolated crash fixtures: $root"
"$probe" create "$root"
for point in snapshotExported generationValidated beforePointerSwitch afterPointerSwitch afterReopen; do
    candidate="${root}-${point}"
    cp -R "$root" "$candidate"
    status=0
    "$probe" restore-crash "$candidate" "$point" || status=$?
    test "$status" -eq 137
    echo "SIGKILL at $point: exit=$status"
    "$probe" verify "$candidate"
done
candidate="${root}-export"
cp -R "$root" "$candidate"
before="$(shasum -a 256 "$candidate/snapshot.abacusbackup")"
status=0
"$probe" export-crash "$candidate" || status=$?
test "$status" -eq 137
test "$before" = "$(shasum -a 256 "$candidate/snapshot.abacusbackup")"
echo "SIGKILL during export: prior published backup unchanged"
"$probe" verify "$candidate"
echo "P6 independent-process crash verification passed"
