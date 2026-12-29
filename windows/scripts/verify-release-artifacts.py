#!/usr/bin/env python3
"""Deterministic release artifact verifier for Abacus Windows builds (N7).

Uses Python 3 stdlib only, zero network calls, zero third-party dependencies.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from pathlib import Path

WEB_DIST_LIMIT_BYTES = 300 * 1024  # 307,200 B
EXE_LIMIT_BYTES = 12 * 1024 * 1024  # 12 MiB
NSIS_LIMIT_BYTES = 8 * 1024 * 1024  # 8 MiB
INSTALL_LIMIT_BYTES = 18 * 1024 * 1024  # 18 MiB
MTIME_SKEW_TOLERANCE_SECS = 2

SEMVER_RE = (
    r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)"
    r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
)
SEMVER_FULL_RE = re.compile(rf"^{SEMVER_RE}$")
NSIS_INSTALLER_RE = re.compile(
    rf"^(?P<product>.+)_(?P<version>{SEMVER_RE})_(?P<arch>[A-Za-z0-9]+)-setup\.exe$"
)
SHA256_HEX_RE = re.compile(r"^[0-9a-fA-F]{64}$")
SHA256_LINE_RE = re.compile(r"^(?P<sha256>[0-9a-fA-F]{64})  (?P<name>[^\r\n]+)$")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def dir_size_and_files(root: Path) -> tuple[int, list[Path]]:
    total = 0
    files: list[Path] = []
    for entry in sorted(root.rglob("*")):
        if entry.is_file():
            total += entry.stat().st_size
            files.append(entry)
    return total, files


def load_version_metadata(root: Path) -> dict[str, str]:
    tauri_conf_path = root / "src-tauri" / "tauri.conf.json"
    cargo_toml_path = root / "src-tauri" / "Cargo.toml"
    if not tauri_conf_path.is_file():
        raise ValueError(f"missing {tauri_conf_path}")
    if not cargo_toml_path.is_file():
        raise ValueError(f"missing {cargo_toml_path}")

    tauri_conf = json.loads(tauri_conf_path.read_text(encoding="utf-8"))
    cargo_toml = tomllib.loads(cargo_toml_path.read_text(encoding="utf-8"))

    tauri_version = str(tauri_conf.get("version", "")).strip()
    product_name = str(tauri_conf.get("productName", "")).strip()
    cargo_version = str(cargo_toml.get("package", {}).get("version", "")).strip()

    if not tauri_version or not cargo_version or not product_name:
        raise ValueError("tauri.conf.json version/productName or Cargo.toml package.version is empty")
    if not SEMVER_FULL_RE.fullmatch(tauri_version):
        raise ValueError(f"invalid SemVer version in tauri.conf.json: {tauri_version!r}")
    if tauri_version != cargo_version:
        raise ValueError(
            f"version mismatch: tauri.conf.json={tauri_version!r} != src-tauri/Cargo.toml={cargo_version!r}"
        )
    return {
        "product_name": product_name,
        "version": tauri_version,
    }


def parse_and_verify_nsis_name(
    filename: str,
    expected_product: str,
    expected_version: str,
    expected_arch: str,
) -> dict[str, str]:
    match = NSIS_INSTALLER_RE.fullmatch(filename)
    if not match:
        raise ValueError(
            f"NSIS installer name {filename!r} does not match expected format "
            "<product>_<semver>_<arch>-setup.exe"
        )
    parsed_product = match.group("product")
    parsed_version = match.group("version")
    parsed_arch = match.group("arch")

    if parsed_product != expected_product:
        raise ValueError(
            f"NSIS installer name {filename!r} product {parsed_product!r} does not match "
            f"expected productName {expected_product!r}"
        )
    if parsed_version != expected_version:
        raise ValueError(
            f"NSIS installer name {filename!r} version {parsed_version!r} does not match "
            f"expected version {expected_version!r}"
        )
    if parsed_arch.lower() != expected_arch.lower():
        raise ValueError(
            f"NSIS installer name {filename!r} arch {parsed_arch!r} does not match "
            f"expected arch {expected_arch!r}"
        )
    return {
        "product_name": parsed_product,
        "version": parsed_version,
        "arch": parsed_arch.lower(),
    }


def check_preflight_bundle(bundle_dir: Path) -> None:
    if not bundle_dir.exists():
        return
    if not bundle_dir.is_dir():
        raise ValueError(f"bundle path is not a directory: {bundle_dir}")
    stale = sorted(p.name for p in bundle_dir.glob("*.exe") if p.is_file())
    if stale:
        raise ValueError(
            f"stale installer(s) already present in {bundle_dir}: {', '.join(stale)}; "
            "refusing ambiguous build output"
        )


def build_deterministic_zip(
    stage_dir: Path,
    zip_path: Path,
    extra_entries: dict[str, bytes] | None = None,
) -> None:
    _, files = dir_size_and_files(stage_dir)
    entries: dict[str, bytes] = {}
    for file_path in files:
        rel = file_path.relative_to(stage_dir).as_posix()
        entries[rel] = file_path.read_bytes()
    if extra_entries:
        for rel, data in extra_entries.items():
            if rel in entries:
                raise ValueError(f"duplicate zip entry name: {rel!r}")
            entries[rel] = data

    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for rel in sorted(entries):
            info = zipfile.ZipInfo(rel, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            zf.writestr(info, entries[rel])


def verify_checksums_file(base_dir: Path, checksums_path: Path) -> list[tuple[str, str]]:
    if not base_dir.is_dir():
        raise ValueError(f"checksum base directory not found: {base_dir}")
    if not checksums_path.is_file():
        raise ValueError(f"checksum file not found: {checksums_path}")

    raw_lines = checksums_path.read_text(encoding="utf-8").splitlines()
    entries: list[tuple[str, str]] = []
    seen_names: set[str] = set()
    base_resolved = base_dir.resolve()

    for lineno, line in enumerate(raw_lines, start=1):
        if not line:
            continue
        match = SHA256_LINE_RE.fullmatch(line)
        if not match:
            raise ValueError(
                f"invalid checksum line {lineno} in {checksums_path}: {line!r}"
            )
        expected_sha = match.group("sha256").lower()
        name = match.group("name")
        if name in seen_names:
            raise ValueError(f"duplicate entry {name!r} in {checksums_path}")
        seen_names.add(name)

        rel_path = Path(name)
        if rel_path.is_absolute() or ".." in rel_path.parts or "\\" in name:
            raise ValueError(f"unsafe path {name!r} in {checksums_path}")
        target = (base_dir / rel_path).resolve()
        try:
            target.relative_to(base_resolved)
        except ValueError as exc:
            raise ValueError(f"path escapes base directory: {name!r}") from exc
        if not target.is_file():
            raise ValueError(f"checksum target file missing: {name!r} in {base_dir}")

        actual_sha = sha256_file(target).lower()
        if actual_sha != expected_sha:
            raise ValueError(
                f"checksum mismatch for {name!r}: expected {expected_sha}, got {actual_sha}"
            )
        entries.append((expected_sha, name))

    if not entries:
        raise ValueError(f"checksum file is empty: {checksums_path}")
    return entries


def verify_build(
    root: Path,
    exe_path: Path,
    nsis_dir: Path,
    web_dist: Path,
    portable_stage: Path,
    out_dir: Path,
    build_start_epoch: int,
    commit: str,
    dirty: bool,
    expected_arch: str = "x64",
) -> dict[str, object]:
    meta = load_version_metadata(root)
    product_name = meta["product_name"]
    version = meta["version"]
    arch = expected_arch.strip()
    if not arch:
        raise ValueError("expected_arch must not be empty")

    # 1. Verify output directory is fresh/empty so artifacts never mix across commits.
    if out_dir.exists():
        if not out_dir.is_dir():
            raise ValueError(f"out_dir is not a directory: {out_dir}")
        existing = sorted(p.name for p in out_dir.iterdir())
        if existing:
            raise ValueError(
                f"out_dir {out_dir} is not empty (contains: {', '.join(existing)}); "
                "use a fresh commit-scoped output directory"
            )

    # 2. Verify web/dist size.
    if not web_dist.is_dir():
        raise ValueError(f"web_dist directory not found: {web_dist}")
    web_bytes, web_files = dir_size_and_files(web_dist)
    if not web_files:
        raise ValueError(f"web_dist is empty: {web_dist}")
    if web_bytes > WEB_DIST_LIMIT_BYTES:
        raise ValueError(f"web/dist exceeds 300 KB limit ({web_bytes} > {WEB_DIST_LIMIT_BYTES})")

    # 3. Verify main release executable freshness & size.
    if not exe_path.is_file():
        raise ValueError(f"release executable not found: {exe_path}")
    exe_stat = exe_path.stat()
    if exe_stat.st_mtime < build_start_epoch - MTIME_SKEW_TOLERANCE_SECS:
        raise ValueError(
            f"release executable appears stale (mtime={int(exe_stat.st_mtime)} < build_start={build_start_epoch})"
        )
    if exe_stat.st_size > EXE_LIMIT_BYTES:
        raise ValueError(f"executable exceeds 12 MiB limit ({exe_stat.st_size} > {EXE_LIMIT_BYTES})")
    exe_sha = sha256_file(exe_path)

    # 4. Verify NSIS installer uniqueness, exact productName/SemVer/arch, freshness & size.
    if not nsis_dir.is_dir():
        raise ValueError(f"nsis bundle directory not found: {nsis_dir}")
    nsis_candidates = sorted(p for p in nsis_dir.glob("*.exe") if p.is_file())
    if len(nsis_candidates) != 1:
        names = [p.name for p in nsis_candidates]
        raise ValueError(
            f"expected exactly 1 NSIS installer in {nsis_dir}, found {len(nsis_candidates)}: {names}"
        )
    nsis_file = nsis_candidates[0]
    parsed_nsis = parse_and_verify_nsis_name(nsis_file.name, product_name, version, arch)
    nsis_stat = nsis_file.stat()
    if nsis_stat.st_mtime < build_start_epoch - MTIME_SKEW_TOLERANCE_SECS:
        raise ValueError(
            f"NSIS installer appears stale (mtime={int(nsis_stat.st_mtime)} < build_start={build_start_epoch})"
        )
    if nsis_stat.st_size > NSIS_LIMIT_BYTES:
        raise ValueError(
            f"NSIS installer exceeds 8 MiB limit ({nsis_stat.st_size} > {NSIS_LIMIT_BYTES})"
        )

    # 5. Verify portable stage contents, executable SHA-256 identity & unpacked size.
    if not portable_stage.is_dir():
        raise ValueError(f"portable stage directory not found: {portable_stage}")
    portable_exe = portable_stage / "Abacus.exe"
    portable_readme = portable_stage / "README.md"
    if not portable_exe.is_file():
        raise ValueError(f"portable stage missing Abacus.exe: {portable_stage}")
    if not portable_readme.is_file():
        raise ValueError(f"portable stage missing README.md: {portable_stage}")
    portable_exe_sha = sha256_file(portable_exe)
    if portable_exe_sha != exe_sha:
        raise ValueError(
            f"portable stage Abacus.exe sha256 mismatch: expected {exe_sha}, got {portable_exe_sha}"
        )
    portable_readme_sha = sha256_file(portable_readme)
    portable_checksum_lines = [
        f"{exe_sha}  Abacus.exe",
        f"{portable_readme_sha}  README.md",
    ]
    portable_checksum_bytes = ("\n".join(portable_checksum_lines) + "\n").encode("utf-8")

    stage_bytes, _ = dir_size_and_files(portable_stage)
    portable_bytes = stage_bytes + len(portable_checksum_bytes)
    if portable_bytes > INSTALL_LIMIT_BYTES:
        raise ValueError(
            f"portable unpacked size exceeds 18 MiB limit ({portable_bytes} > {INSTALL_LIMIT_BYTES})"
        )

    # 6. Emit verified release artifacts only after every gate passed.
    out_dir.mkdir(parents=True, exist_ok=True)
    setup_out = out_dir / "Abacus-Setup-x64.exe"
    zip_out = out_dir / "Abacus-Portable-x64.zip"
    setup_out.write_bytes(nsis_file.read_bytes())
    build_deterministic_zip(
        portable_stage,
        zip_out,
        extra_entries={"checksums-portable.txt": portable_checksum_bytes},
    )

    setup_sha = sha256_file(setup_out)
    zip_sha = sha256_file(zip_out)

    # Outer checksums.txt lists strictly the distributed archive/installer artifacts
    # (never intermediate build exe names or post-updated release-manifest.json).
    checksum_lines = [
        f"{setup_sha}  Abacus-Setup-x64.exe",
        f"{zip_sha}  Abacus-Portable-x64.zip",
    ]
    (out_dir / "checksums.txt").write_text("\n".join(checksum_lines) + "\n", encoding="utf-8")

    manifest: dict[str, object] = {
        "product_name": product_name,
        "version": version,
        "arch": parsed_nsis["arch"],
        "commit": commit,
        "dirty": dirty,
        "build_start_epoch": build_start_epoch,
        "web_dist_bytes": web_bytes,
        "portable_unpacked_bytes": portable_bytes,
        "installed_footprint_verified": False,
        "uninstall_clean_verified": False,
        "artifacts": {
            "executable": {
                "file_name": exe_path.name,
                "size_bytes": exe_stat.st_size,
                "sha256": exe_sha,
            },
            "nsis_installer": {
                "source_file_name": nsis_file.name,
                "file_name": setup_out.name,
                "size_bytes": nsis_stat.st_size,
                "sha256": setup_sha,
            },
            "portable_zip": {
                "file_name": zip_out.name,
                "size_bytes": zip_out.stat().st_size,
                "sha256": zip_sha,
            },
        },
    }
    (out_dir / "release-manifest.json").write_text(
        json.dumps(manifest, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    return manifest


def verify_install(
    install_dir: Path,
    manifest_out: Path,
    release_manifest_path: Path,
    limit_bytes: int,
) -> dict[str, object]:
    if not release_manifest_path.is_file():
        raise ValueError(f"release manifest not found: {release_manifest_path}")
    rel_data = json.loads(release_manifest_path.read_text(encoding="utf-8"))
    expected_exe_sha = str(
        rel_data.get("artifacts", {}).get("executable", {}).get("sha256", "")
    ).strip().lower()
    if not SHA256_HEX_RE.fullmatch(expected_exe_sha):
        raise ValueError(
            f"release manifest missing valid artifacts.executable.sha256: {release_manifest_path}"
        )

    if not install_dir.is_dir():
        raise ValueError(f"install directory not found: {install_dir}")
    total_bytes, files = dir_size_and_files(install_dir)
    if not files:
        raise ValueError(f"install directory is empty: {install_dir}")

    main_exes = [
        p
        for p in files
        if p.relative_to(install_dir).as_posix().lower() in {"abacus.exe", "abacus-desktop.exe"}
    ]
    if not main_exes:
        raise ValueError(f"installed directory missing main executable (Abacus.exe): {install_dir}")
    if len(main_exes) > 1:
        names = [p.relative_to(install_dir).as_posix() for p in main_exes]
        raise ValueError(f"installed directory contains multiple main executables: {names}")
    main_exe = main_exes[0]
    main_exe_rel = main_exe.relative_to(install_dir).as_posix()

    rel_lower = {p.relative_to(install_dir).as_posix().lower() for p in files}
    has_uninstaller = any("uninstall" in name and name.endswith(".exe") for name in rel_lower)
    if not has_uninstaller:
        raise ValueError(f"installed directory missing uninstaller (*uninstall*.exe): {install_dir}")
    if total_bytes > limit_bytes:
        raise ValueError(
            f"actual installed footprint exceeds limit ({total_bytes} > {limit_bytes} bytes)"
        )

    installed_exe_sha = sha256_file(main_exe).lower()
    if installed_exe_sha != expected_exe_sha:
        raise ValueError(
            f"installed main executable {main_exe_rel!r} sha256 mismatch: "
            f"expected {expected_exe_sha}, got {installed_exe_sha}"
        )

    entries = [
        {
            "path": p.relative_to(install_dir).as_posix(),
            "size_bytes": p.stat().st_size,
            "sha256": sha256_file(p),
        }
        for p in files
    ]
    installed_manifest: dict[str, object] = {
        "total_bytes": total_bytes,
        "file_count": len(entries),
        "limit_bytes": limit_bytes,
        "main_executable_path": main_exe_rel,
        "main_executable_sha256": installed_exe_sha,
        "files": entries,
    }
    manifest_out.parent.mkdir(parents=True, exist_ok=True)
    manifest_out.write_text(
        json.dumps(installed_manifest, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )

    rel_data["installed_footprint_verified"] = True
    rel_data["installed_bytes"] = total_bytes
    rel_data["installed_file_count"] = len(entries)
    rel_data["installed_main_executable"] = main_exe_rel
    rel_data["installed_main_executable_sha256"] = installed_exe_sha
    release_manifest_path.write_text(
        json.dumps(rel_data, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    return installed_manifest


def verify_uninstall(install_dir: Path, release_manifest_path: Path | None) -> None:
    if install_dir.exists():
        leftovers = sorted(p.relative_to(install_dir).as_posix() for p in install_dir.rglob("*"))
        if leftovers:
            raise ValueError(
                f"uninstall left residue in {install_dir}: {', '.join(leftovers)}"
            )
    if release_manifest_path is not None and release_manifest_path.is_file():
        rel_data = json.loads(release_manifest_path.read_text(encoding="utf-8"))
        rel_data["uninstall_clean_verified"] = True
        release_manifest_path.write_text(
            json.dumps(rel_data, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )


def _create_fake_repo(base: Path, product_name: str = "Abacus", tauri_ver: str = "0.1.0", cargo_ver: str = "0.1.0") -> None:
    (base / "src-tauri").mkdir(parents=True, exist_ok=True)
    (base / "src-tauri" / "tauri.conf.json").write_text(
        json.dumps({"productName": product_name, "version": tauri_ver}),
        encoding="utf-8",
    )
    (base / "src-tauri" / "Cargo.toml").write_text(
        f'[package]\nname = "abacus-desktop"\nversion = "{cargo_ver}"\nedition = "2021"\n',
        encoding="utf-8",
    )


def _write_sized(path: Path, size: int, mtime: int, fill: bytes = b"x") -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(fill * size)
    os.utime(path, (mtime, mtime))


def _expect_fail(name: str, fn, substr: str) -> None:
    try:
        fn()
    except ValueError as exc:
        if substr not in str(exc):
            raise AssertionError(f"case {name}: expected {substr!r} in {exc!r}") from exc
        return
    raise AssertionError(f"case {name}: expected ValueError containing {substr!r}")


def _run_system_checksum_check(base_dir: Path, checksum_file: Path) -> None:
    if os.name == "nt":
        # Windows runners may expose Strawberry Perl's shasum.bat on PATH, which
        # CreateProcess cannot launch by bare name; verify_checksums_file() already
        # validates every SHA-256 entry with hashlib.
        return
    shasum_bin = shutil.which("shasum")
    sha256sum_bin = shutil.which("sha256sum")
    if shasum_bin:
        cmd = [shasum_bin, "-a", "256", "-c", checksum_file.name]
    elif sha256sum_bin:
        cmd = [sha256sum_bin, "-c", checksum_file.name]
    else:
        return
    proc = subprocess.run(cmd, cwd=base_dir, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"system checksum check {cmd} failed in {base_dir}: "
            f"stdout={proc.stdout!r} stderr={proc.stderr!r}"
        )


def run_self_test() -> int:
    build_start = 1_790_000_000
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)

        # 1. Version match & mismatch
        good_repo = root / "good_repo"
        _create_fake_repo(good_repo)
        assert load_version_metadata(good_repo)["version"] == "0.1.0"

        bad_ver_repo = root / "bad_ver_repo"
        _create_fake_repo(bad_ver_repo, tauri_ver="0.1.0", cargo_ver="0.2.0")
        _expect_fail("version_mismatch", lambda: load_version_metadata(bad_ver_repo), "version mismatch")

        bad_semver_repo = root / "bad_semver_repo"
        _create_fake_repo(bad_semver_repo, tauri_ver="0.1", cargo_ver="0.1")
        _expect_fail("invalid_semver", lambda: load_version_metadata(bad_semver_repo), "invalid SemVer")

        # 2. Preflight bundle stale .exe detection
        empty_bundle = root / "empty_bundle"
        empty_bundle.mkdir()
        check_preflight_bundle(empty_bundle)

        stale_bundle = root / "stale_bundle"
        _write_sized(stale_bundle / "Abacus_0.0.9_x64-setup.exe", 16, build_start)
        _expect_fail("preflight_stale", lambda: check_preflight_bundle(stale_bundle), "stale installer")

        # 3. Clean verify_build + artifact manifest
        web_dist = root / "web_dist"
        _write_sized(web_dist / "index.html", 128, build_start)
        exe = root / "abacus-desktop.exe"
        _write_sized(exe, 1024, build_start)
        nsis_dir = root / "nsis_ok"
        _write_sized(nsis_dir / "Abacus_0.1.0_x64-setup.exe", 512, build_start)
        stage = root / "stage_ok"
        _write_sized(stage / "Abacus.exe", 1024, build_start)
        _write_sized(stage / "README.md", 64, build_start, fill=b"r")
        out_ok = root / "out_ok"

        manifest = verify_build(
            good_repo, exe, nsis_dir, web_dist, stage, out_ok, build_start, "abc123def456", False, "x64"
        )
        assert manifest["version"] == "0.1.0"
        assert manifest["arch"] == "x64"
        assert manifest["installed_footprint_verified"] is False
        assert manifest["uninstall_clean_verified"] is False
        assert (out_ok / "Abacus-Setup-x64.exe").is_file()
        assert (out_ok / "Abacus-Portable-x64.zip").is_file()
        assert (out_ok / "checksums.txt").is_file()
        assert (out_ok / "release-manifest.json").is_file()

        # 3b. Positive pre-release SemVer exact match
        pre_repo = root / "pre_repo"
        _create_fake_repo(pre_repo, tauri_ver="0.1.0-rc.1", cargo_ver="0.1.0-rc.1")
        nsis_pre = root / "nsis_pre"
        _write_sized(nsis_pre / "Abacus_0.1.0-rc.1_x64-setup.exe", 512, build_start)
        pre_manifest = verify_build(
            pre_repo, exe, nsis_pre, web_dist, stage, root / "out_pre", build_start, "preshas", False, "x64"
        )
        assert pre_manifest["version"] == "0.1.0-rc.1"

        # 4. Non-empty out_dir rejected
        _expect_fail(
            "non_empty_out_dir",
            lambda: verify_build(good_repo, exe, nsis_dir, web_dist, stage, out_ok, build_start, "newsha", False, "x64"),
            "not empty",
        )

        # 5. 0 installers rejected
        nsis_empty = root / "nsis_empty"
        nsis_empty.mkdir()
        _expect_fail(
            "zero_nsis",
            lambda: verify_build(good_repo, exe, nsis_empty, web_dist, stage, root / "o_zero", build_start, "s", False, "x64"),
            "found 0",
        )

        # 6. 2 installers rejected
        nsis_two = root / "nsis_two"
        _write_sized(nsis_two / "Abacus_0.1.0_x64-setup.exe", 512, build_start)
        _write_sized(nsis_two / "Abacus_0.0.9_x64-setup.exe", 512, build_start)
        _expect_fail(
            "two_nsis",
            lambda: verify_build(good_repo, exe, nsis_two, web_dist, stage, root / "o_two", build_start, "s", False, "x64"),
            "found 2",
        )

        # 7. Exact NSIS name rejection cases (wrong version, prefix/prerelease, wrong arch, wrong product, bad suffix)
        exact_cases = [
            ("wrong_ver_nsis", "Abacus_0.0.9_x64-setup.exe", "expected version"),
            ("wrong_ver_prefix_10", "Abacus_10.1.0_x64-setup.exe", "expected version"),
            ("wrong_ver_prerelease", "Abacus_0.1.0-rc.1_x64-setup.exe", "expected version"),
            ("wrong_arch_arm64", "Abacus_0.1.0_arm64-setup.exe", "expected arch"),
            ("wrong_arch_x86", "Abacus_0.1.0_x86-setup.exe", "expected arch"),
            ("wrong_product_abacuspro", "AbacusPro_0.1.0_x64-setup.exe", "expected productName"),
            ("wrong_product_other", "Other_0.1.0_x64-setup.exe", "expected productName"),
            ("bad_suffix_nsis", "Abacus_0.1.0_x64-setup-old.exe", "expected format"),
        ]
        for case_name, bad_name, expected_substr in exact_cases:
            bad_dir = root / f"nsis_{case_name}"
            _write_sized(bad_dir / bad_name, 512, build_start)
            bad_out = root / f"out_{case_name}"
            _expect_fail(
                case_name,
                lambda d=bad_dir, o=bad_out: verify_build(
                    good_repo, exe, d, web_dist, stage, o, build_start, "s", False, "x64"
                ),
                expected_substr,
            )
            assert not bad_out.exists(), f"{case_name} should not create out_dir on failure"

        # 8. Stale mtime NSIS rejected
        nsis_stale = root / "nsis_stale"
        _write_sized(nsis_stale / "Abacus_0.1.0_x64-setup.exe", 512, build_start - 10)
        _expect_fail(
            "stale_nsis",
            lambda: verify_build(good_repo, exe, nsis_stale, web_dist, stage, root / "o_st", build_start, "s", False, "x64"),
            "appears stale",
        )

        # 9. Oversized web_dist rejected
        web_big = root / "web_big"
        _write_sized(web_big / "index.html", WEB_DIST_LIMIT_BYTES + 1, build_start)
        _expect_fail(
            "web_too_big",
            lambda: verify_build(good_repo, exe, nsis_dir, web_big, stage, root / "o_wb", build_start, "s", False, "x64"),
            "300 KB limit",
        )

        # 10. Oversized exe rejected
        exe_big = root / "exe_big.exe"
        _write_sized(exe_big, EXE_LIMIT_BYTES + 1, build_start)
        _expect_fail(
            "exe_too_big",
            lambda: verify_build(good_repo, exe_big, nsis_dir, web_dist, stage, root / "o_eb", build_start, "s", False, "x64"),
            "12 MiB limit",
        )

        # 11. Oversized NSIS rejected
        nsis_big = root / "nsis_big"
        _write_sized(nsis_big / "Abacus_0.1.0_x64-setup.exe", NSIS_LIMIT_BYTES + 1, build_start)
        _expect_fail(
            "nsis_too_big",
            lambda: verify_build(good_repo, exe, nsis_big, web_dist, stage, root / "o_nb", build_start, "s", False, "x64"),
            "8 MiB limit",
        )

        # 12a. Portable stage Abacus.exe sha256 mismatch rejected
        stage_mismatch = root / "stage_mismatch"
        _write_sized(stage_mismatch / "Abacus.exe", 1024, build_start, fill=b"y")
        _write_sized(stage_mismatch / "README.md", 64, build_start, fill=b"r")
        out_stage_mismatch = root / "o_sm"
        _expect_fail(
            "portable_exe_sha_mismatch",
            lambda: verify_build(
                good_repo, exe, nsis_dir, web_dist, stage_mismatch, out_stage_mismatch, build_start, "s", False, "x64"
            ),
            "portable stage Abacus.exe sha256 mismatch",
        )
        assert not out_stage_mismatch.exists()

        # 12b. Oversized portable stage rejected (with matching Abacus.exe)
        stage_big = root / "stage_big"
        _write_sized(stage_big / "Abacus.exe", 1024, build_start)
        _write_sized(stage_big / "README.md", INSTALL_LIMIT_BYTES, build_start, fill=b"r")
        _expect_fail(
            "portable_too_big",
            lambda: verify_build(good_repo, exe, nsis_dir, web_dist, stage_big, root / "o_pb", build_start, "s", False, "x64"),
            "18 MiB limit",
        )

        # 13. Install footprint verification (mismatch fail, missing uninstaller fail, >18 MiB fail, clean pass)
        rel_manifest = out_ok / "release-manifest.json"
        rel_manifest_mismatch = root / "release-manifest-mismatch.json"
        rel_manifest_mismatch.write_text(rel_manifest.read_text(encoding="utf-8"), encoding="utf-8")
        install_mismatch = root / "install_mismatch"
        _write_sized(install_mismatch / "Abacus.exe", 1024, build_start, fill=b"z")
        _write_sized(install_mismatch / "uninstall.exe", 256, build_start)
        im_mismatch_out = root / "im_mismatch.json"
        _expect_fail(
            "install_exe_sha_mismatch",
            lambda: verify_install(install_mismatch, im_mismatch_out, rel_manifest_mismatch, INSTALL_LIMIT_BYTES),
            "sha256 mismatch",
        )
        assert not im_mismatch_out.exists()
        assert json.loads(rel_manifest_mismatch.read_text(encoding="utf-8"))["installed_footprint_verified"] is False

        install_no_uninst = root / "install_no_uninst"
        _write_sized(install_no_uninst / "Abacus.exe", 1024, build_start)
        _expect_fail(
            "install_missing_uninstaller",
            lambda: verify_install(install_no_uninst, root / "im2.json", rel_manifest, INSTALL_LIMIT_BYTES),
            "missing uninstaller",
        )

        install_huge = root / "install_huge"
        _write_sized(install_huge / "Abacus.exe", 1024, build_start)
        _write_sized(install_huge / "uninstall.exe", 256, build_start)
        _expect_fail(
            "install_too_big",
            lambda: verify_install(install_huge, root / "im3.json", rel_manifest, 1000),
            "exceeds limit",
        )

        install_ok = root / "install_ok"
        _write_sized(install_ok / "Abacus.exe", 1024, build_start)
        _write_sized(install_ok / "uninstall.exe", 256, build_start)
        inst_manifest = out_ok / "installed-manifest.json"
        im = verify_install(install_ok, inst_manifest, rel_manifest, INSTALL_LIMIT_BYTES)
        assert im["file_count"] == 2
        assert im["total_bytes"] == 1280
        updated_rel = json.loads(rel_manifest.read_text(encoding="utf-8"))
        assert updated_rel["installed_footprint_verified"] is True

        # 14. Uninstall residue verification (leftover fail, clean pass)
        _expect_fail(
            "uninstall_residue",
            lambda: verify_uninstall(install_ok, None),
            "left residue",
        )
        missing_after_uninstall = root / "install_removed"
        verify_uninstall(missing_after_uninstall, rel_manifest)
        updated_rel2 = json.loads(rel_manifest.read_text(encoding="utf-8"))
        assert updated_rel2["uninstall_clean_verified"] is True

        # 15. End-to-end delivery directory check (only the 5 CI-uploaded files)
        delivery_files = [
            "Abacus-Setup-x64.exe",
            "Abacus-Portable-x64.zip",
            "checksums.txt",
            "release-manifest.json",
            "installed-manifest.json",
        ]
        delivery_dir = root / "delivery_dir"
        delivery_dir.mkdir()
        for fname in delivery_files:
            shutil.copy2(out_ok / fname, delivery_dir / fname)

        outer_entries = verify_checksums_file(delivery_dir, delivery_dir / "checksums.txt")
        assert [name for _, name in outer_entries] == [
            "Abacus-Setup-x64.exe",
            "Abacus-Portable-x64.zip",
        ]
        _run_system_checksum_check(delivery_dir, delivery_dir / "checksums.txt")

        unpacked_dir = root / "unpacked_dir"
        unpacked_dir.mkdir()
        with zipfile.ZipFile(delivery_dir / "Abacus-Portable-x64.zip", "r") as zf:
            zf.extractall(unpacked_dir)
        assert sorted(p.name for p in unpacked_dir.iterdir()) == [
            "Abacus.exe",
            "README.md",
            "checksums-portable.txt",
        ]
        inner_entries = verify_checksums_file(unpacked_dir, unpacked_dir / "checksums-portable.txt")
        assert [name for _, name in inner_entries] == ["Abacus.exe", "README.md"]
        _run_system_checksum_check(unpacked_dir, unpacked_dir / "checksums-portable.txt")

        final_rel = json.loads((delivery_dir / "release-manifest.json").read_text(encoding="utf-8"))
        assert sha256_file(unpacked_dir / "Abacus.exe") == final_rel["artifacts"]["executable"]["sha256"]

    print(
        "VERIFY-RELEASE-ARTIFACTS SELF-TEST PASS: clean + prerelease + 5-file delivery E2E + 22 negative cases intercepted."
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify Abacus Windows release artifacts")
    parser.add_argument("--self-test", action="store_true")
    sub = parser.add_subparsers(dest="cmd")

    p_ver = sub.add_parser("check-versions")
    p_ver.add_argument("--root", type=Path, default=Path("."))

    p_pre = sub.add_parser("preflight-bundle")
    p_pre.add_argument("--bundle-dir", type=Path, required=True)

    p_build = sub.add_parser("verify-build")
    p_build.add_argument("--root", type=Path, required=True)
    p_build.add_argument("--exe", type=Path, required=True)
    p_build.add_argument("--nsis-dir", type=Path, required=True)
    p_build.add_argument("--web-dist", type=Path, required=True)
    p_build.add_argument("--portable-stage", type=Path, required=True)
    p_build.add_argument("--out-dir", type=Path, required=True)
    p_build.add_argument("--build-start-epoch", type=int, required=True)
    p_build.add_argument("--commit", default="unknown")
    p_build.add_argument("--dirty", choices=["0", "1"], default="0")
    p_build.add_argument("--expected-arch", default="x64")

    p_chk = sub.add_parser("verify-checksums")
    p_chk.add_argument("--dir", type=Path, required=True)
    p_chk.add_argument("--file", type=Path, required=True)

    p_inst = sub.add_parser("verify-install")
    p_inst.add_argument("--install-dir", type=Path, required=True)
    p_inst.add_argument("--manifest-out", type=Path, required=True)
    p_inst.add_argument("--release-manifest", type=Path, required=True)
    p_inst.add_argument("--limit-bytes", type=int, default=INSTALL_LIMIT_BYTES)

    p_uninst = sub.add_parser("verify-uninstall")
    p_uninst.add_argument("--install-dir", type=Path, required=True)
    p_uninst.add_argument("--release-manifest", type=Path, default=None)

    args = parser.parse_args()
    if args.self_test:
        return run_self_test()

    try:
        if args.cmd == "check-versions":
            print(json.dumps(load_version_metadata(args.root)))
            return 0
        if args.cmd == "preflight-bundle":
            check_preflight_bundle(args.bundle_dir)
            print(f"PREFLIGHT PASS: no stale installers in {args.bundle_dir}")
            return 0
        if args.cmd == "verify-build":
            manifest = verify_build(
                root=args.root,
                exe_path=args.exe,
                nsis_dir=args.nsis_dir,
                web_dist=args.web_dist,
                portable_stage=args.portable_stage,
                out_dir=args.out_dir,
                build_start_epoch=args.build_start_epoch,
                commit=args.commit,
                dirty=args.dirty == "1",
                expected_arch=args.expected_arch,
            )
            print(json.dumps(manifest, indent=2, ensure_ascii=False))
            return 0
        if args.cmd == "verify-checksums":
            entries = verify_checksums_file(args.dir, args.file)
            print(f"CHECKSUMS PASS: verified {len(entries)} file(s) in {args.dir}")
            return 0
        if args.cmd == "verify-install":
            manifest = verify_install(
                install_dir=args.install_dir,
                manifest_out=args.manifest_out,
                release_manifest_path=args.release_manifest,
                limit_bytes=args.limit_bytes,
            )
            print(json.dumps(manifest, indent=2, ensure_ascii=False))
            return 0
        if args.cmd == "verify-uninstall":
            verify_uninstall(args.install_dir, args.release_manifest)
            print(f"UNINSTALL VERIFY PASS: no residue in {args.install_dir}")
            return 0
    except ValueError as exc:
        print(f"RELEASE VERIFY FAIL: {exc}", file=sys.stderr)
        return 1

    parser.print_help(sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
