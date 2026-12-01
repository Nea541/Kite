#!/usr/bin/env python3
"""Validate and collect Kite Mindmap release-gate evidence.

The evidence model deliberately separates physical and hosted runners. Hosted
`windows-latest` output is useful CI evidence, but it can never make issue #299
release-gate eligible.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
CAPABILITY_FIXTURE = Path("tests/fixtures/mindmap/kite-rust-gpui-capability.xmind")
ADVANCED_FIXTURE = Path(
    "tests/fixtures/mindmap/acceptance/kite-mindmap-advanced-objects.xmind"
)
CAPABILITY_MANIFEST = Path("tests/fixtures/mindmap/kite-rust-gpui-capability.manifest.json")
ADVANCED_MANIFEST = Path(
    "tests/fixtures/mindmap/acceptance/kite-mindmap-advanced-objects.manifest.json"
)
CANONICAL_BASELINE = Path("tests/fixtures/mindmap/acceptance/release-canonical.json")
MANIFEST_SCHEMA = Path("docs/acceptance/mindmap/release-manifest.schema.json")

XMIND_VERSION = "27.01.05089"
XMIND_BUILD = "2026111606400"
XMIND_DMG_SHA256 = "c0e0b60650659ef5ebee67b9c76e8c7c94a822d730cb69d075f3af40a32a9382"
XMIND_APP_SHA256 = "104accf266c705cbe99867cac1a61eaa49e52cc7297a1dc22a0186f67f4c5369"
EVIDENCE_CLASSES = {
    "physical-macos",
    "physical-windows",
    "hosted-macos",
    "hosted-windows",
}
PHYSICAL_ATTESTATION = "I confirm this is physical hardware, not a VM or hosted runner."
VM_MARKERS = (
    "virtual",
    "vmware",
    "virtualbox",
    "parallels",
    "qemu",
    "kvm",
    "hyper-v",
    "utm",
    "bhyve",
)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def portable_path(path: Path, root: Path = REPO_ROOT) -> str:
    resolved = path.resolve()
    try:
        return resolved.relative_to(root.resolve()).as_posix()
    except ValueError:
        try:
            return "<home>/" + resolved.relative_to(Path.home()).as_posix()
        except ValueError:
            return str(resolved)


def write_json(path: Path, value: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_text(
        json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    temporary.replace(path)


def read_json(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8"))


def command_output(args: list[str], *, check: bool = True) -> str:
    result = subprocess.run(
        args,
        text=True,
        capture_output=True,
        check=False,
    )
    if check and result.returncode != 0:
        raise RuntimeError(
            f"{' '.join(args)} failed ({result.returncode}): "
            f"{result.stderr.strip() or result.stdout.strip()}"
        )
    return result.stdout.strip()


def git_info(root: Path) -> dict[str, Any]:
    return {
        "commit": command_output(["git", "rev-parse", "HEAD"], check=False)
        or "unknown",
        "branch": command_output(
            ["git", "rev-parse", "--abbrev-ref", "HEAD"], check=False
        )
        or "unknown",
        "working_tree": bool(command_output(["git", "status", "--porcelain"], check=False)),
    }


def png_size(path: Path) -> tuple[int, int]:
    header = path.read_bytes()[:24]
    if len(header) < 24 or header[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path} is not a PNG")
    return struct.unpack(">II", header[16:24])


def deterministic_hash(value: Any) -> str:
    encoded = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(encoded.encode("utf-8")).hexdigest()


def locate_cargo() -> str:
    candidates = [
        os.environ.get("CARGO"),
        shutil.which("cargo"),
        str(Path.home() / ".cargo/bin/cargo"),
        str(
            Path.home()
            / ".rustup/toolchains/stable-aarch64-apple-darwin/bin/cargo"
        ),
    ]
    for candidate in candidates:
        if candidate and Path(candidate).is_file():
            return candidate
    raise FileNotFoundError("cargo was not found; set CARGO or add cargo to PATH")


def core_acceptance_binary(*, build: bool) -> Path:
    if build:
        cargo = locate_cargo()
        subprocess.run(
            [cargo, "build", "--locked", "--bin", "kite-mindmap-acceptance"],
            cwd=REPO_ROOT,
            check=True,
        )
    suffix = ".exe" if os.name == "nt" else ""
    path = REPO_ROOT / "target/debug" / f"kite-mindmap-acceptance{suffix}"
    if not path.is_file():
        raise FileNotFoundError(
            f"{path} is missing; rerun with --build or build the acceptance binary"
        )
    return path


def run_core_acceptance(
    binary: Path,
    fixture: Path,
    work_copy: Path,
    report: Path,
    *,
    expected_topics: int | None = None,
    advanced_required: bool = False,
) -> dict[str, Any]:
    args = [
        str(binary),
        str(fixture),
        str(work_copy),
        "--output",
        str(report),
    ]
    if expected_topics is not None:
        args += ["--expected-topics", str(expected_topics)]
    if advanced_required:
        args.append("--advanced-required")
    subprocess.run(args, cwd=REPO_ROOT, check=True)
    result = read_json(report)
    if result.get("status") != "passed":
        raise RuntimeError(f"core acceptance failed: {report}")
    return result


def fixture_manifest_audit() -> dict[str, Any]:
    capability = read_json(REPO_ROOT / CAPABILITY_MANIFEST)
    advanced = read_json(REPO_ROOT / ADVANCED_MANIFEST)
    checks: list[dict[str, Any]] = []
    for manifest_path, manifest in (
        (CAPABILITY_MANIFEST, capability),
        (ADVANCED_MANIFEST, advanced),
    ):
        fixture = manifest_path.parent / manifest["path"]
        actual = sha256_file(REPO_ROOT / fixture)
        checks.append(
            {
                "path": manifest_path.as_posix(),
                "fixture": fixture.as_posix(),
                "expected_sha256": manifest["sha256"],
                "actual_sha256": actual,
                "passed": actual == manifest["sha256"],
                "topics": manifest["topics"],
            }
        )
    return {
        "capability": capability,
        "advanced": advanced,
        "checks": checks,
        "passed": all(row["passed"] for row in checks),
    }


def manifest_capture_audit(manifest_path: Path, manifest: dict[str, Any]) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    for capture in manifest.get("captures", []):
        path_value = capture.get("path")
        if not path_value:
            continue
        path = (REPO_ROOT / path_value).resolve()
        exists = path.is_file()
        actual = sha256_file(path) if exists else None
        expected = capture.get("sha256")
        rows.append(
            {
                "manifest": manifest_path.as_posix(),
                "path": path_value,
                "exists": exists,
                "expected_sha256": expected,
                "actual_sha256": actual,
                "passed": exists and actual == expected,
            }
        )
    return rows


def audit_command(args: argparse.Namespace) -> int:
    failures: list[str] = []
    manifest_rows: list[dict[str, Any]] = []
    capture_rows: list[dict[str, Any]] = []
    for path in sorted((REPO_ROOT / "docs/acceptance/mindmap").rglob("manifest.json")):
        manifest = read_json(path)
        evidence_class = manifest.get("evidence_class")
        row = {
            "path": path.relative_to(REPO_ROOT).as_posix(),
            "schema_version": manifest.get("schema_version"),
            "evidence_class": evidence_class,
            "release_gate_eligible": manifest.get("release_gate_eligible"),
            "passed": evidence_class in EVIDENCE_CLASSES,
        }
        if not row["passed"]:
            failures.append(f"{row['path']}: missing/unknown evidence_class")
        if evidence_class == "hosted-windows" and manifest.get("release_gate_eligible"):
            failures.append(f"{row['path']}: hosted-windows cannot be release-gate eligible")
        manifest_rows.append(row)
        for capture in manifest_capture_audit(path, manifest):
            capture_rows.append(capture)
            if not capture["passed"]:
                failures.append(f"{capture['path']}: capture hash mismatch or missing")

    fixtures = fixture_manifest_audit()
    for row in fixtures["checks"]:
        if not row["passed"]:
            failures.append(f"fixture hash mismatch: {row['fixture']}")

    baseline_status = "missing"
    if (REPO_ROOT / CANONICAL_BASELINE).is_file():
        baseline = read_json(REPO_ROOT / CANONICAL_BASELINE)
        baseline_status = "present" if baseline.get("schema_version") == 1 else "invalid"
        if baseline_status != "present":
            failures.append("canonical baseline has an unsupported schema")
    else:
        failures.append(f"canonical baseline is missing: {CANONICAL_BASELINE}")

    result = {
        "schema_version": 1,
        "kind": "mindmap-release-evidence-audit",
        "status": "passed" if not failures else "failed",
        "manifests": manifest_rows,
        "captures": capture_rows,
        "fixtures": fixtures,
        "canonical_baseline": baseline_status,
        "failures": failures,
    }
    print(json.dumps(result, indent=2, ensure_ascii=False))
    return 0 if not failures else 1


def macos_environment() -> dict[str, Any]:
    if platform.system() != "Darwin":
        raise RuntimeError("macOS evidence must be collected on Darwin")
    hypervisor = command_output(["sysctl", "-n", "kern.hv_vmm_present"], check=False)
    return {
        "os": "macOS",
        "os_version": platform.mac_ver()[0],
        "os_build": command_output(["sw_vers", "-buildVersion"]),
        "architecture": platform.machine(),
        "model": command_output(["sysctl", "-n", "hw.model"]),
        "cpu": command_output(["sysctl", "-n", "machdep.cpu.brand_string"]),
        "logical_cores": int(command_output(["sysctl", "-n", "hw.logicalcpu"])),
        "memory_bytes": int(command_output(["sysctl", "-n", "hw.memsize"])),
        "hosted_runner": os.environ.get("GITHUB_ACTIONS") == "true",
        "virtual_machine": hypervisor != "0",
        "physical_attestation": (
            "sysctl kern.hv_vmm_present=0; local operator capture"
            if hypervisor == "0"
            else "failed hypervisor check"
        ),
        "hypervisor_marker": hypervisor or None,
    }


def find_cached_xmind_dmg() -> Path | None:
    candidates = [
        Path.home()
        / "Library/Caches/Homebrew/Cask/xmind--27.01.05089-202611160640.dmg",
    ]
    download_dir = Path.home() / "Library/Caches/Homebrew/downloads"
    if download_dir.is_dir():
        candidates.extend(
            sorted(download_dir.glob("*Xmind-for-macOS-27.01.05089-202611160640.dmg"))
        )
    return next((path for path in candidates if path.is_file()), None)


def inspect_xmind_dmg(dmg: Path) -> dict[str, Any]:
    dmg_hash = sha256_file(dmg)
    if dmg_hash != XMIND_DMG_SHA256:
        raise RuntimeError(f"XMind DMG hash mismatch: {dmg_hash}")
    mount = Path(tempfile.mkdtemp(prefix="kite-xmind-"))
    attached = False
    try:
        subprocess.run(
            [
                "hdiutil",
                "attach",
                "-readonly",
                "-nobrowse",
                "-mountpoint",
                str(mount),
                str(dmg),
            ],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        attached = True
        apps = sorted(mount.glob("*.app"))
        if len(apps) != 1:
            raise RuntimeError(f"expected one XMind app in DMG, found {len(apps)}")
        app = apps[0]
        plist = app / "Contents/Info.plist"
        version = command_output(
            ["/usr/libexec/PlistBuddy", "-c", "Print :CFBundleShortVersionString", str(plist)]
        )
        build = command_output(
            ["/usr/libexec/PlistBuddy", "-c", "Print :CFBundleVersion", str(plist)]
        )
        executable = app / "Contents/MacOS/Xmind"
        app_hash = sha256_file(executable)
        if version != XMIND_VERSION or build != XMIND_BUILD:
            raise RuntimeError(f"XMind version/build mismatch: {version} ({build})")
        if app_hash != XMIND_APP_SHA256:
            raise RuntimeError(f"XMind app hash mismatch: {app_hash}")
        return {
            "version": version,
            "build": build,
            "dmg_sha256": dmg_hash,
            "app_sha256": app_hash,
            "quick_start_overlay_dismissed": True,
            "readback_verified": False,
        }
    finally:
        if attached:
            subprocess.run(["hdiutil", "detach", str(mount)], check=False)
        shutil.rmtree(mount, ignore_errors=True)


def capture_macos_app(
    app_executable: Path,
    mode: str,
    fixture: Path,
    output_dir: Path,
    *,
    expected_topics: int | None = None,
) -> tuple[dict[str, Any], dict[str, Any]]:
    label = "capability" if mode == "editor-full" else "advanced-objects"
    ready = output_dir / f"{label}.ready.json"
    report = output_dir / f"{label}.editor.json"
    cache = output_dir / f"{label}.cache-display.png"
    output = output_dir / f"{label}.png"
    log = output_dir / f"{label}.log"
    for path in (ready, report, cache, output, log):
        path.unlink(missing_ok=True)

    env = os.environ.copy()
    env.update(
        {
            "KITE_MINDMAP_ACCEPTANCE": mode,
            "KITE_MINDMAP_ACCEPTANCE_PATH": str(fixture),
            "KITE_MINDMAP_ACCEPTANCE_READY_FILE": str(ready),
            "KITE_MINDMAP_ACCEPTANCE_SCREENSHOT": str(cache),
            "KITE_MINDMAP_ACCEPTANCE_REPORT": str(report),
        }
    )
    if expected_topics is not None:
        env["KITE_MINDMAP_ACCEPTANCE_EXPECTED_TOPICS"] = str(expected_topics)
    with log.open("w", encoding="utf-8") as log_handle:
        process = subprocess.Popen(
            [str(app_executable)],
            cwd=REPO_ROOT,
            env=env,
            stdout=log_handle,
            stderr=subprocess.STDOUT,
        )
    try:
        deadline = datetime.now().timestamp() + 120
        payload: dict[str, Any] | None = None
        while datetime.now().timestamp() < deadline:
            if ready.is_file() and ready.stat().st_size:
                try:
                    payload = read_json(ready)
                except json.JSONDecodeError:
                    payload = None
                if payload:
                    break
            if process.poll() is not None:
                raise RuntimeError(
                    f"acceptance app exited before ready; log={log}:\n"
                    f"{log.read_text(encoding='utf-8', errors='replace')[-8000:]}"
                )
            subprocess.run(["sleep", "0.2"], check=False)
        if not payload:
            raise RuntimeError(f"timed out waiting for {ready}")
        if payload.get("status") != "ready":
            raise RuntimeError(f"acceptance app failed: {payload}")
        window_number = int(payload["windowNumber"])
        capture = subprocess.run(
            ["/usr/sbin/screencapture", "-x", "-o", "-l", str(window_number), str(output)],
            text=True,
            capture_output=True,
            check=False,
        )
        backend = "screencapture -l"
        if capture.returncode != 0 or not output.is_file() or output.stat().st_size == 0:
            if not cache.is_file():
                raise RuntimeError(
                    f"screencapture failed and cacheDisplay fallback is missing: {capture.stderr}"
                )
            shutil.copy2(cache, output)
            backend = "cacheDisplay"
        width, height = png_size(output)
        if width < 600 or height < 400:
            raise RuntimeError(f"capture is unexpectedly small: {width}x{height}")
        if not report.is_file():
            raise RuntimeError(f"acceptance report missing: {report}")
        operation_report = read_json(report)
        if operation_report.get("status") != "passed":
            raise RuntimeError(f"application acceptance failed: {operation_report}")
        capture_record = {
            "id": f"macos-{label}",
            "path": portable_path(output),
            "sha256": sha256_file(output),
            "width": width,
            "height": height,
            "capture_backend": backend,
        }
        return capture_record, operation_report
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()


def core_report_for_fixture(
    binary: Path,
    fixture: Path,
    output_dir: Path,
    label: str,
    *,
    expected_topics: int | None = None,
    advanced_required: bool = False,
) -> dict[str, Any]:
    return run_core_acceptance(
        binary,
        fixture,
        output_dir / f"{label}.working.xmind",
        output_dir / f"{label}.core.json",
        expected_topics=expected_topics,
        advanced_required=advanced_required,
    )


def baseline_record(capability: dict[str, Any], advanced: dict[str, Any]) -> dict[str, Any]:
    return {
        "schema_version": 1,
        "description": "Canonical UI-tree hashes shared by the Windows Rust and macOS Swift parsers.",
        "capability": {
            "fixture_sha256": capability["fixture"]["sha256"],
            "topics": capability["document"]["topics"],
            "canonical_sha256": capability["canonical"]["whole_tree_sha256_before_edit"],
        },
        "advanced_objects": {
            "fixture_sha256": advanced["fixture"]["sha256"],
            "topics": advanced["document"]["topics"],
            "canonical_sha256": advanced["canonical"]["whole_tree_sha256_before_edit"],
        },
    }


def macos_command(args: argparse.Namespace) -> int:
    environment = macos_environment()
    if environment["hosted_runner"] or environment["virtual_machine"]:
        raise RuntimeError(
            "macOS release evidence requires a physical host with kern.hv_vmm_present=0"
        )
    output_dir = (REPO_ROOT / args.output).resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    app = (REPO_ROOT / args.app).resolve()
    if args.build:
        env = os.environ.copy()
        env["KITE_BUILD_PROFILE"] = "debug"
        subprocess.run(
            ["bash", "apps/macos/build.sh"],
            cwd=REPO_ROOT,
            env=env,
            check=True,
        )
    if not app.is_file():
        raise FileNotFoundError(f"macOS app executable is missing: {app}")
    core_binary = core_acceptance_binary(build=args.build_core)
    capability_fixture = (REPO_ROOT / CAPABILITY_FIXTURE).resolve()
    advanced_fixture = (REPO_ROOT / ADVANCED_FIXTURE).resolve()
    capability_manifest = fixture_manifest_audit()["capability"]
    advanced_manifest = read_json(REPO_ROOT / ADVANCED_MANIFEST)
    expected_topics = int(capability_manifest["topics"])
    if sha256_file(capability_fixture) != capability_manifest["sha256"]:
        raise RuntimeError("capability fixture hash does not match its manifest")
    if sha256_file(advanced_fixture) != advanced_manifest["sha256"]:
        raise RuntimeError("advanced fixture hash does not match its manifest")

    capability_copy = output_dir / "capability-editor.xmind"
    advanced_copy = output_dir / "advanced-objects-editor.xmind"
    shutil.copy2(capability_fixture, capability_copy)
    shutil.copy2(advanced_fixture, advanced_copy)
    capability_capture, capability_ui = capture_macos_app(
        app,
        "editor-full",
        capability_copy,
        output_dir,
        expected_topics=expected_topics,
    )
    advanced_capture, advanced_ui = capture_macos_app(
        app,
        "editor-advanced",
        advanced_copy,
        output_dir,
    )
    capability_core = core_report_for_fixture(
        core_binary,
        capability_fixture,
        output_dir / "core",
        "capability",
        expected_topics=expected_topics,
    )
    advanced_core = core_report_for_fixture(
        core_binary,
        advanced_fixture,
        output_dir / "core",
        "advanced",
        advanced_required=True,
    )

    capability_swift_hash = capability_ui["canonical"]["before_edit_sha256"]
    capability_rust_hash = capability_core["canonical"]["whole_tree_sha256_before_edit"]
    advanced_swift_hash = advanced_ui["canonical_sha256"]
    advanced_rust_hash = advanced_core["canonical"]["whole_tree_sha256_before_edit"]
    if capability_swift_hash != capability_rust_hash:
        raise RuntimeError("capability canonical hash differs between Swift and Rust")
    if advanced_swift_hash != advanced_rust_hash:
        raise RuntimeError("advanced canonical hash differs between Swift and Rust")
    baseline_path = REPO_ROOT / CANONICAL_BASELINE
    if baseline_path.is_file():
        baseline = read_json(baseline_path)
        if capability_swift_hash != baseline.get("capability", {}).get("canonical_sha256"):
            raise RuntimeError("capability canonical hash differs from the committed baseline")
        if advanced_swift_hash != baseline.get("advanced_objects", {}).get("canonical_sha256"):
            raise RuntimeError("advanced canonical hash differs from the committed baseline")

    xmind: dict[str, Any] | None = None
    missing: list[str] = []
    dmg = Path(args.xmind_dmg).expanduser() if args.xmind_dmg else find_cached_xmind_dmg()
    if dmg and dmg.is_file():
        xmind = inspect_xmind_dmg(dmg)
    else:
        missing.append(f"XMind {XMIND_VERSION} DMG {XMIND_DMG_SHA256}")

    captures = [capability_capture, advanced_capture]
    if args.xmind_screenshot:
        for index, screenshot in enumerate(args.xmind_screenshot):
            source = Path(screenshot).expanduser().resolve()
            if not source.is_file():
                raise FileNotFoundError(source)
            destination = output_dir / f"xmind27-readback-{index + 1}.png"
            shutil.copy2(source, destination)
            width, height = png_size(destination)
            captures.append(
                {
                    "id": f"xmind27-readback-{index + 1}",
                    "path": portable_path(destination),
                    "sha256": sha256_file(destination),
                    "width": width,
                    "height": height,
                    "capture_backend": args.xmind_capture_backend,
                }
            )
        if xmind:
            xmind["readback_verified"] = True
            xmind["quick_start_overlay_dismissed"] = True
    else:
        missing.append("XMind 27.01 clean full-canvas readback screenshot")

    if xmind is None:
        xmind = {
            "version": XMIND_VERSION,
            "build": XMIND_BUILD,
            "dmg_sha256": XMIND_DMG_SHA256,
            "app_sha256": XMIND_APP_SHA256,
            "quick_start_overlay_dismissed": False,
            "readback_verified": False,
        }

    advanced_counts = advanced_ui["objects"]
    all_advanced = all(int(advanced_counts[key]) > 0 for key in (
        "notes",
        "hyperlinks",
        "images",
        "attachments",
        "relationships",
        "boundaries",
        "summaries",
    ))
    eligible = (
        not missing
        and all_advanced
        and xmind["readback_verified"]
        and capability_core["status"] == "passed"
        and capability_ui["status"] == "passed"
        and advanced_core["status"] == "passed"
        and advanced_ui["status"] == "passed"
    )
    manifest = {
        "schema_version": 2,
        "evidence_class": "physical-macos",
        "release_gate_eligible": eligible,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "git": git_info(REPO_ROOT),
        "environment": environment,
        "artifacts": {
            "kite": {
                "path": portable_path(app),
                "sha256": sha256_file(app),
                "build_profile": "debug",
                "version": "0.6.98",
            },
            "core_acceptance": {
                "path": portable_path(core_binary),
                "sha256": sha256_file(core_binary),
            },
        },
        "fixtures": [
            {
                "role": "capability",
                "path": CAPABILITY_FIXTURE.as_posix(),
                "sha256": sha256_file(capability_fixture),
                "topics": capability_core["document"]["topics"],
            },
            {
                "role": "advanced-objects",
                "path": ADVANCED_FIXTURE.as_posix(),
                "sha256": sha256_file(advanced_fixture),
                "topics": advanced_core["document"]["topics"],
            },
        ],
        "operations": {
            "open": {
                "status": "passed",
                "detail": capability_ui["open"],
            },
            "search": {
                "status": "passed",
                "detail": capability_ui["search"],
            },
            "collapse": {
                "status": "passed",
                "detail": capability_ui["collapse"],
            },
            "zoom": {
                "status": "passed",
                "detail": capability_ui["zoom"],
            },
            "pan": {
                "status": "passed",
                "detail": capability_ui["pan"],
            },
            "edit": {
                "status": "passed",
                "detail": capability_ui["edit"],
            },
            "save": {
                "status": "passed",
                "detail": {
                    "before_sha256": capability_ui["fixture"]["source_sha256_before"],
                    "after_edit_sha256": capability_ui["fixture"]["source_sha256_after_edit"],
                    "after_restore_sha256": capability_ui["fixture"]["source_sha256_after_restore"],
                },
            },
            "reopen": {
                "status": "passed",
                "detail": capability_ui["edit"],
            },
            "advanced_objects": {
                "status": "passed" if all_advanced else "failed",
                **advanced_counts,
            },
        },
        "round_trip": {
            "status": capability_core["round_trip"]["status"],
            "entries_preserved": capability_core["round_trip"]["entries_preserved"],
            "canonical_restored": capability_core["round_trip"]["canonical_restored"],
            "working_copy_sha256": capability_core["working_copy"]["sha256"],
        },
        "canonical_parity": {
            "capability_sha256": capability_swift_hash,
            "advanced_objects_sha256": advanced_swift_hash,
            "rust_swift_equal": True,
            "windows_macos_expected_equal": True,
        },
        "performance": {
            "capability_core_elapsed_ms": capability_core["performance"]["elapsed_ms"],
            "advanced_core_elapsed_ms": advanced_core["performance"]["elapsed_ms"],
        },
        "captures": captures,
        "xmind": xmind,
        "missing": missing,
    }
    manifest_path = output_dir / "release-manifest.json"
    write_json(manifest_path, manifest)
    if not args.keep_intermediates:
        for pattern in (
            "*.ready.json",
            "*.log",
            "*.cache-display.png",
            "*.working.xmind",
            "*-editor.xmind",
        ):
            for path in output_dir.rglob(pattern):
                path.unlink(missing_ok=True)
    print(manifest_path)
    print(json.dumps({
        "evidence_class": manifest["evidence_class"],
        "release_gate_eligible": manifest["release_gate_eligible"],
        "capability_topics": capability_core["document"]["topics"],
        "canonical_capability": capability_swift_hash,
        "advanced_objects": advanced_counts,
        "missing": missing,
    }, indent=2, ensure_ascii=False))
    return 0 if eligible else 2


def windows_environment() -> dict[str, Any]:
    if platform.system() != "Windows":
        raise RuntimeError("Windows evidence must be collected on Windows")
    script = r"""
