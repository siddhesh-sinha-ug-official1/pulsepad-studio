#!/usr/bin/env python3
"""Deterministic repository hygiene, PII/secret leak, and SPDX license policy gate.

Uses Python 3.11+ standard library only (zero third-party pip packages).
Safe to run both locally and on GitHub Actions windows-latest runners.
"""

from __future__ import annotations

import json
import pathlib
import re
import subprocess
import sys
import tomllib

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent

# Generic placeholder usernames allowed in documentation examples
ALLOWED_PATH_USERS = {
    "you",
    "yourname",
    "username",
    "user",
    "alex",
    "runneradmin",
}

# Explicitly approved public maintainer contact email(s)
ALLOWED_PUBLIC_EMAILS = {
    "siddhesh.sinha.ug.official1@gmail.com",
}

# RFC-safe locally-administered or example MAC addresses allowed in docs/tests
ALLOWED_MAC_PREFIXES = (
    "02:00:00:",
    "00:00:00:",
    "aa:bb:cc:dd:ee:ff",
    "xx:xx:xx:xx:xx:xx",
)

# Forbidden tracked or unstaged repo paths
FORBIDDEN_PATH_PATTERNS = [
    re.compile(r"(^|/)\.idea(/|$)", re.I),
    re.compile(r"\.iml$", re.I),
    re.compile(r"(^|/)\.gem" + r"ini(/|$)", re.I),
    re.compile(r"(^|/)\.DS_Store$", re.I),
    re.compile(r"\.pdb$", re.I),
    re.compile(r"(^|/)native/target(/|$)", re.I),
    re.compile(r"(^|/)build(/|$)", re.I),
    re.compile(r"(^|/)\.env(\.|$)", re.I),
]

BINARY_SUFFIXES = {
    ".png",
    ".jpg",
    ".jpeg",
    ".ico",
    ".otf",
    ".ttf",
    ".woff",
    ".woff2",
    ".dll",
    ".exe",
    ".lib",
    ".zip",
    ".pdf",
}

# Construct secret regex patterns via concatenation to avoid self-matching
SECRET_PATTERNS = [
    ("github_token", re.compile(r"\b(?:gh" + r"[pousr]_[A-Za-z0-9]{20,}|github_" + r"pat_[A-Za-z0-9_]{20,})")),
    ("aws_key", re.compile(r"\bAK" + r"IA[0-9A-Z]{16}\b")),
    ("private_key", re.compile(r"-----BEGIN [A-Z0-9 ]*PRI" + r"VATE KEY-----")),
]

WIN_USER_PATH_RE = re.compile(r"[A-Za-z]:[/\\]{1,2}Users[/\\]{1,2}([^/\\\s\"'`<>|]+)", re.I)
UNIX_USER_PATH_RE = re.compile(r"(?:^|[\s\"'`(])/(?:Users|home)/([^/\s\"'`)<>]+)")
EMAIL_RE = re.compile(r"\b[A-Za-z0-9_.+-]+@([A-Za-z0-9-]+\.[A-Za-z0-9-.]+)\b")
MAC_RE = re.compile(r"\b([0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5})\b")
AGENT_LEAK_RE = re.compile(r"\.gem" + r"ini[/\\]|anti" + r"gravity[/\\]brain", re.I)
DRIFT_RE = re.compile(r"\bABI\s*v[123]\b|\babi_v[123]\b", re.I)


def run_cmd(cmd: list[str], cwd: pathlib.Path | None = None) -> str:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"Command failed ({proc.returncode}): {' '.join(cmd)}\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return proc.stdout


def list_repo_files() -> list[str]:
    out = run_cmd(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=REPO_ROOT,
    )
    return sorted(set(p for p in out.split("\x00") if p))


def parse_spdx_tokens(expr: str) -> list[str]:
    token_re = re.compile(r"\s*(?:(\()|(\))|([A-Za-z0-9.+-]+))")
    tokens: list[str] = []
    pos = 0
    while pos < len(expr):
        if expr[pos:].strip() == "":
            break
        m = token_re.match(expr, pos)
        if not m:
            raise ValueError(f"Unexpected character {expr[pos]!r} in SPDX expression: {expr!r}")
        tokens.append(m.group(1) or m.group(2) or m.group(3))
        pos = m.end()
    return tokens


