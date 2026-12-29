#!/usr/bin/env python3
"""Static invariant checker for Abacus Windows (zero-network, zero-float, isolation, CSP, release profile)."""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import deque
from pathlib import Path
import tomllib

FORBIDDEN_CRATES = frozenset(
    {
        "reqwest",
        "hyper",
        "hyper-util",
        "ureq",
        "curl",
        "curl-sys",
        "surf",
        "isahc",
        "attohttpc",
        "minreq",
        "rustls",
        "native-tls",
        "tokio-rustls",
        "tokio-native-tls",
        "tungstenite",
        "tokio-tungstenite",
        "tauri-plugin-http",
        "tauri-plugin-updater",
        "tauri-plugin-websocket",
        "socket2",
        "h2",
        "h3",
        "quinn",
        "tonic",
        "axum",
        "actix-web",
        "warp",
        "rocket",
        "tower-http",
        "diesel",
        "sea-orm",
        "sqlx",
    }
)

FORBIDDEN_CORE_DEPS = frozenset(
    {
        "rusqlite",
        "libsqlite3-sys",
        "tauri",
        "windows",
        "windows-sys",
        "tokio",
    }
)

FORBIDDEN_CORE_SOURCE_PATTERNS = [
    ("rusqlite", re.compile(r"\brusqlite\b")),
    ("libsqlite3_sys", re.compile(r"\blibsqlite3_sys\b")),
    ("tauri", re.compile(r"\btauri\b")),
    ("windows", re.compile(r"\bwindows(?:_sys)?\b")),
    ("tokio", re.compile(r"\btokio\b")),
    ("std::fs", re.compile(r"\bstd::fs\b")),
    ("std::net", re.compile(r"\bstd::net\b")),
    ("std::process", re.compile(r"\bstd::process\b")),
]

FLOAT_PATTERN = re.compile(
    r"\b(?:f32|f64)\b"
    r"|\d[\d_]*_?f(?:32|64)\b"
    r"|(?<![\w.])\d[\d_]*(?:\.\d[\d_]*(?:[eE][+-]?\d[\d_]*)?|[eE][+-]?\d[\d_]*)"
    r"|(?<![\w.])\d[\d_]*\.(?![\d.\w])"
)
GROUPED_STD_USE_PATTERN = re.compile(r"\buse\s+(?:::\s*)?std::([^;]+);")
FORBIDDEN_STD_USE_MODULES = [
    ("std::fs", re.compile(r"\bfs\b")),
    ("std::net", re.compile(r"\bnet\b")),
    ("std::process", re.compile(r"\bprocess\b")),
]

ALLOWED_WEB_DEPS = frozenset({"preact"})
ALLOWED_WEB_DEV_DEPS = frozenset(
    {"vite", "typescript", "@preact/preset-vite", "vitest"}
)

FORBIDDEN_WEB_NETWORK_PATTERNS = [
    ("fetch(", re.compile(r"\bfetch\s*\(")),
    ("XMLHttpRequest", re.compile(r"\bXMLHttpRequest\b")),
    ("WebSocket", re.compile(r"\bWebSocket\b")),
    ("EventSource", re.compile(r"\bEventSource\b")),
    ("sendBeacon", re.compile(r"\bsendBeacon\b")),
    ("http://", re.compile(r"http://")),
    ("https://", re.compile(r"https://")),
    ("ws://", re.compile(r"ws://")),
    ("wss://", re.compile(r"wss://")),
]

HARDCODED_COLOR_PATTERNS = [
    ("hex color", re.compile(r"#[0-9a-fA-F]{3,8}\b")),
    ("rgb()/rgba()", re.compile(r"\brgba?\s*\(")),
    ("hsl()/hsla()", re.compile(r"\bhsla?\s*\(")),
]

REQUIRED_CSP_DIRECTIVES = [
    "default-src 'self'",
    "connect-src 'none'",
    "img-src 'self' data:",
    "style-src 'self'",
    "script-src 'self'",
    "object-src 'none'",
    "frame-src 'none'",
    "base-uri 'none'",
]