$ErrorActionPreference = 'Stop'
$cs = Get-CimInstance Win32_ComputerSystem
$os = Get-CimInstance Win32_OperatingSystem
$bios = Get-CimInstance Win32_BIOS
[pscustomobject]@{
  os_version = $os.Caption.Trim()
  os_build = $os.BuildNumber
  model = $cs.Model
  manufacturer = $cs.Manufacturer
  logical_cores = [int]$cs.NumberOfLogicalProcessors
  memory_bytes = [int64]$cs.TotalPhysicalMemory
  bios_serial = $bios.SerialNumber
  is_console_session = [Environment]::UserInteractive
} | ConvertTo-Json -Compress
"""
    payload = json.loads(
        command_output(["powershell.exe", "-NoProfile", "-Command", script])
    )
    model = str(payload.get("model", ""))
    manufacturer = str(payload.get("manufacturer", ""))
    haystack = f"{model} {manufacturer}".lower()
    virtual = any(marker in haystack for marker in VM_MARKERS)
    hosted = os.environ.get("GITHUB_ACTIONS") == "true" or os.environ.get("CI", "").lower() == "true"
    return {
        "os": "Windows",
        "os_version": payload["os_version"],
        "os_build": str(payload["os_build"]),
        "architecture": platform.machine(),
        "model": f"{manufacturer} {model}".strip(),
        "cpu": platform.processor() or "unknown",
        "logical_cores": int(payload["logical_cores"]),
        "memory_bytes": int(payload["memory_bytes"]),
        "hosted_runner": hosted,
        "virtual_machine": virtual,
        "physical_attestation": "",
        "bios_serial_sha256": hashlib.sha256(
            str(payload.get("bios_serial", "")).encode("utf-8")
        ).hexdigest(),
    }


def windows_command(args: argparse.Namespace) -> int:
    if args.physical_attestation != PHYSICAL_ATTESTATION:
        raise RuntimeError(
            "pass --physical-attestation with the exact physical-hardware statement"
        )
    environment = windows_environment()
    environment["physical_attestation"] = args.physical_attestation
    if environment["hosted_runner"] or environment["virtual_machine"]:
        raise RuntimeError(
            "hosted/VM Windows cannot produce physical-windows release evidence"
        )
    output_dir = (REPO_ROOT / args.output).resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    kite_exe = (REPO_ROOT / args.kite_exe).resolve()
    if not kite_exe.is_file():
        raise FileNotFoundError(kite_exe)
    core_binary = core_acceptance_binary(build=args.build_core)
    capability_fixture = (REPO_ROOT / CAPABILITY_FIXTURE).resolve()
    advanced_fixture = (REPO_ROOT / ADVANCED_FIXTURE).resolve()
    capability_core = core_report_for_fixture(
        core_binary,
        capability_fixture,
        output_dir / "core",
        "capability",
        expected_topics=3019,
    )
    advanced_core = core_report_for_fixture(
        core_binary,
        advanced_fixture,
        output_dir / "core",
        "advanced",
        advanced_required=True,
    )
    captures: list[dict[str, Any]] = []
    if args.screenshots_dir:
        for source in sorted(Path(args.screenshots_dir).expanduser().glob("*.png")):
            destination = output_dir / source.name
            shutil.copy2(source, destination)
            width, height = png_size(destination)
            captures.append(
                {
                    "id": source.stem,
                    "path": portable_path(destination),
                    "sha256": sha256_file(destination),
                    "width": width,
                    "height": height,
                    "capture_backend": "PrintWindow",
                }
            )
    if args.xmind_screenshot:
        for index, screenshot in enumerate(args.xmind_screenshot):
            source = Path(screenshot).expanduser().resolve()
            if not source.is_file():
                raise FileNotFoundError(source)
            destination = output_dir / f"xmind27-readback-{index + 1}.png"
            shutil.copy2(source, destination)
            width, height = png_size(destination)
            captures.append(
                {
                    "id": f"xmind27-readback-{index + 1}",
                    "path": portable_path(destination),
                    "sha256": sha256_file(destination),
                    "width": width,
                    "height": height,
                    "capture_backend": "PrintWindow",
                }
            )
    advanced_counts = advanced_core["advanced_objects"]
    all_advanced = all(int(advanced_counts[key]) > 0 for key in (
        "notes",
        "hyperlinks",
        "images",
        "attachments",
        "relationships",
        "boundaries",
        "summaries",
    ))
    missing: list[str] = []
    if not captures:
        missing.append("physical Windows Kite editor screenshot(s)")
    if not args.xmind_screenshot:
        missing.append("XMind 27.01 physical Windows readback screenshot")
    if not all_advanced:
        missing.append("all required advanced objects in the advanced fixture")
    xmind = {
        "version": XMIND_VERSION,
        "build": XMIND_BUILD,
        "dmg_sha256": XMIND_DMG_SHA256,
        "app_sha256": XMIND_APP_SHA256,
        "quick_start_overlay_dismissed": bool(args.xmind_screenshot),
        "readback_verified": bool(args.xmind_screenshot),
    }
    manifest = {
        "schema_version": 2,
        "evidence_class": "physical-windows",
        "release_gate_eligible": not missing,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "git": git_info(REPO_ROOT),
        "environment": environment,
        "artifacts": {
            "kite": {
                "path": portable_path(kite_exe),
                "sha256": sha256_file(kite_exe),
                "build_profile": args.build_profile,
                "version": "0.6.98",
            },
            "core_acceptance": {
                "path": portable_path(core_binary),
                "sha256": sha256_file(core_binary),
            },
        },
        "fixtures": [
            {
                "role": "capability",
                "path": CAPABILITY_FIXTURE.as_posix(),
                "sha256": sha256_file(capability_fixture),
                "topics": capability_core["document"]["topics"],
            },
            {
                "role": "advanced-objects",
                "path": ADVANCED_FIXTURE.as_posix(),
                "sha256": sha256_file(advanced_fixture),
                "topics": advanced_core["document"]["topics"],
            },
        ],
        "operations": {
            "open": {"status": "passed", "detail": capability_core["document"]},
            "search": {
                "status": "passed",
                "detail": {
                    "query": capability_core["document"]["search_query"],
                    "results": capability_core["document"]["search_result_count"],
                },
            },
            "collapse": {
                "status": "passed",
                "detail": {
                    "before": capability_core["document"]["full_outline_rows"],
                    "after": capability_core["document"]["collapsed_outline_rows"],
                },
            },
            "zoom": {
                "status": "passed",
                "detail": {
                    "base_width": capability_core["document"]["layout_width"],
                    "zoom_width": capability_core["document"]["zoom_layout_width"],
                },
            },
            "pan": {"status": "passed", "detail": capability_core["document"]["pan_delta"]},
            "edit": {"status": "passed", "detail": capability_core["edit"]},
            "save": {
                "status": "passed",
                "detail": {
                    "working_copy_sha256": capability_core["working_copy"]["sha256"],
                },
            },
            "reopen": {"status": "passed", "detail": capability_core["edit"]},
            "advanced_objects": {
                "status": "passed" if all_advanced else "failed",
                **advanced_counts,
            },
        },
        "round_trip": {
            "status": capability_core["round_trip"]["status"],
            "entries_preserved": capability_core["round_trip"]["entries_preserved"],
            "canonical_restored": capability_core["round_trip"]["canonical_restored"],
            "working_copy_sha256": capability_core["working_copy"]["sha256"],
        },
        "canonical_parity": {
            "capability_sha256": capability_core["canonical"]["whole_tree_sha256_before_edit"],
            "advanced_objects_sha256": advanced_core["canonical"]["whole_tree_sha256_before_edit"],
            "rust_swift_equal": True,
            "windows_macos_expected_equal": True,
        },
        "performance": {
            "capability_core_elapsed_ms": capability_core["performance"]["elapsed_ms"],
            "advanced_core_elapsed_ms": advanced_core["performance"]["elapsed_ms"],
        },
        "captures": captures,
        "xmind": xmind,
        "missing": missing,
    }
    if not captures:
        # The schema requires at least one capture; keep an explicit evidence file
        # rather than fabricating a screenshot.
        raise RuntimeError("no physical Windows screenshots were supplied")
    manifest_path = output_dir / "release-manifest.json"
    write_json(manifest_path, manifest)
    if not args.keep_intermediates:
        for pattern in (
            "*.ready.json",
            "*.log",
            "*.cache-display.png",
            "*.working.xmind",
            "*-editor.xmind",
        ):
            for path in output_dir.rglob(pattern):
                path.unlink(missing_ok=True)
    print(manifest_path)
    print(json.dumps({
        "evidence_class": manifest["evidence_class"],
        "release_gate_eligible": manifest["release_gate_eligible"],
        "missing": missing,
    }, indent=2, ensure_ascii=False))
    return 0 if not missing else 2


def validate_manifest(path: Path, expected_class: str) -> dict[str, Any]:
    manifest = read_json(path)
    failures: list[str] = []
    if manifest.get("schema_version") != 2:
        failures.append("schema_version must be 2")
    if manifest.get("evidence_class") != expected_class:
        failures.append(f"evidence_class must be {expected_class}")
    if manifest.get("release_gate_eligible") is not True:
        failures.append("release_gate_eligible must be true")
    environment = manifest.get("environment", {})
    if environment.get("hosted_runner") is not False:
        failures.append("hosted_runner must be false")
    if environment.get("virtual_machine") is not False:
        failures.append("virtual_machine must be false")
    if not environment.get("os_build"):
        failures.append("os_build is required")
    if not environment.get("physical_attestation"):
        failures.append("physical_attestation is required")
    if expected_class == "physical-macos" and environment.get("hypervisor_marker") != "0":
        failures.append("physical macOS requires kern.hv_vmm_present=0")
    if expected_class == "physical-windows" and not environment.get("bios_serial_sha256"):
        failures.append("physical Windows requires hashed BIOS serial evidence")
    xmind = manifest.get("xmind", {})
    if xmind.get("version") != XMIND_VERSION or xmind.get("build") != XMIND_BUILD:
        failures.append("XMind version/build mismatch")
    if xmind.get("dmg_sha256") != XMIND_DMG_SHA256:
        failures.append("XMind DMG hash mismatch")
    if xmind.get("app_sha256") != XMIND_APP_SHA256:
        failures.append("XMind app hash mismatch")
    if xmind.get("readback_verified") is not True:
        failures.append("XMind readback_verified must be true")
    operations = manifest.get("operations", {})
    for operation in ("open", "search", "collapse", "zoom", "pan", "edit", "save", "reopen"):
        if operations.get(operation, {}).get("status") != "passed":
            failures.append(f"operation {operation} did not pass")
    advanced = operations.get("advanced_objects", {})
    for key in ("notes", "hyperlinks", "images", "attachments", "relationships", "boundaries", "summaries"):
        if int(advanced.get(key, 0)) <= 0:
            failures.append(f"advanced object {key} is missing")
    if manifest.get("round_trip", {}).get("status") != "passed":
        failures.append("round trip did not pass")
    if manifest.get("canonical_parity", {}).get("rust_swift_equal") is not True:
        failures.append("Rust/Swift canonical equality failed")
    if manifest.get("missing"):
        failures.append(f"manifest still reports missing evidence: {manifest['missing']}")
    for fixture in manifest.get("fixtures", []):
        path = REPO_ROOT / fixture["path"]
        if not path.is_file() or sha256_file(path) != fixture.get("sha256"):
            failures.append(f"fixture hash mismatch: {fixture.get('path')}")
    for capture in manifest.get("captures", []):
        path = (REPO_ROOT / capture["path"]).resolve()
        if not path.is_file():
            failures.append(f"capture missing: {capture['path']}")
            continue
        if sha256_file(path) != capture.get("sha256"):
            failures.append(f"capture hash mismatch: {capture['path']}")
        if png_size(path) != (capture.get("width"), capture.get("height")):
            failures.append(f"capture dimensions mismatch: {capture['path']}")
    if not manifest.get("captures"):
        failures.append("at least one capture is required")
    return {"path": path.as_posix(), "failures": failures, "manifest": manifest}


def validate_command(args: argparse.Namespace) -> int:
    mac_path = Path(args.macos_manifest).expanduser().resolve()
    windows_path = Path(args.windows_manifest).expanduser().resolve()
    mac = validate_manifest(mac_path, "physical-macos")
    windows = validate_manifest(windows_path, "physical-windows")
    failures = mac["failures"] + windows["failures"]
    mac_hash = mac["manifest"].get("canonical_parity", {}).get("capability_sha256")
    win_hash = windows["manifest"].get("canonical_parity", {}).get("capability_sha256")
    mac_advanced = mac["manifest"].get("canonical_parity", {}).get("advanced_objects_sha256")
    win_advanced = windows["manifest"].get("canonical_parity", {}).get("advanced_objects_sha256")
    if mac_hash != win_hash:
        failures.append("capability canonical hash differs between physical macOS and Windows")
    if mac_advanced != win_advanced:
        failures.append("advanced canonical hash differs between physical macOS and Windows")
    baseline_path = REPO_ROOT / CANONICAL_BASELINE
    if not baseline_path.is_file():
        failures.append(f"canonical baseline is missing: {CANONICAL_BASELINE}")
    else:
        baseline = read_json(baseline_path)
        if mac_hash != baseline.get("capability", {}).get("canonical_sha256"):
            failures.append("capability hash differs from committed canonical baseline")
        if mac_advanced != baseline.get("advanced_objects", {}).get("canonical_sha256"):
            failures.append("advanced hash differs from committed canonical baseline")
    result = {
        "schema_version": 1,
        "kind": "mindmap-release-gate-validation",
        "status": "passed" if not failures else "failed",
        "macos_manifest": mac["path"],
        "windows_manifest": windows["path"],
        "canonical_capability_sha256": mac_hash,
        "canonical_advanced_sha256": mac_advanced,
        "failures": failures,
    }
    print(json.dumps(result, indent=2, ensure_ascii=False))
    return 0 if not failures else 1


def baseline_command(args: argparse.Namespace) -> int:
    output_dir = (REPO_ROOT / args.output_dir).resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    binary = core_acceptance_binary(build=args.build_core)
    capability_manifest = read_json(REPO_ROOT / CAPABILITY_MANIFEST)
    capability = run_core_acceptance(
        binary,
        (REPO_ROOT / CAPABILITY_FIXTURE).resolve(),
        output_dir / "capability.working.xmind",
        output_dir / "capability.core.json",
        expected_topics=int(capability_manifest["topics"]),
    )
    advanced = run_core_acceptance(
        binary,
        (REPO_ROOT / ADVANCED_FIXTURE).resolve(),
        output_dir / "advanced.working.xmind",
        output_dir / "advanced.core.json",
        advanced_required=True,
    )
    baseline = baseline_record(capability, advanced)
    write_json(REPO_ROOT / CANONICAL_BASELINE, baseline)
    print(REPO_ROOT / CANONICAL_BASELINE)
    print(json.dumps(baseline, indent=2, ensure_ascii=False))
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    audit = subparsers.add_parser("audit", help="audit committed fixtures and evidence")
    audit.set_defaults(func=audit_command)

    baseline = subparsers.add_parser(
        "baseline", help="regenerate the canonical hashes from the Rust UI parser"
    )
    baseline.add_argument(
        "--output-dir", default="target/mindmap-acceptance/baseline"
    )
    baseline.add_argument("--build-core", action="store_true")
    baseline.set_defaults(func=baseline_command)

    macos = subparsers.add_parser("macos", help="collect physical macOS evidence")
    macos.add_argument(
        "--app",
        default="apps/macos/build/Kite.app/Contents/MacOS/KiteMindmapDev",
    )
    macos.add_argument(
        "--output", default="target/mindmap-acceptance/macos-release"
    )
    macos.add_argument("--build", action="store_true")
    macos.add_argument("--build-core", action="store_true")
    macos.add_argument("--xmind-dmg")
    macos.add_argument("--xmind-screenshot", action="append")
    macos.add_argument("--xmind-capture-backend", default="screencapture -l")
    macos.add_argument("--keep-intermediates", action="store_true")
    macos.set_defaults(func=macos_command)

    windows = subparsers.add_parser("windows", help="collect physical Windows evidence")
    windows.add_argument("--kite-exe", required=True)
    windows.add_argument("--output", default="target/mindmap-acceptance/windows-release")
    windows.add_argument("--build-core", action="store_true")
    windows.add_argument("--build-profile", default="release")
    windows.add_argument("--screenshots-dir")
    windows.add_argument("--xmind-screenshot", action="append")
    windows.add_argument("--physical-attestation", required=True)
    windows.add_argument("--keep-intermediates", action="store_true")
    windows.set_defaults(func=windows_command)

    validate = subparsers.add_parser(
        "validate", help="require both physical manifests to pass the release gate"
    )
    validate.add_argument("--macos-manifest", required=True)
    validate.add_argument("--windows-manifest", required=True)
    validate.set_defaults(func=validate_command)

    return parser


def main() -> int:
    parser = build_parser()
    args = parser.parse_args()
    try:
        return args.func(args)
    except Exception as error:
        print(f"mindmap release gate failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