def eval_spdx_expr(expr: str, allowed: set[str]) -> bool:
    """Recursive-descent SPDX expression evaluator supporting OR, AND, and parentheses."""
    tokens = parse_spdx_tokens(expr)
    pos = 0

    def parse_or() -> bool:
        nonlocal pos
        val = parse_and()
        while pos < len(tokens) and tokens[pos] == "OR":
            pos += 1
            rhs = parse_and()
            val = val or rhs
        return val

    def parse_and() -> bool:
        nonlocal pos
        val = parse_atom()
        while pos < len(tokens) and tokens[pos] == "AND":
            pos += 1
            rhs = parse_atom()
            val = val and rhs
        return val

    def parse_atom() -> bool:
        nonlocal pos
        if pos >= len(tokens):
            raise ValueError(f"Unexpected end of SPDX expression: {expr!r}")
        tok = tokens[pos]
        if tok == "(":
            pos += 1
            val = parse_or()
            if pos >= len(tokens) or tokens[pos] != ")":
                raise ValueError(f"Missing ')' in SPDX expression: {expr!r}")
            pos += 1
            return val
        if tok in ("AND", "OR", "WITH"):
            raise ValueError(f"Unexpected operator {tok!r} in SPDX expression: {expr!r}")
        pos += 1
        return tok in allowed

    result = parse_or()
    if pos != len(tokens):
        raise ValueError(f"Unexpected trailing token {tokens[pos]!r} in SPDX expression: {expr!r}")
    return result


def check_paths_and_content(files: list[str], errors: list[str]) -> None:
    for rel in files:
        norm = rel.replace("\\", "/")
        for rx in FORBIDDEN_PATH_PATTERNS:
            if rx.search(norm):
                errors.append(f"[PATH] Forbidden tracked/unstaged file: {norm}")

        p = REPO_ROOT / norm
        if not p.is_file() or p.suffix.lower() in BINARY_SUFFIXES:
            continue

        raw = p.read_bytes()
        if b"\x00" in raw[:4096]:
            continue
        text = raw.decode("utf-8", errors="ignore")

        for m in WIN_USER_PATH_RE.finditer(text):
            user = m.group(1).strip().lower()
            if user not in ALLOWED_PATH_USERS:
                ln = text.count("\n", 0, m.start()) + 1
                errors.append(f"[PII_PATH] {norm}:{ln} exposes Windows user path segment ({m.group(0)})")

        for m in UNIX_USER_PATH_RE.finditer(text):
            user = m.group(1).strip().lower()
            if user not in ALLOWED_PATH_USERS:
                ln = text.count("\n", 0, m.start()) + 1
                errors.append(f"[PII_PATH] {norm}:{ln} exposes Unix user path segment ({m.group(0).strip()})")

        for m in AGENT_LEAK_RE.finditer(text):
            ln = text.count("\n", 0, m.start()) + 1
            errors.append(f"[AGENT_LEAK] {norm}:{ln} references local agent directory")

        for kind, rx in SECRET_PATTERNS:
            for m in rx.finditer(text):
                ln = text.count("\n", 0, m.start()) + 1
                errors.append(f"[SECRET:{kind}] {norm}:{ln} matched potential secret pattern")

        for m in EMAIL_RE.finditer(text):
            full_email = m.group(0).lower()
            domain = m.group(1).lower()
            if full_email not in ALLOWED_PUBLIC_EMAILS and domain not in (
                "users.noreply.github.com",
                "example.com",
                "example.org",
                "fsf.org",
            ):
                ln = text.count("\n", 0, m.start()) + 1
                errors.append(f"[PII_EMAIL] {norm}:{ln} contains email address ({m.group(0)})")

        for m in MAC_RE.finditer(text):
            mac = m.group(1).lower()
            if not any(mac.startswith(pref) for pref in ALLOWED_MAC_PREFIXES):
                ln = text.count("\n", 0, m.start()) + 1
                errors.append(f"[PII_MAC] {norm}:{ln} contains non-placeholder MAC ({m.group(1)})")

        if norm.startswith(("native/", "lib/", ".github/", "docs/")) or norm == "README.md":
            for m in DRIFT_RE.finditer(text):
                ln = text.count("\n", 0, m.start()) + 1
                errors.append(f"[DRIFT] {norm}:{ln} contains stale ABI reference ({m.group(0)})")


