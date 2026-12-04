#!/usr/bin/env python3
"""Collect reproducible #298 Windows advanced-object acceptance evidence.

This wrapper does not implement product behavior and never fabricates XMind
readback. It runs the native GPUI interaction tests, then the existing Windows
PrintWindow capture workflow for the advanced-object fixture and writes one
machine-readable JSON summary with command status, screenshot hashes, fixture
hash, and the exact output locations.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def portable_path(root: Path, path: Path) -> str:
    """Return a stable path even when evidence lives outside the worktree."""
    resolved = path.resolve()
    try:
        return resolved.relative_to(root.resolve()).as_posix()
    except ValueError:
        return resolved.as_posix()


def acceptance_environment(root: Path) -> dict[str, str]:
    """Build the test profile required by the Windows GPUI harness."""
    env = os.environ.copy()
    env["TEMP"] = str(root / "target" / "tmp")
    env["TMP"] = env["TEMP"]
    env["CARGO_PROFILE_TEST_DEBUG"] = "0"
    env["CARGO_PROFILE_TEST_OPT_LEVEL"] = "0"
    env["CARGO_INCREMENTAL"] = "0"
    env["RUST_MIN_STACK"] = "134217728"
    return env


def run_step(name: str, command: list[str], cwd: Path, env: dict[str, str]) -> dict[str, Any]:
    started = time.time()
    completed = subprocess.run(
        command,
        cwd=cwd,
        env=env,
        text=True,
        encoding="utf-8",
        errors="replace",
        capture_output=True,
        check=False,
    )
    elapsed_ms = round((time.time() - started) * 1000)
    return {
        "name": name,
        "status": "passed" if completed.returncode == 0 else "failed",
        "command": command,
        "exit_code": completed.returncode,
        "elapsed_ms": elapsed_ms,
        "stdout_tail": completed.stdout[-12000:],
        "stderr_tail": completed.stderr[-12000:],
    }


def file_evidence(root: Path, paths: list[Path]) -> list[dict[str, Any]]:
    result: list[dict[str, Any]] = []
    for path in sorted(set(paths)):
        if not path.is_file():
            continue
        result.append(
            {
                "path": portable_path(root, path),
                "sha256": sha256_file(path),
                "bytes": path.stat().st_size,
            }
        )
    return result


def advanced_test_command() -> list[str]:
    """Run the dedicated advanced-object suites instead of the monolithic GPUI harness."""
    return [
        "cargo",
        "test",
        "--locked",
        "--offline",
        "--test",
        "mindmap_advanced_objects",
        "--test",
        "mindmap_advanced_objects_ui",
        "--",
        "--test-threads=1",
    ]


def parse_args() -> argparse.Namespace:
    default_root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo-root", type=Path, default=default_root)
    parser.add_argument(
        "--kite-exe",
        type=Path,
        default=default_root / "target" / "release" / "kite-explorer.exe",
    )
    parser.add_argument(
        "--advanced-fixture",
        type=Path,
        default=default_root
        / "tests"
        / "fixtures"
        / "mindmap"
        / "acceptance"
        / "kite-mindmap-advanced-objects.xmind",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=default_root / "target" / "acceptance" / "issue-298-windows",
    )
    parser.add_argument(
        "--skip-rust-tests",
        "--skip-gpui-tests",
        dest="skip_rust_tests",
        action="store_true",
        help="Skip the independent advanced-object Rust integration suites.",
    )
    parser.add_argument("--skip-screenshots", action="store_true")
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    root = args.repo_root.resolve()
    kite_exe = args.kite_exe.resolve()
    fixture = args.advanced_fixture.resolve()
    output = args.output_dir.resolve()
    shots = output / "screenshots"
    output.mkdir(parents=True, exist_ok=True)
    shots.mkdir(parents=True, exist_ok=True)

    env = acceptance_environment(root)
    Path(env["TEMP"]).mkdir(parents=True, exist_ok=True)

    steps: list[dict[str, Any]] = []
    if not args.skip_rust_tests:
        steps.append(
            run_step(
                "windows-advanced-object-integration-tests",
                advanced_test_command(),
                root,
                env,
            )
        )

    if not args.skip_screenshots:
        if os.name != "nt":
            steps.append(
                {
                    "name": "windows-native-screenshots",
                    "status": "failed",
                    "command": [],
                    "exit_code": None,
                    "elapsed_ms": 0,
                    "stdout_tail": "",
                    "stderr_tail": "native Windows is required",
                }
            )
        else:
            steps.append(
                run_step(
                    "windows-native-screenshots",
                    [
                        sys.executable,
                        str(root / "scripts" / "acceptance" / "mindmap_screenshots.py"),
                        "--repo-root",
                        str(root),
                        "--kite-exe",
                        str(kite_exe),
                        "--output-dir",
                        str(shots),
                        "--advanced-fixture",
                        str(fixture),
                        "--skip-xmind",
                        "--capture-mode",
                        "diagnostic",
                    ],
                    root,
                    env,
                )
            )

    manifest = shots / "manifest.json"
    screenshot_files = list(shots.glob("*.png"))
    failed = [step for step in steps if step["status"] != "passed"]
    report = {
        "schema_version": 1,
        "kind": "mindmap-advanced-objects-windows-evidence",
        "issue": 298,
        "status": "failed" if failed else "passed",
        "platform": "windows",
        "physical_release_claim": False,
        "note": (
            "GPUI interaction and native Windows PrintWindow evidence only. "
            "Passing this wrapper does not replace XMind 27.01 file/visual readback "
            "or the physical release gate."
        ),
        "git": {
            "commit": subprocess.run(
                ["git", "rev-parse", "HEAD"],
                cwd=root,
                text=True,
                capture_output=True,
                check=False,
            ).stdout.strip(),
            "branch": subprocess.run(
                ["git", "rev-parse", "--abbrev-ref", "HEAD"],
                cwd=root,
                text=True,
                capture_output=True,
                check=False,
            ).stdout.strip(),
        },
        "inputs": file_evidence(root, [fixture, kite_exe]),
        "steps": steps,
        "screenshots": {
            "directory": portable_path(root, shots),
            "manifest": (
                portable_path(root, manifest) if manifest.is_file() else None
            ),
            "files": file_evidence(root, screenshot_files),
        },
        "xmind_readback": {
            "status": "not_run",
            "reason": "Requires manual XMind 27.01.05089 physical GUI verification.",
        },
    }
    evidence_path = output / "advanced-object-evidence.json"
    evidence_path.write_text(
        json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    print(evidence_path)
    return 0 if not failed else 1


if __name__ == "__main__":
    raise SystemExit(main())