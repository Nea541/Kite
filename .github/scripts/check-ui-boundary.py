#!/usr/bin/env python3
"""Guard the P4 UI capability boundary.

The checker is intentionally static and deterministic. It fingerprints direct
domain imports/calls in the native UI shells by file and symbol, then compares
the result with a committed baseline. Moving code or reformatting a line does
not invalidate the baseline; adding another direct dependency does.

Usage:
    python3 .github/scripts/check-ui-boundary.py
    python3 .github/scripts/check-ui-boundary.py --release-readiness --check-open-parity-prs
    python3 .github/scripts/check-ui-boundary.py --write-baseline
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASELINE_PATH = Path(__file__).with_name("ui-boundary-baseline.json")
EXCEPTIONS_PATH = Path(__file__).with_name("ui-boundary-exceptions.json")

WINDOWS_UI_GLOBS = (
    "src/main.rs",
    "src/actions.rs",
    "src/app.rs",
    "src/agent_panel.rs",
    "src/agent_window.rs",
    "src/control.rs",
    "src/explorer_integration.rs",
    "src/file_clipboard.rs",
    "src/shell_fs.rs",
    "src/table.rs",
    "src/tabs.rs",
    "src/*_window.rs",
    "src/context_menu/**/*.rs",
)

MACOS_UI_GLOB = "apps/macos/Sources/**/*.swift"

# Modules whose code is presentation-only or a compatibility re-export of the
# Core API. They remain visible in the audit, but are not direct domain debt.
UI_ONLY_OR_CORE_CLIENT_MODULES = {
    "agent_permission_ui",
    "control",
    "core_api",
    "markdown_diagram",
    "markdown_live",
    "mindmap_ui_model",
    "mindmap_ui_perf",
    "perf_trace",
}

# UniFFI object types that expose stateful domain services to Swift. Calls via
# KiteCore.method(...) are fingerprinted below as well; these object names catch
# direct runtime/store construction that bypasses the typed capability client.
SWIFT_DIRECT_OBJECT_TYPES = (
    "AgentProfileStore",
    "AgentRuntime",
    "ArchiveProgressMonitor",
    "FileOperationMonitor",
    "GitOperationMonitor",
    "GitService",
)

RUST_USE_RE = re.compile(
    r"\b(?:pub(?:\([^)]*\))?\s+)?use\s+((?:kite_core|crate)\s*::[^;]+);",
    re.DOTALL,
)
RUST_PATH_RE = re.compile(
    r"\b(?:kite_core|crate)\s*::\s*([A-Za-z_][A-Za-z0-9_]*)\s*::\s*([A-Za-z_][A-Za-z0-9_]*)"
)
# The generic capability envelope, legacy clone bridge, and typed high-volume
# directory listing are approved only inside the dedicated Swift capability
# facade. Other domain-shaped UniFFI methods remain fingerprinted outside it.
SWIFT_CAPABILITY_METHODS = {"invokeCapability", "gitClone", "listDirectoryOptions"}
SWIFT_CORE_CALL_RE = re.compile(r"\bcore\.([A-Za-z_][A-Za-z0-9_]*)\s*\(")
SWIFT_KITECORE_CALL_RE = re.compile(
    r"\bKiteCore\s*\(\s*\)\.([A-Za-z_][A-Za-z0-9_]*)\s*\("
)
IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")

RUST_IMPORT_KEYWORDS = {
    "as",
    "crate",
    "kite_core",
    "self",
    "super",
}


def rel(path: Path) -> str:
    return path.relative_to(ROOT).as_posix()


def fail(message: str) -> None:
    print(f"::error::{message}", file=sys.stderr)
    raise SystemExit(1)


def load_domain_modules() -> set[str]:
    lib = (ROOT / "src/lib.rs").read_text(encoding="utf-8")
    modules = set(re.findall(r"^\s*pub\s+mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;", lib, re.MULTILINE))
    domain = modules - UI_ONLY_OR_CORE_CLIENT_MODULES
    if "fs" not in domain or "git" not in domain:
        fail("could not derive Kite domain modules from src/lib.rs")
    return domain


def windows_ui_files() -> list[Path]:
    files: set[Path] = set()
    for pattern in WINDOWS_UI_GLOBS:
        files.update(path for path in ROOT.glob(pattern) if path.is_file())
    return sorted(files)


def macos_ui_files() -> list[Path]:
    return sorted(path for path in ROOT.glob(MACOS_UI_GLOB) if path.is_file())


def strip_rust_comments(text: str) -> str:
    """Remove comments while preserving line structure for use/import parsing."""
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.DOTALL)
    return re.sub(r"//[^\n]*", "", text)


def strip_swift_comments(text: str) -> str:
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.DOTALL)
    return re.sub(r"//[^\n]*", "", text)


def snake_to_camel(name: str) -> str:
    head, *tail = name.split("_")
    return head + "".join(part[:1].upper() + part[1:] for part in tail)


def uniffi_free_functions() -> set[str]:
    names: set[str] = set()
    files = (
        ROOT / "src/ffi.rs",
        ROOT / "src/context_menu_ffi.rs",
        ROOT / "src/mindmap_ffi.rs",
    )
    for path in files:
        if not path.exists():
            continue
        lines = path.read_text(encoding="utf-8").splitlines()
        pending_export = False
        for line in lines:
            stripped = line.strip()
            if stripped == "#[uniffi::export]":
                pending_export = True
                continue
            if pending_export and stripped.startswith("pub fn "):
                match = re.match(r"pub\s+fn\s+([A-Za-z_][A-Za-z0-9_]*)", stripped)
                if match:
                    names.add(snake_to_camel(match.group(1)))
                pending_export = False
            elif pending_export and stripped.startswith("#["):
                continue
            elif pending_export and stripped:
                pending_export = False
    return names


def add_windows_file(counts: Counter[str], path: Path, domain_modules: set[str]) -> None:
    raw = path.read_text(encoding="utf-8")
    text = strip_rust_comments(raw)
    file_key = rel(path)
    use_spans: list[tuple[int, int]] = []

    for match in RUST_USE_RE.finditer(text):
        use_spans.append(match.span())
        import_body = match.group(1)
        module_match = re.match(
            r"\s*(?:kite_core|crate)\s*::\s*([A-Za-z_][A-Za-z0-9_]*)", import_body
        )
        if module_match:
            module = module_match.group(1)
            if module not in domain_modules:
                continue
            tail = import_body[module_match.end():]
            imported = {
                ident
                for ident in IDENT_RE.findall(tail)
                if ident not in RUST_IMPORT_KEYWORDS and not ident.startswith("_")
            }
            if not imported:
                imported = {"*"}
            for ident in sorted(imported):
                counts[f"{file_key}\trust-import:{module}:{ident}"] += 1

    # `pub use kite_core::{archive, fs, ...};` in the Windows binary can make a
    # domain module look like a local UI module. Fingerprint those re-exports.
    for match in RUST_USE_RE.finditer(text):
        import_body = match.group(1)
        if not re.match(r"\s*kite_core\s*::\s*\{", import_body):
            continue
        for ident in IDENT_RE.findall(import_body):
            if ident in domain_modules:
                counts[f"{file_key}\trust-reexport:{ident}"] += 1

    code = text
    for start, end in reversed(use_spans):
        code = code[:start] + ("\n" * code[start:end].count("\n")) + code[end:]

    for match in RUST_PATH_RE.finditer(code):
        module, symbol = match.groups()
        if module in domain_modules:
            counts[f"{file_key}\trust-path:{module}:{symbol}"] += 1

    # Imported business calls are fingerprinted separately from presentation-only
    # type usage. This keeps UI rendering churn out of the baseline while still
    # rejecting a second call through an already-imported domain function.
    imported_by_module: dict[str, set[str]] = {}
    for match in RUST_USE_RE.finditer(text):
        import_body = match.group(1)
        module_match = re.match(
            r"\s*(?:kite_core|crate)\s*::\s*([A-Za-z_][A-Za-z0-9_]*)", import_body
        )
        if not module_match:
            continue
        module = module_match.group(1)
        if module not in domain_modules:
            continue
        imported = {
            ident
            for ident in IDENT_RE.findall(import_body[module_match.end():])
            if ident not in RUST_IMPORT_KEYWORDS and not ident.startswith("_")
        }
        imported_by_module.setdefault(module, set()).update(imported)
    for module, symbols in sorted(imported_by_module.items()):
        for symbol in sorted(symbols):
            escaped = re.escape(symbol)
            direct_calls = len(re.findall(rf"\b{escaped}\s*\(", code))
            if direct_calls:
                counts[f"{file_key}\trust-call:{module}:{symbol}"] += direct_calls
            for method in sorted(set(re.findall(rf"\b{escaped}\s*::\s*([A-Za-z_][A-Za-z0-9_]*)\s*\(", code))):
                count = len(
                    re.findall(
                        rf"\b{escaped}\s*::\s*{re.escape(method)}\s*\(",
                        code,
                    )
                )
                counts[f"{file_key}\trust-call:{module}:{symbol}::{method}"] += count


def add_macos_file(
    counts: Counter[str],
    path: Path,
    free_functions: set[str],
) -> None:
    text = strip_swift_comments(path.read_text(encoding="utf-8"))
    file_key = rel(path)
    for regex in (SWIFT_CORE_CALL_RE, SWIFT_KITECORE_CALL_RE):
        for match in regex.finditer(text):
            if (
                file_key == "apps/macos/Sources/KiteCapabilityClient.swift"
                and match.group(1) in SWIFT_CAPABILITY_METHODS
            ):
                continue
            counts[f"{file_key}\tswift-ffi-method:{match.group(1)}"] += 1
    for function in sorted(free_functions):
        count = len(re.findall(rf"(?<!\.)\b{re.escape(function)}\s*\(", text))
        if count:
            counts[f"{file_key}\tswift-ffi-function:{function}"] += count
    for type_name in SWIFT_DIRECT_OBJECT_TYPES:
        count = len(re.findall(rf"\b{re.escape(type_name)}\b", text))
        if count:
            counts[f"{file_key}\tswift-domain-object:{type_name}"] += count


def collect() -> tuple[Counter[str], dict[str, list[str]]]:
    domain_modules = load_domain_modules()
    free_functions = uniffi_free_functions()
    counts: Counter[str] = Counter()
    windows = windows_ui_files()
    macos = macos_ui_files()
    for path in windows:
        add_windows_file(counts, path, domain_modules)
    for path in macos:
        add_macos_file(counts, path, free_functions)
    scope = {
        "windows": [rel(path) for path in windows],
        "macos": [rel(path) for path in macos],
        "domain_modules": sorted(domain_modules),
    }
    return counts, scope


def baseline_to_counter(baseline: dict) -> Counter[str]:
    entries = baseline.get("entries")
    if not isinstance(entries, dict):
        fail("baseline is missing the entries object")
    return Counter({key: int(value) for key, value in entries.items()})


EXCEPTION_CATEGORIES = {"ui-only", "system-native", "business-debt"}


def load_exception_registry(path: Path) -> list[dict]:
    if not path.exists():
        fail(f"missing UI boundary exception registry: {path}")
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("schema_version") != 1:
        fail("UI boundary exception registry must use schema_version=1")
    categories = data.get("categories")
    if not isinstance(categories, dict) or set(categories) != EXCEPTION_CATEGORIES:
        fail("UI boundary exception registry must document exactly the supported categories")
    rules = data.get("rules")
    if not isinstance(rules, list) or not rules:
        fail("UI boundary exception registry must contain a non-empty rules array")

    seen_ids: set[str] = set()
    required = {
        "id",
        "platform",
        "files",
        "fingerprint_patterns",
        "category",
        "owner",
        "reason",
        "acceptance",
        "release_blocking",
        "issue",
    }
    for index, rule in enumerate(rules):
        if not isinstance(rule, dict):
            fail(f"exception rule #{index} must be an object")
        missing = required - set(rule)
        if missing:
            fail(f"exception rule #{index} is missing: {', '.join(sorted(missing))}")
        rule_id = rule["id"]
        if not isinstance(rule_id, str) or not rule_id.strip():
            fail(f"exception rule #{index} has an empty id")
        if rule_id in seen_ids:
            fail(f"duplicate exception rule id: {rule_id}")
        seen_ids.add(rule_id)
        if rule["platform"] not in {"windows", "macos"}:
            fail(f"{rule_id}: platform must be windows or macos")
        files = rule["files"]
        if not isinstance(files, list) or not files or not all(isinstance(value, str) and value for value in files):
            fail(f"{rule_id}: files must be a non-empty string array")
        for value in files:
            expected_platform = "macos" if value.startswith("apps/macos/") else "windows"
            if rule["platform"] != expected_platform:
                fail(f"{rule_id}: platform does not match file {value}")
            if not (ROOT / value).exists():
                fail(f"{rule_id}: exception file does not exist: {value}")
        patterns = rule["fingerprint_patterns"]
        if not isinstance(patterns, list) or not patterns:
            fail(f"{rule_id}: fingerprint_patterns must be a non-empty string array")
        for pattern in patterns:
            if not isinstance(pattern, str) or not pattern:
                fail(f"{rule_id}: empty fingerprint pattern")
            try:
                re.compile(pattern)
            except re.error as error:
                fail(f"{rule_id}: invalid fingerprint regex {pattern!r}: {error}")
        if rule["category"] not in EXCEPTION_CATEGORIES:
            fail(f"{rule_id}: unsupported category {rule['category']!r}")
        if not isinstance(rule["release_blocking"], bool):
            fail(f"{rule_id}: release_blocking must be boolean")
        if rule["category"] == "business-debt":
            if not rule["release_blocking"]:
                fail(f"{rule_id}: business-debt must be release_blocking=true")
            if not isinstance(rule["issue"], str) or not rule["issue"].startswith("https://github.com/wyz541/Kite/issues/"):
                fail(f"{rule_id}: business-debt needs an owning Kite issue URL")
        elif rule["release_blocking"]:
            fail(f"{rule_id}: {rule['category']} cannot be release_blocking")
        if rule["category"] != "business-debt" and rule["issue"] is not None:
            fail(f"{rule_id}: {rule['category']} must use issue=null")
        for field in ("owner", "reason", "acceptance"):
            if not isinstance(rule[field], str) or not rule[field].strip():
                fail(f"{rule_id}: {field} must be non-empty")
    return rules


def classify_baseline(baseline: Counter[str], rules: list[dict]) -> dict[str, dict]:
    matched = Counter()
    stats = defaultdict(lambda: {"keys": 0, "calls": 0})
    blockers = defaultdict(lambda: {"keys": 0, "calls": 0})
    for key, count in baseline.items():
        path, fingerprint = key.split("\t", 1)
        hits = [
            rule
            for rule in rules
            if path in rule["files"]
            and any(re.fullmatch(pattern, fingerprint) for pattern in rule["fingerprint_patterns"])
        ]
        if not hits:
            fail(f"unclassified UI boundary fingerprint: {path}: {fingerprint}")
        if len(hits) > 1:
            ids = ", ".join(rule["id"] for rule in hits)
            fail(f"UI boundary fingerprint matched multiple exception rules: {path}: {fingerprint} -> {ids}")
        rule = hits[0]
        matched[rule["id"]] += 1
        category = stats[rule["category"]]
        category["keys"] += 1
        category["calls"] += count
        if rule["release_blocking"]:
            blocker = blockers[(rule["owner"], rule["issue"])]
            blocker["keys"] += 1
            blocker["calls"] += count
    orphans = [rule["id"] for rule in rules if matched[rule["id"]] == 0]
    if orphans:
        fail("orphan UI boundary exception rules match no baseline entry: " + ", ".join(orphans))
    for category in EXCEPTION_CATEGORIES:
        stats[category]
    return {"stats": stats, "blockers": blockers}


def open_parity_prs(repo: str) -> list[dict]:
    try:
        result = subprocess.run(
            [
                "gh",
                "pr",
                "list",
                "--repo",
                repo,
                "--state",
                "open",
                "--label",
                "parity:required",
                "--json",
                "number,title,url",
            ],
            check=True,
            capture_output=True,
            text=True,
        )
    except FileNotFoundError:
        fail("gh is required for --check-open-parity-prs")
    except subprocess.CalledProcessError as error:
        fail(f"cannot query open parity:required PRs: {error.stderr.strip()}")
    return json.loads(result.stdout)


def print_exception_summary(result: dict) -> None:
    stats = result["stats"]
    print(
        "UI exception audit: "
        f"ui-only {stats['ui-only']['keys']} keys/{stats['ui-only']['calls']} calls, "
        f"system-native {stats['system-native']['keys']} keys/{stats['system-native']['calls']} calls, "
        f"business-debt {stats['business-debt']['keys']} keys/{stats['business-debt']['calls']} calls."
    )
    blockers = result["blockers"]
    if blockers:
        print(
            "Release readiness audit: BLOCKED by "
            f"{sum(value['keys'] for value in blockers.values())} business fingerprints "
            f"across {len(blockers)} owner/issue groups."
        )
        for (owner, issue), counts in sorted(blockers.items(), key=lambda item: (-item[1]["calls"], item[0])):
            print(f"  - {owner}: {counts['keys']} keys/{counts['calls']} calls -> {issue}")
    else:
        print("Release readiness audit: no release-blocking UI fingerprints.")


def write_baseline(counts: Counter[str], scope: dict[str, list[str]], baseline_path: Path) -> None:
    payload = {
        "schema_version": 1,
        "description": (
            "P4 UI boundary allowlist. Keys are <file>\\t<fingerprint>; counts are exact. "
            "Regenerate deliberately with --write-baseline after reviewing removals/additions."
        ),
        "baseline_revision": "079d472774349c7bbbad29210d2953404000fa5f",
        "scope": scope,
        "entries": dict(sorted(counts.items())),
    }
    baseline_path.write_text(
        json.dumps(payload, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--baseline",
        type=Path,
        default=BASELINE_PATH,
        help=f"baseline JSON path (default: {BASELINE_PATH})",
    )
    parser.add_argument(
        "--exceptions",
        type=Path,
        default=EXCEPTIONS_PATH,
        help=f"exception registry JSON path (default: {EXCEPTIONS_PATH})",
    )
    parser.add_argument(
        "--write-baseline",
        action="store_true",
        help="replace the committed allowlist with the current repository state",
    )
    parser.add_argument(
        "--release-readiness",
        action="store_true",
        help="fail when any release_blocking business debt remains",
    )
    parser.add_argument(
        "--check-open-parity-prs",
        action="store_true",
        help="with --release-readiness, fail when any open PR has parity:required",
    )
    parser.add_argument(
        "--repo",
        default=os.environ.get("GITHUB_REPOSITORY", "wyz541/Kite"),
        help="owner/repo used for --check-open-parity-prs",
    )
    args = parser.parse_args()

    if args.check_open_parity_prs and not args.release_readiness:
        parser.error("--check-open-parity-prs requires --release-readiness")

    actual, scope = collect()
    if args.write_baseline:
        if os.environ.get("CI"):
            fail("refusing to rewrite the UI boundary baseline in CI; update it locally after review")
        write_baseline(actual, scope, args.baseline)
        print(f"Wrote {len(actual)} UI boundary fingerprints to {args.baseline}.")
        return 0

    if not args.baseline.exists():
        fail(f"missing baseline: {args.baseline}")
    baseline_data = json.loads(args.baseline.read_text(encoding="utf-8"))
    expected = baseline_to_counter(baseline_data)

    added = actual - expected
    removed = expected - actual
    if added or removed:
        if added:
            print("New direct UI dependencies are not allowed:", file=sys.stderr)
            for key, count in sorted(added.items())[:50]:
                path, fingerprint = key.split("\t", 1)
                print(f"  + {path}: {fingerprint} (+{count})", file=sys.stderr)
            if len(added) > 50:
                print(f"  ... {len(added) - 50} more", file=sys.stderr)
        if removed:
            print(
                "Baseline entries became stale; remove them with --write-baseline:",
                file=sys.stderr,
            )
            for key, count in sorted(removed.items())[:50]:
                path, fingerprint = key.split("\t", 1)
                print(f"  - {path}: {fingerprint} (-{count})", file=sys.stderr)
            if len(removed) > 50:
                print(f"  ... {len(removed) - 50} more", file=sys.stderr)
        return 1

    rules = load_exception_registry(args.exceptions)
    exception_result = classify_baseline(expected, rules)

    protected = [
        "src/agent_panel.rs",
        "apps/macos/Sources/KiteAgentPanel.swift",
        "apps/macos/Sources/KiteCapabilityClient.swift",
    ]
    print(
        "UI capability boundary check passed: "
        f"{len(scope['windows'])} Windows UI files, "
        f"{len(scope['macos'])} macOS UI files, "
        f"{len(actual)} exact baseline fingerprints."
    )
    print(
        f"Exception registry check passed: {len(rules)} non-overlapping rules; "
        "every baseline fingerprint is classified and every rule is used."
    )
    print_exception_summary(exception_result)
    print("Protected pilot surfaces: " + ", ".join(protected))

    if args.release_readiness:
        blockers = exception_result["blockers"]
        failed = False
        if blockers:
            print("\nRelease readiness failed: release_blocking UI business debt remains.", file=sys.stderr)
            failed = True
        if args.check_open_parity_prs:
            prs = open_parity_prs(args.repo)
            if prs:
                print("\nRelease readiness failed: open parity:required PRs remain:", file=sys.stderr)
                for pr in prs:
                    print(f"  - #{pr['number']} {pr['title']} {pr['url']}", file=sys.stderr)
                failed = True
        if failed:
            return 1
        print("Release readiness check passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())