def check_rust_licenses_and_notices(notices_text: str, errors: list[str]) -> tuple[int, int]:
    deny_path = REPO_ROOT / "native" / "deny.toml"
    deny_cfg = tomllib.loads(deny_path.read_text(encoding="utf-8"))
    allowed_spdx = set(deny_cfg["licenses"]["allow"])
    banned_names = {entry["name"] for entry in deny_cfg.get("bans", {}).get("deny", [])}

    meta_raw = run_cmd(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", "native/Cargo.toml"],
        cwd=REPO_ROOT,
    )
    meta = json.loads(meta_raw)
    workspace_ids = set(meta["workspace_members"])

    ext_count = 0
    ws_count = 0
    expected_root_license = (REPO_ROOT / "LICENSE").resolve()

    for pkg in meta["packages"]:
        name = pkg["name"]
        ver = pkg["version"]
        if pkg["id"] in workspace_ids or pkg.get("source") is None:
            ws_count += 1
            if pkg.get("publish") != []:
                errors.append(f"[RUST_WS] Workspace crate {name} must have publish = false (got {pkg.get('publish')!r})")
            if pkg.get("license") is not None:
                errors.append(
                    f"[RUST_WS] Workspace crate {name} should use workspace license-file pointing to root LICENSE (got license={pkg.get('license')!r})"
                )
            lic_file = pkg.get("license_file")
            if not lic_file:
                errors.append(f"[RUST_WS] Workspace crate {name} missing license-file pointing to root LICENSE")
            else:
                manifest_dir = pathlib.Path(pkg["manifest_path"]).parent
                resolved = (manifest_dir / lic_file).resolve()
                if resolved != expected_root_license:
                    errors.append(f"[RUST_WS] Workspace crate {name} license_file resolves to {resolved}, expected {expected_root_license}")
            continue

        ext_count += 1
        if name in banned_names:
            errors.append(f"[RUST_BAN] Banned crate present in dependency graph: {name} {ver}")

        spdx = pkg.get("license")
        if not spdx:
            errors.append(f"[RUST_SPDX] External crate {name} {ver} has no SPDX license expression")
        else:
            try:
                if not eval_spdx_expr(spdx, allowed_spdx):
                    errors.append(f"[RUST_SPDX] External crate {name} {ver} license {spdx!r} fails allowlist {sorted(allowed_spdx)}")
            except ValueError as exc:
                errors.append(f"[RUST_SPDX] Failed to parse SPDX for {name} {ver}: {exc}")

        row_re = re.compile(rf"\|\s*`{re.escape(name)}`\s*\|\s*[^|]*`{re.escape(ver)}`")
        if not row_re.search(notices_text):
            errors.append(f"[NOTICES] Missing Rust crate entry in THIRD_PARTY_NOTICES.md: {name} {ver}")

    return ws_count, ext_count


def check_dart_notices(notices_text: str, errors: list[str]) -> int:
    lock_path = REPO_ROOT / "pubspec.lock"
    lock_text = lock_path.read_text(encoding="utf-8")
    pkgs = re.findall(
        r'^  ([a-z0-9_]+):\s*\n(?:    [^\n]+\n)*?    version: "([^"]+)"',
        lock_text,
        re.M,
    )
    if not pkgs:
        errors.append("[DART] Could not parse any packages from pubspec.lock")
        return 0

    for name, ver in pkgs:
        if ver == "0.0.0":
            row_re = re.compile(rf"\|\s*`{re.escape(name)}`\s*\|")
        else:
            row_re = re.compile(rf"\|\s*`{re.escape(name)}`\s*\|\s*`{re.escape(ver)}`")
        if not row_re.search(notices_text):
            errors.append(f"[NOTICES] Missing Dart package entry in THIRD_PARTY_NOTICES.md: {name} {ver}")

    if "MaterialIcons" not in notices_text:
        errors.append("[NOTICES] Missing Material Design Icons font attribution in THIRD_PARTY_NOTICES.md")
    return len(pkgs)


