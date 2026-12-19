#!/usr/bin/env python3
"""Static structural check for Abacus.xcodeproj/project.pbxproj.

This check is toolchain-independent: it converts the OpenStep pbxproj to JSON with
`plutil` and verifies that every object reference resolves and that the app/test
targets are wired consistently. It also validates the shared scheme's
BlueprintIdentifiers.

It complements, and does not replace, the real `xcodebuild build` / `xcodebuild
test` gates that scripts/p0-verify.sh runs when a full Xcode is active: a
statically consistent project can still fail to compile, so this check never
counts as a build by itself.

Exit code 0 = structurally consistent; 1 = problems found.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PBXPROJ = ROOT / "Abacus.xcodeproj" / "project.pbxproj"
SCHEME = ROOT / "Abacus.xcodeproj" / "xcshareddata" / "xcschemes" / "Abacus.xcscheme"

ID_RE = re.compile(r"^[0-9A-F]{24}$")
OBJECT_DEF_RE = re.compile(r"^[ \t]*([0-9A-Fa-f]{24})[ \t]*=[ \t]*\{")


def mask_comments_and_strings(text: str) -> str:
    """Blank out comments and quoted strings while preserving character offsets.

    Brace counting must not be confused by braces inside ``/* ... */`` comments or
    quoted build settings.
    """
    out = list(text)
    index = 0
    length = len(text)
    while index < length:
        char = text[index]
        if char == "/" and index + 1 < length and text[index + 1] == "*":
            end = text.find("*/", index + 2)
            end = length if end == -1 else end + 2
            for position in range(index, end):
                if out[position] != "\n":
                    out[position] = " "
            index = end
        elif char == '"':
            end = index + 1
            while end < length:
                if text[end] == "\\":
                    end += 2
                    continue
                if text[end] == '"':
                    end += 1
                    break
                end += 1
            for position in range(index, min(end, length)):
                if out[position] != "\n":
                    out[position] = " "
            index = end
        else:
            index += 1
    return "".join(out)


def object_definition_ids(raw: str) -> list[str]:
    """Return every object ID as *defined* at the top level of ``objects``.

    ``plutil -convert json`` silently drops duplicate dictionary keys, so a file
    that defines the same 24-hex ID twice still converts to valid JSON. Xcode,
    however, resolves the ID to whichever class it sees and then crashes with an
    ``unrecognized selector`` error. This walker reads the raw OpenStep text and
    counts definitions before they can be collapsed.
    """
    masked = mask_comments_and_strings(raw)
    depth = 0
    ids: list[str] = []
    for line in masked.splitlines():
        match = OBJECT_DEF_RE.match(line)
        # The root dictionary is depth 1; its ``objects`` value is depth 2, so
        # top-level object definitions sit at depth 2 (nested TargetAttributes
        # keys are deeper).
        if match is not None and depth == 2:
            ids.append(match.group(1).upper())
        depth += line.count("{") - line.count("}")
    return ids


def load_pbxproj() -> dict:
    result = subprocess.run(
        ["plutil", "-convert", "json", "-o", "-", str(PBXPROJ)],
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(result.stdout)


def iter_strings(node):
    if isinstance(node, dict):
        for value in node.values():
            yield from iter_strings(value)
    elif isinstance(node, list):
        for value in node:
            yield from iter_strings(value)
    elif isinstance(node, str):
        yield node


def main() -> int:
    errors: list[str] = []
    project = load_pbxproj()
    objects = project.get("objects", {})
    if not objects:
        errors.append("objects map is empty")

    # Duplicate object definitions must fail before anything else: plutil hides
    # them, so the JSON checks below would otherwise pass on a corrupt project.
    raw_pbxproj = PBXPROJ.read_text(encoding="utf-8")
    defined_ids = object_definition_ids(raw_pbxproj)
    for identifier, count in sorted(Counter(defined_ids).items()):
        if count > 1:
            errors.append(
                f"object ID {identifier} is defined {count} times "
                "(duplicate pbxproj keys crash Xcode; plutil silently drops them)"
            )
    if len(defined_ids) != len(objects):
        errors.append(
            f"raw object definitions ({len(defined_ids)}) != parsed objects ({len(objects)}); "
            "duplicate keys were silently collapsed by plutil"
        )

    referenced = set()
    for node in objects.values():
        for value in iter_strings(node):
            if ID_RE.match(value):
                referenced.add(value)

    missing = sorted(referenced - set(objects))
    for identifier in missing:
        errors.append(f"referenced object {identifier} does not exist")

    # Targets live on the PBXProject (rootObject), not at the file root.
    root_object = objects.get(project.get("rootObject"), {})
    if root_object.get("isa") != "PBXProject":
        errors.append("rootObject is not a PBXProject")
    target_ids = root_object.get("targets", [])
    if not target_ids:
        errors.append("project has no targets")
    target_names = []
    for target_id in target_ids:
        target = objects.get(target_id)
        if target is None:
            errors.append(f"target {target_id} missing")
            continue
        if target.get("isa") != "PBXNativeTarget":
            errors.append(f"{target_id} is not a PBXNativeTarget")
        target_names.append(target.get("name"))
        if target.get("productReference") not in objects:
            errors.append(f"target {target.get('name')} productReference unresolved")
        config_list = objects.get(target.get("buildConfigurationList"))
        if config_list is None or config_list.get("isa") != "XCConfigurationList":
            errors.append(f"target {target.get('name')} has no XCConfigurationList")
        else:
            configs = config_list.get("buildConfigurations", [])
            if len(configs) != 2:
                errors.append(f"target {target.get('name')} must have Debug+Release configs")
            for config_id in configs:
                config = objects.get(config_id, {})
                settings = config.get("buildSettings", {})
                if settings.get("SWIFT_VERSION") != "6.0":
                    errors.append(f"target {target.get('name')} config missing SWIFT_VERSION=6.0")
                if settings.get("SWIFT_STRICT_CONCURRENCY") != "complete":
                    errors.append(f"target {target.get('name')} config missing SWIFT_STRICT_CONCURRENCY=complete")
        for dependency_id in target.get("dependencies", []):
            dependency = objects.get(dependency_id, {})
            if dependency.get("isa") != "PBXTargetDependency":
                errors.append(f"target {target.get('name')} dependency {dependency_id} is not PBXTargetDependency")
        for product_dependency in target.get("packageProductDependencies", []):
            if objects.get(product_dependency, {}).get("isa") != "XCSwiftPackageProductDependency":
                errors.append(f"target {target.get('name')} packageProductDependency {product_dependency} unresolved")

    # Standard Xcode layout links each Swift package product through a
    # PBXBuildFile whose `productRef` points at the XCSwiftPackageProductDependency,
    # and lists that PBXBuildFile in the target's Frameworks build phase. A target
    # that only declares `packageProductDependencies` is not fully wired, so guard
    # the full structure rather than trusting the declaration alone.
    for target_id in target_ids:
        target = objects.get(target_id, {})
        declared_products = target.get("packageProductDependencies", [])
        if not declared_products:
            continue
        frameworks_ids: list[str] = []
        for phase_id in target.get("buildPhases", []):
            phase = objects.get(phase_id, {})
            if phase.get("isa") == "PBXFrameworksBuildPhase":
                frameworks_ids.extend(phase.get("files", []))
        linked_product_refs = {
            objects.get(build_file_id, {}).get("productRef") for build_file_id in frameworks_ids
        }
        for dependency_id in declared_products:
            if dependency_id not in linked_product_refs:
                errors.append(
                    f"target {target.get('name')} package product {dependency_id} "
                    "has no PBXBuildFile productRef in its Frameworks phase"
                )

    for expected in ("Abacus", "AbacusAppTests", "AbacusUITests"):
        if expected not in target_names:
            errors.append(f"missing target {expected}")

    # Package pinning.
    remote = {
        obj.get("repositoryURL"): obj.get("requirement", {})
        for obj in objects.values()
        if obj.get("isa") == "XCRemoteSwiftPackageReference"
    }
    expected_remote = {
        "https://github.com/sqlcipher/GRDB.swift.git": ("exactVersion", "7.11.1"),
        "https://github.com/sqlcipher/SQLCipher.swift.git": ("exactVersion", "4.19.0"),
    }
    for url, (kind, version) in expected_remote.items():
        requirement = remote.get(url)
        if requirement is None:
            errors.append(f"missing remote package {url}")
        elif requirement.get("kind") != kind or requirement.get("version") != version:
            errors.append(f"{url} not pinned to exact {version}")
    unexpected = set(remote) - set(expected_remote)
    if unexpected:
        errors.append(f"unexpected remote package dependencies: {sorted(unexpected)}")

    local = [
        obj.get("relativePath")
        for obj in objects.values()
        if obj.get("isa") == "XCLocalSwiftPackageReference"
    ]
    if local != ["AbacusCore"]:
        errors.append(f"expected one local package 'AbacusCore', got {local}")

    # Scheme references must point at real targets.
    scheme_text = SCHEME.read_text(encoding="utf-8")
    blueprints = re.findall(r'BlueprintIdentifier = "([0-9A-F]{24})"', scheme_text)
    if not blueprints:
        errors.append("scheme has no BlueprintIdentifier entries")
    for blueprint in blueprints:
        if objects.get(blueprint, {}).get("isa") != "PBXNativeTarget":
            errors.append(f"scheme BlueprintIdentifier {blueprint} is not a target")
    for expected in ("AbacusAppTests", "AbacusUITests"):
        if expected not in scheme_text:
            errors.append(f"scheme does not reference {expected}")

    if errors:
        print("XCODEPROJ CHECK FAILED")
        for error in errors:
            print(f"  - {error}")
        return 1

    print("XCODEPROJ CHECK PASSED")
    print(f"  objects: {len(objects)}")
    print(f"  targets: {', '.join(filter(None, target_names))}")
    print(f"  remote packages pinned: {', '.join(f'{u}@{r.get('version')}' for u, r in sorted(remote.items()))}")
    print(f"  local packages: {', '.join(local)}")
    print(f"  scheme blueprints: {', '.join(blueprints)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