REQUIRED_RELEASE_PROFILE = {
    "opt-level": "z",
    "lto": "fat",
    "codegen-units": 1,
    "panic": "abort",
    "strip": "symbols",
}


def strip_rust_comments_and_strings(src: str) -> str:
    """Strip Rust line/block comments and string/char literals while preserving newlines."""
    out: list[str] = []
    i = 0
    n = len(src)
    while i < n:
        ch = src[i]
        nxt = src[i + 1] if i + 1 < n else ""
        # Line comment
        if ch == "/" and nxt == "/":
            while i < n and src[i] != "\n":
                i += 1
            continue
        # Block comment (supports nesting)
        if ch == "/" and nxt == "*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if src[i] == "/" and i + 1 < n and src[i + 1] == "*":
                    depth += 1
                    i += 2
                elif src[i] == "*" and i + 1 < n and src[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    if src[i] == "\n":
                        out.append("\n")
                    i += 1
            continue
        # Raw string r#"..."#
        if ch == "r" and nxt in ('"', "#"):
            j = i + 1
            hashes = 0
            while j < n and src[j] == "#":
                hashes += 1
                j += 1
            if j < n and src[j] == '"':
                end_marker = '"' + ("#" * hashes)
                j += 1
                end_idx = src.find(end_marker, j)
                if end_idx == -1:
                    break
                out.append("\n" * src[j:end_idx].count("\n"))
                i = end_idx + len(end_marker)
                continue
        # Normal string literal
        if ch == '"':
            i += 1
            while i < n:
                if src[i] == "\\":
                    i += 2
                    continue
                if src[i] == '"':
                    i += 1
                    break
                if src[i] == "\n":
                    out.append("\n")
                i += 1
            out.append('""')
            continue
        # Char literal (avoid stripping lifetimes like 'a)
        if ch == "'" and i + 2 < n:
            if src[i + 1] == "\\" and i + 3 < n and src[i + 3] == "'":
                i += 4
                out.append("''")
                continue
            if src[i + 2] == "'":
                i += 3
                out.append("''")
                continue
        out.append(ch)
        i += 1
    return "".join(out)


def strip_web_comments(src: str) -> str:
    """Strip /* */ and // comments from JS/TS/CSS/HTML-ish text."""
    src = re.sub(r"/\*.*?\*/", "", src, flags=re.DOTALL)
    src = re.sub(r"<!--.*?-->", "", src, flags=re.DOTALL)
    out_lines: list[str] = []
    for line in src.splitlines():
        idx = line.find("//")
        if idx != -1:
            # Preserve URL schemes like http://, https://, ws://, wss:// for network scan
            prefix = line[:idx]
            if not re.search(r"(?:https?|wss?):$", prefix):
                line = prefix
        out_lines.append(line)
    return "\n".join(out_lines)


DESKTOP_TARGETS = (
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
)

def resolve_cargo_command(
    base_env: dict[str, str] | None = None,
    default_cargo_bin: Path | None = None,
) -> tuple[str, dict[str, str]]:
    env = (base_env if base_env is not None else os.environ).copy()
    cargo = shutil.which("cargo", path=env.get("PATH"))
    if cargo:
        return cargo, env

    candidates: list[Path] = []
    cargo_home = env.get("CARGO_HOME", "").strip()
    if cargo_home:
        candidates.append(Path(cargo_home) / "bin")
    else:
        candidates.append(
            default_cargo_bin if default_cargo_bin is not None else Path.home() / ".cargo" / "bin"
        )

    for bin_dir in candidates:
        cargo = shutil.which("cargo", path=str(bin_dir))
        if cargo:
            existing_path = env.get("PATH", "")
            env["PATH"] = f"{bin_dir}{os.pathsep}{existing_path}" if existing_path else str(bin_dir)
            return cargo, env

    raise FileNotFoundError(
        "cargo not found in PATH, CARGO_HOME/bin, or ~/.cargo/bin; "
        "ensure Rust is installed and set PATH (or CARGO_HOME / RUSTUP_HOME) before running check-invariants.py"
    )


def _dep_name(raw: str) -> str:
    # Cargo.lock dependencies can be "name" or "name version" or "name version (source)"
    return raw.split(" ", 1)[0].strip()


def _only_via_tauri_mobile_reqwest(
    target_crate: str,
    reverse_deps: dict[str, set[str]],
    all_pkgs: set[str],
) -> bool:
    """Return True iff every reverse dependency path from target_crate passes through tauri -> reqwest
    (or, solely for lockfile-level optional socket2, tokio <- tauri when desktop tokio has no 'net')."""
    # Direct forbidden crate itself: reqwest is only permitted when every parent is tauri.
    if target_crate == "reqwest":
        parents = reverse_deps.get("reqwest", set())
        return bool(parents) and parents == {"tauri"}

    # Walk upstream from target_crate; block any path that reaches a root or non-tauri workspace
    # crate without first passing through the edge (reqwest <- tauri), or (for socket2 only)
    # the edge (tokio <- tauri).
    visited: set[str] = {target_crate}
    queue: deque[str] = deque([target_crate])
    saw_allowed_boundary = False

    while queue:
        node = queue.popleft()
        parents = reverse_deps.get(node, set())
        if not parents:
            # Reached a top-level package without crossing an allowed tauri boundary.
            return False
        for parent in parents:
            if node == "reqwest" and parent == "tauri":
                saw_allowed_boundary = True
                continue
            if node == "reqwest" and parent != "tauri":
                return False
            if target_crate == "socket2" and node == "tokio" and parent == "tauri":
                saw_allowed_boundary = True
                continue
            if parent in all_pkgs and parent not in visited:
                visited.add(parent)
                queue.append(parent)
    return saw_allowed_boundary


def check_cargo_lock(root: Path, errors: list[str], *, verify_cargo_tree: bool = True) -> None:
    lock_path = root / "Cargo.lock"
    if not lock_path.exists():
        errors.append("Cargo.lock is missing (run cargo check/test first)")
        return
    data = tomllib.loads(lock_path.read_text(encoding="utf-8"))
    packages = data.get("package", [])
    all_pkgs: set[str] = set()
    reverse_deps: dict[str, set[str]] = {}
    for pkg in packages:
        name = pkg.get("name", "")
        if not name:
            continue
        all_pkgs.add(name)
        for dep in pkg.get("dependencies", []):
            dep_name = _dep_name(dep)
            reverse_deps.setdefault(dep_name, set()).add(name)

    for name in sorted(all_pkgs):
        if name in FORBIDDEN_CRATES:
            if not _only_via_tauri_mobile_reqwest(name, reverse_deps, all_pkgs):
                errors.append(f"Cargo.lock contains forbidden crate: {name}")

    if not verify_cargo_tree:
        return

    try:
        cargo_bin, cargo_env = resolve_cargo_command()
    except FileNotFoundError as exc:
        errors.append(str(exc))
        return

    for target in DESKTOP_TARGETS:
        proc = subprocess.run(
            [
                cargo_bin,
                "tree",
                "--locked",
                "--offline",
                "--target",
                target,
                "--edges",
                "normal,build,dev",
                "--prefix",
                "none",
            ],
            cwd=root,
            env=cargo_env,
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            detail = (proc.stderr or proc.stdout).strip().splitlines()
            first = detail[0] if detail else f"exit {proc.returncode}"
            errors.append(f"cargo tree failed for target {target}: {first}")
            continue
        target_crates = {
            line.split(" ", 1)[0].strip()
            for line in proc.stdout.splitlines()
            if line.strip()
        }
        hits = sorted(target_crates & FORBIDDEN_CRATES)
        for hit in hits:
            errors.append(f"Desktop target {target} dependency graph contains forbidden crate: {hit}")

        tokio_proc = subprocess.run(
            [
                cargo_bin,
                "tree",
                "--locked",
                "--offline",
                "--target",
                target,
                "-e",
                "features",
                "-i",
                "tokio",
            ],
            cwd=root,
            env=cargo_env,
            capture_output=True,
            text=True,
            check=False,
        )
        if tokio_proc.returncode != 0:
            detail = (tokio_proc.stderr or tokio_proc.stdout).strip().splitlines()
            first = detail[0] if detail else f"exit {tokio_proc.returncode}"
            errors.append(f"cargo tree tokio feature check failed for target {target}: {first}")
        elif 'tokio feature "net"' in tokio_proc.stdout:
            errors.append(f"Desktop target {target} enables forbidden tokio feature \"net\"")


def check_cargo_tomls(root: Path, errors: list[str]) -> None:
    root_toml_path = root / "Cargo.toml"
    if not root_toml_path.exists():
        errors.append("Root Cargo.toml is missing")
        return
    root_data = tomllib.loads(root_toml_path.read_text(encoding="utf-8"))
    release = root_data.get("profile", {}).get("release", {})
    for key, expected in REQUIRED_RELEASE_PROFILE.items():
        actual = release.get(key)
        if actual != expected:
            errors.append(
                f"Root Cargo.toml [profile.release].{key} must be {expected!r}, got {actual!r}"
            )

    for toml_path in sorted(root.rglob("Cargo.toml")):
        rel_parts = toml_path.relative_to(root).parts
        if "target" in rel_parts or "node_modules" in rel_parts:
            continue
        data = tomllib.loads(toml_path.read_text(encoding="utf-8"))
        for section in ("dependencies", "dev-dependencies", "build-dependencies"):
            deps = data.get(section, {})
            tokio_spec = deps.get("tokio")
            if isinstance(tokio_spec, dict) and "full" in tokio_spec.get("features", []):
                errors.append(f"{toml_path}: tokio must not enable 'full' feature")

    core_toml_path = root / "crates" / "abacus-core" / "Cargo.toml"
    if not core_toml_path.exists():
        errors.append("crates/abacus-core/Cargo.toml is missing")
        return
    core_data = tomllib.loads(core_toml_path.read_text(encoding="utf-8"))
    for dep in core_data.get("dependencies", {}):
        if dep in FORBIDDEN_CORE_DEPS or dep in FORBIDDEN_CRATES:
            errors.append(f"abacus-core has forbidden dependency: {dep}")


def check_rust_sources(root: Path, errors: list[str]) -> None:
    core_src = root / "crates" / "abacus-core" / "src"
    if core_src.exists():
        for rs in sorted(core_src.rglob("*.rs")):
            cleaned = strip_rust_comments_and_strings(rs.read_text(encoding="utf-8"))
            for label, pat in FORBIDDEN_CORE_SOURCE_PATTERNS:
                if pat.search(cleaned):
                    errors.append(f"{rs}: abacus-core must not reference {label}")
            for use_match in GROUPED_STD_USE_PATTERN.finditer(cleaned):
                body = use_match.group(1)
                for label, mod_pat in FORBIDDEN_STD_USE_MODULES:
                    if mod_pat.search(body):
                        errors.append(f"{rs}: abacus-core must not import {label}")
            if FLOAT_PATTERN.search(cleaned):
                errors.append(f"{rs}: floating-point type or literal forbidden in abacus-core")

    for label, rel in (("abacus-data", Path("crates/abacus-data/src")), ("src-tauri", Path("src-tauri/src"))):
        src_dir = root / rel
        if src_dir.exists():
            for rs in sorted(src_dir.rglob("*.rs")):
                cleaned = strip_rust_comments_and_strings(rs.read_text(encoding="utf-8"))
                if FLOAT_PATTERN.search(cleaned):
                    errors.append(f"{rs}: floating-point type or literal forbidden in {label}")


def check_web(root: Path, errors: list[str]) -> None:
    pkg_path = root / "web" / "package.json"
    if not pkg_path.exists():
        errors.append("web/package.json is missing")
        return
    pkg = json.loads(pkg_path.read_text(encoding="utf-8"))
    deps = set(pkg.get("dependencies", {}).keys())
    if deps != ALLOWED_WEB_DEPS:
        errors.append(
            f"web/package.json dependencies must be exactly {sorted(ALLOWED_WEB_DEPS)}, got {sorted(deps)}"
        )
    dev_deps = set(pkg.get("devDependencies", {}).keys())
    for dep in sorted(dev_deps):
        if dep not in ALLOWED_WEB_DEV_DEPS and not dep.startswith("@types/"):
            errors.append(f"web/package.json has forbidden devDependency: {dep}")

    index_html = root / "web" / "index.html"
    scan_files: list[Path] = []
    if index_html.exists():
        scan_files.append(index_html)
    web_src = root / "web" / "src"
    if web_src.exists():
        for p in sorted(web_src.rglob("*")):
            if p.is_file() and p.suffix in {".ts", ".tsx", ".js", ".jsx", ".css", ".html", ".svg"}:
                scan_files.append(p)

    tokens_css = (root / "web" / "src" / "theme" / "tokens.css").resolve()
    for p in scan_files:
        text = strip_web_comments(p.read_text(encoding="utf-8"))
        for label, pat in FORBIDDEN_WEB_NETWORK_PATTERNS:
            if pat.search(text):
                errors.append(f"{p}: forbidden network/external reference '{label}'")
        if p.resolve() == tokens_css or ".test." in p.name:
            continue
        for label, pat in HARDCODED_COLOR_PATTERNS:
            if pat.search(text):
                errors.append(f"{p}: hardcoded color ({label}) forbidden outside tokens.css")


def check_tauri_conf(root: Path, errors: list[str]) -> None:
    conf_path = root / "src-tauri" / "tauri.conf.json"
    if not conf_path.exists():
        errors.append("src-tauri/tauri.conf.json is missing")
        return
    conf = json.loads(conf_path.read_text(encoding="utf-8"))
    csp = conf.get("app", {}).get("security", {}).get("csp", "")
    if not isinstance(csp, str):
        errors.append("tauri.conf.json app.security.csp must be a string")
        return
    directives = [d.strip() for d in csp.split(";") if d.strip()]
    for req in REQUIRED_CSP_DIRECTIVES:
        if req not in directives:
            errors.append(f"tauri.conf.json CSP missing required directive: {req}")

    resources = conf.get("bundle", {}).get("resources")
    if resources is not None:
        serialized = json.dumps(resources)
        if "fixtures" in serialized:
            errors.append("tauri.conf.json bundle.resources must not include fixtures/")


def run_all_checks(root: Path, *, verify_cargo_tree: bool = True) -> list[str]:
    errors: list[str] = []
    check_cargo_lock(root, errors, verify_cargo_tree=verify_cargo_tree)
    check_cargo_tomls(root, errors)
    check_rust_sources(root, errors)
    check_web(root, errors)
    check_tauri_conf(root, errors)
    return errors


def make_clean_fixture(base: Path) -> None:
    (base / "crates" / "abacus-core" / "src").mkdir(parents=True)
    (base / "crates" / "abacus-data" / "src").mkdir(parents=True)
    (base / "src-tauri" / "src").mkdir(parents=True)
    (base / "web" / "src" / "theme").mkdir(parents=True)

    (base / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["crates/abacus-core", "crates/abacus-data", "src-tauri"]\nresolver = "2"\n\n'
        '[profile.release]\nopt-level = "z"\nlto = "fat"\ncodegen-units = 1\npanic = "abort"\nstrip = "symbols"\n',
        encoding="utf-8",
    )
    (base / "Cargo.lock").write_text(
        'version = 4\n\n[[package]]\nname = "abacus-core"\nversion = "0.1.0"\n',
        encoding="utf-8",
    )
    (base / "crates" / "abacus-core" / "Cargo.toml").write_text(
        '[package]\nname = "abacus-core"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nserde = "1"\n',
        encoding="utf-8",
    )
    (base / "crates" / "abacus-core" / "src" / "lib.rs").write_text(
        "pub fn add(a: i64, b: i64) -> i64 { let pair = (a, b); let _ = (0..10).count(); let _ = 0x1e; let _ = 1_i64.abs(); pair.0 + pair.1 }\n",
        encoding="utf-8",
    )
    (base / "crates" / "abacus-data" / "src" / "lib.rs").write_text(
        "pub fn ok() -> i64 { 0 }\n",
        encoding="utf-8",
    )
    (base / "src-tauri" / "src" / "lib.rs").write_text(
        "pub fn run_ok() -> i64 { 0 }\n",
        encoding="utf-8",
    )
    (base / "web" / "package.json").write_text(
        json.dumps(
            {
                "dependencies": {"preact": "^10.25.0"},
                "devDependencies": {"vite": "^6.0.0", "typescript": "^5.7.0"},
            }
        ),
        encoding="utf-8",
    )
    (base / "web" / "index.html").write_text(
        "<!doctype html><html><head></head><body></body></html>\n", encoding="utf-8"
    )
    (base / "web" / "src" / "theme" / "tokens.css").write_text(
        ":root { --bg: #ffffff; }\n", encoding="utf-8"
    )
    (base / "web" / "src" / "styles.css").write_text(
        "body { background: var(--bg); }\n", encoding="utf-8"
    )
    (base / "src-tauri" / "tauri.conf.json").write_text(
        json.dumps(
            {
                "app": {
                    "security": {
                        "csp": "; ".join(REQUIRED_CSP_DIRECTIVES),
                    }
                },
                "bundle": {},
            }
        ),
        encoding="utf-8",
    )


def run_self_test() -> int:
    cases = [
        (
            "network_crate_in_lock",
            lambda r: (r / "Cargo.lock").write_text(
                'version = 4\n\n[[package]]\nname = "reqwest"\nversion = "0.12.0"\n',
                encoding="utf-8",
            ),
            "forbidden crate: reqwest",
        ),
        (
            "workspace_dep_on_reqwest",
            lambda r: (r / "Cargo.lock").write_text(
                'version = 4\n\n'
                '[[package]]\nname = "abacus-data"\nversion = "0.1.0"\ndependencies = ["reqwest"]\n\n'
                '[[package]]\nname = "reqwest"\nversion = "0.13.5"\n',
                encoding="utf-8",
            ),
            "forbidden crate: reqwest",
        ),
        (
            "workspace_dep_on_socket2",
            lambda r: (r / "Cargo.lock").write_text(
                'version = 4\n\n'
                '[[package]]\nname = "abacus-data"\nversion = "0.1.0"\ndependencies = ["socket2"]\n\n'
                '[[package]]\nname = "socket2"\nversion = "0.6.7"\n',
                encoding="utf-8",
            ),
            "forbidden crate: socket2",
        ),
        (
            "core_illegal_dep",
            lambda r: (r / "crates" / "abacus-core" / "Cargo.toml").write_text(
                '[package]\nname = "abacus-core"\n[dependencies]\nrusqlite = "0.32"\n',
                encoding="utf-8",
            ),
            "abacus-core has forbidden dependency: rusqlite",
        ),
        (
            "core_std_fs",
            lambda r: (r / "crates" / "abacus-core" / "src" / "lib.rs").write_text(
                "pub fn bad() { let _ = std::fs::read(\"x\"); }\n",
                encoding="utf-8",
            ),
            "abacus-core must not reference std::fs",
        ),
        (
            "float_in_core",
            lambda r: (r / "crates" / "abacus-core" / "src" / "lib.rs").write_text(
                "pub fn bad() -> f64 { 1.0 }\n",
                encoding="utf-8",
            ),
            "floating-point type or literal forbidden in abacus-core",
        ),
        (
            "inferred_float_literal_in_core",
            lambda r: (r / "crates" / "abacus-core" / "src" / "lib.rs").write_text(
                "pub fn bad() { let _x = 1.5; }\n",
                encoding="utf-8",
            ),
            "floating-point type or literal forbidden in abacus-core",
        ),
        (
            "float_in_data",
            lambda r: (r / "crates" / "abacus-data" / "src" / "lib.rs").write_text(
                "pub fn bad() -> f32 { 1.0 }\n",
                encoding="utf-8",
            ),
            "floating-point type or literal forbidden in abacus-data",
        ),
        (
            "float_in_src_tauri",
            lambda r: (r / "src-tauri" / "src" / "lib.rs").write_text(
                "pub fn bad() { let _x = 2.0e3; }\n",
                encoding="utf-8",
            ),
            "floating-point type or literal forbidden in src-tauri",
        ),
        (
            "core_grouped_std_fs",
            lambda r: (r / "crates" / "abacus-core" / "src" / "lib.rs").write_text(
                "use std::{collections::HashMap, fs};\npub fn bad() { let _ = (HashMap::<i64, i64>::new(), fs::read(\"x\")); }\n",
                encoding="utf-8",
            ),
            "abacus-core must not import std::fs",
        ),
        (
            "core_grouped_std_net",
            lambda r: (r / "crates" / "abacus-core" / "src" / "lib.rs").write_text(
                "use std::{net::TcpStream};\npub fn bad() { let _ = TcpStream::connect(\"x\"); }\n",
                encoding="utf-8",
            ),
            "abacus-core must not import std::net",
        ),
        (
            "forbidden_web_dep",
            lambda r: (r / "web" / "package.json").write_text(
                json.dumps({"dependencies": {"preact": "^10.25.0", "react": "^19.0.0"}}),
                encoding="utf-8",
            ),
            "dependencies must be exactly",
        ),
        (
            "web_fetch_call",
            lambda r: (r / "web" / "src" / "app.ts").write_text(
                "export const go = () => fetch('/api');\n",
                encoding="utf-8",
            ),
            "forbidden network/external reference 'fetch('",
        ),
        (
            "web_external_url",
            lambda r: (r / "web" / "index.html").write_text(
                '<link href="https://example.com/font.css">\n',
                encoding="utf-8",
            ),
            "forbidden network/external reference 'https://'",
        ),
        (
            "web_hardcoded_color",
            lambda r: (r / "web" / "src" / "styles.css").write_text(
                "body { color: #ff0000; }\n",
                encoding="utf-8",
            ),
            "hardcoded color",
        ),
        (
            "weak_csp",
            lambda r: (r / "src-tauri" / "tauri.conf.json").write_text(
                json.dumps({"app": {"security": {"csp": "default-src 'self'"}}, "bundle": {}}),
                encoding="utf-8",
            ),
            "CSP missing required directive",
        ),
        (
            "fixtures_bundled",
            lambda r: (r / "src-tauri" / "tauri.conf.json").write_text(
                json.dumps(
                    {
                        "app": {"security": {"csp": "; ".join(REQUIRED_CSP_DIRECTIVES)}},
                        "bundle": {"resources": ["../fixtures/p0-fixture.json"]},
                    }
                ),
                encoding="utf-8",
            ),
            "must not include fixtures/",
        ),
        (
            "bad_release_profile",
            lambda r: (r / "Cargo.toml").write_text(
                '[profile.release]\nopt-level = "3"\n',
                encoding="utf-8",
            ),
            "must be 'z'",
        ),
        (
            "tokio_full_feature",
            lambda r: (r / "crates" / "abacus-data" / "Cargo.toml").write_text(
                '[dependencies]\ntokio = { version = "1", features = ["full"] }\n',
                encoding="utf-8",
            ),
            "tokio must not enable 'full' feature",
        ),
    ]

    with tempfile.TemporaryDirectory() as tmp:
        clean = Path(tmp) / "clean"
        make_clean_fixture(clean)
        clean_errors = run_all_checks(clean, verify_cargo_tree=False)
        if clean_errors:
            print(f"SELF-TEST FAIL: clean fixture failed with {clean_errors}", file=sys.stderr)
            return 1
        for name, mutate, expected in cases:
            case_dir = Path(tmp) / name
            make_clean_fixture(case_dir)
            mutate(case_dir)
            errs = run_all_checks(case_dir, verify_cargo_tree=False)
            if not any(expected in e for e in errs):
                print(
                    f"SELF-TEST FAIL: case '{name}' expected '{expected}', got {errs}",
                    file=sys.stderr,
                )
                return 1
        # S02: repository placed under an ancestor directory literally named "target"
        nested_root = Path(tmp) / "target" / "repo"
        make_clean_fixture(nested_root)
        (nested_root / "crates" / "abacus-data" / "Cargo.toml").write_text(
            '[dependencies]\ntokio = { version = "1", features = ["full"] }\n',
            encoding="utf-8",
        )
        nested_errs = run_all_checks(nested_root, verify_cargo_tree=False)
        if not any("tokio must not enable 'full' feature" in e for e in nested_errs):
            print(
                f"SELF-TEST FAIL: case 'ancestor_named_target' failed, got {nested_errs}",
                file=sys.stderr,
            )
            return 1

        # X4: resolve_cargo_command discovers CARGO_HOME/bin and reports clear guidance when missing
        fake_cargo_home = Path(tmp) / "fake_cargo_home"
        fake_bin = fake_cargo_home / "bin"
        fake_bin.mkdir(parents=True)
        fake_cargo_name = "cargo.exe" if os.name == "nt" else "cargo"
        fake_cargo = fake_bin / fake_cargo_name
        fake_cargo.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        if os.name != "nt":
            fake_cargo.chmod(0o755)
        resolved_bin, resolved_env = resolve_cargo_command(
            base_env={"PATH": "", "CARGO_HOME": str(fake_cargo_home)},
            default_cargo_bin=Path(tmp) / "nonexistent_default_bin",
        )
        if Path(resolved_bin).resolve() != fake_cargo.resolve():
            print(
                f"SELF-TEST FAIL: expected resolved cargo {fake_cargo}, got {resolved_bin}",
                file=sys.stderr,
            )
            return 1
        if str(fake_bin) not in resolved_env.get("PATH", "").split(os.pathsep):
            print(
                f"SELF-TEST FAIL: expected {fake_bin} prepended to PATH, got {resolved_env.get('PATH')!r}",
                file=sys.stderr,
            )
            return 1

        try:
            resolve_cargo_command(
                base_env={"PATH": ""},
                default_cargo_bin=Path(tmp) / "nonexistent_default_bin",
            )
        except FileNotFoundError as exc:
            msg = str(exc)
            for token in ("PATH", "CARGO_HOME", "RUSTUP_HOME"):
                if token not in msg:
                    print(
                        f"SELF-TEST FAIL: missing {token!r} in FileNotFoundError message: {msg!r}",
                        file=sys.stderr,
                    )
                    return 1
        else:
            print("SELF-TEST FAIL: expected FileNotFoundError when cargo is missing", file=sys.stderr)
            return 1
    print(f"SELF-TEST PASS: clean fixture + {len(cases) + 3} negative/env cases intercepted.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    errors = run_all_checks(args.root)
    if errors:
        print("INVARIANTS FAILED:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print("INVARIANTS PASS: zero-network, zero-float, core isolation, web allowlist, CSP, release profile verified.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