def check_top_level_license_parity(notices_text: str, errors: list[str]) -> None:
    lic_path = REPO_ROOT / "LICENSE"
    if not lic_path.is_file():
        errors.append("[LICENSE] Root LICENSE file missing")
        return
    lic_text = lic_path.read_text(encoding="utf-8")
    if "GNU AFFERO GENERAL PUBLIC LICENSE" not in lic_text:
        errors.append("[LICENSE] Root LICENSE missing expected GNU AFFERO GENERAL PUBLIC LICENSE header")
    if "Version 3, 19 November 2007" not in lic_text:
        errors.append("[LICENSE] Root LICENSE missing expected Version 3, 19 November 2007 line")

    notice_path = REPO_ROOT / "NOTICE"
    if not notice_path.is_file():
        errors.append("[NOTICE] Root NOTICE file missing")
    else:
        notice_text = notice_path.read_text(encoding="utf-8")
        for req in ("AGPL-3.0", "Commercial License", "Siddhesh Sinha", "siddhesh.sinha.ug.official1@gmail.com"):
            if req not in notice_text:
                errors.append(f"[NOTICE] Root NOTICE missing required clause/attribution: {req!r}")

    rc_text = (REPO_ROOT / "windows" / "runner" / "Runner.rc").read_text(encoding="utf-8")
    if "MIT License" in rc_text or "All rights reserved" in rc_text:
        errors.append("[LICENSE] windows/runner/Runner.rc contains stale license/copyright text")

    notices_head = "\n".join(notices_text.splitlines()[:8])
    if "MIT License" in notices_head or "NO LICENSE GRANTED" in notices_head:
        errors.append("[LICENSE] THIRD_PARTY_NOTICES.md intro contains stale top-level license text")

    for required_heading in ("### A. MIT License", "### B. BSD-3-Clause License", "### C. Apache License, Version 2.0", "### D. Unicode-3.0 License"):
        if required_heading not in notices_text:
            errors.append(f"[NOTICES] Missing verbatim third-party notice section: {required_heading}")

    normalized_notices = re.sub(r"\s+", " ", notices_text)
    for required_verbatim in (
        "PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES",
        "attribution notices contained within such NOTICE file",
        "obligations and/or rights consistent with this License",
        'THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS"',
    ):
        if required_verbatim not in normalized_notices:
            errors.append(f"[NOTICES] Missing mandatory verbatim license clause: {required_verbatim}")


def main() -> int:
    errors: list[str] = []
    files = list_repo_files()
    check_paths_and_content(files, errors)

    notices_path = REPO_ROOT / "THIRD_PARTY_NOTICES.md"
    if not notices_path.is_file():
        errors.append("[NOTICES] THIRD_PARTY_NOTICES.md missing")
        notices_text = ""
    else:
        notices_text = notices_path.read_text(encoding="utf-8")

    ws_count, ext_count = check_rust_licenses_and_notices(notices_text, errors)
    dart_count = check_dart_notices(notices_text, errors)
    check_top_level_license_parity(notices_text, errors)

    if errors:
        print(f"HYGIENE CHECK FAILED ({len(errors)} issue(s)):")
        for err in errors:
            print(f"  - {err}")
        return 1

    print(
        f"HYGIENE CHECK PASSED: {len(files)} files clean | "
        f"{ws_count} workspace crates (GNU AGPL-3.0 + Commercial Dual License, publish=false) | "
        f"{ext_count}/{ext_count} external Rust crates permissive & noticed | "
        f"{dart_count}/{dart_count} Dart packages noticed | 0 leaks"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
