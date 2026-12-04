#!/usr/bin/env python3
"""Validate and collect Kite Mindmap release-gate evidence.

The evidence model deliberately separates physical and hosted runners. Hosted
`windows-latest` output is useful CI evidence, but it can never make issue #299
release-gate eligible.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import platform
import re
import signal
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import unicodedata
import zipfile
from datetime import datetime, timezone
from pathlib import Path, PureWindowsPath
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
NATIVE_UI_SCHEMA = Path("docs/acceptance/mindmap/native-ui-evidence.schema.json")
MACOS_WINDOW_INFO_SCRIPT = Path("scripts/acceptance/macos_window_info.swift")
MACOS_VISION_OCR_SCRIPT = Path("scripts/acceptance/macos_vision_ocr.js")

XMIND_VERSION = "27.01.05089"
XMIND_MACOS_BUILD = "2026111606400"
XMIND_WINDOWS_BUILD = "202611160719"
XMIND_BUILD = XMIND_WINDOWS_BUILD
XMIND_DMG_SHA256 = "c0e0b60650659ef5ebee67b9c76e8c7c94a822d730cb69d075f3af40a32a9382"
XMIND_APP_SHA256 = "104accf266c705cbe99867cac1a61eaa49e52cc7297a1dc22a0186f67f4c5369"
XMIND_WINDOWS_SHA256 = (
    "f7ce67bbfbcaf3552197a1a1efd8671b66892b488056bb3e5fe766b3f72926e5"
)
XMIND_WINDOWS_INSTALLER_SHA256 = (
    "4aa219de610ba2040ff9f634afa8ec5b34dceecc8a728722f1409b2a1b21050c"
)
EVIDENCE_CLASSES = {
    "physical-macos",
    "physical-windows",
    "hosted-macos",
    "hosted-windows",
}
PHYSICAL_ATTESTATION = "I confirm this is physical hardware, not a VM or hosted runner."
NATIVE_UI_ATTESTATION = (
    "I confirm these observations came from the native Kite UI, not Rust Core output."
)
MACOS_VISUAL_ATTESTATION = (
    "I visually reviewed both XMind readbacks for markers, TODO, dates, fonts, "
    "connectors, advanced objects, and unknown fields."
)
MACOS_VISUAL_REVIEW_MISSING = "macOS operator visual review attestation"
XMIND_OVERLAY_ATTESTATION = (
    "I confirm XMind quick-start, repair, compatibility, and upgrade overlays "
    "were dismissed before every readback capture."
)
REQUIRED_OPERATIONS = (
    "open",
    "search",
    "collapse",
    "zoom",
    "pan",
    "edit",
    "save",
    "reopen",
)
REQUIRED_ADVANCED_OBJECTS = (
    "notes",
    "hyperlinks",
    "images",
    "attachments",
    "relationships",
    "boundaries",
    "summaries",
)
OUTPUT_ROLES = (
    "kite-capability-output",
    "kite-advanced-objects-output",
)
MACOS_XMIND_REQUIRED_TERMS = {
    OUTPUT_ROLES[0]: ("Kite", "Rust", "GPUI"),
    OUTPUT_ROLES[1]: ("attachment", "test", "0.jpeg"),
}
MACOS_XMIND_FORBIDDEN_TERMS = (
    "sign in",
    "log in",
    "get started",
    "start for free",
    "continue with google",
    "welcome to xmind",
    "登录",
    "登入",
    "免费开始",
    "升级专业版",
)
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


def windows_file_version(path: Path) -> str | None:
    if os.name != "nt" or not path.is_file():
        return None
    try:
        import win32api

        translations = win32api.GetFileVersionInfo(
            str(path), r"\VarFileInfo\Translation"
        )
        if translations:
            language, codepage = translations[0]
            value = win32api.GetFileVersionInfo(
                str(path),
                rf"\StringFileInfo\{language:04x}{codepage:04x}\FileVersion",
            )
            if value:
                return str(value).strip()
        info = win32api.GetFileVersionInfo(str(path), "\\")
        file_ms = int(info["FileVersionMS"])
        file_ls = int(info["FileVersionLS"])
        return f"{file_ms >> 16}.{file_ms & 0xFFFF}.{file_ls >> 16}.{file_ls & 0xFFFF}"
    except Exception:
        return None


def cargo_package_version(repo_root: Path = REPO_ROOT) -> str:
    """Return the root package version from Cargo's metadata."""
    result = subprocess.run(
        [
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--locked",
            "--offline",
        ],
        cwd=repo_root,
        check=True,
        capture_output=True,
        text=True,
    )
    metadata = json.loads(result.stdout)
    manifest_path = (repo_root / "Cargo.toml").resolve()
    packages = metadata.get("packages")
    if not isinstance(packages, list):
        raise RuntimeError("Cargo metadata did not contain a packages list")
    package = next(
        (
            row
            for row in packages
            if isinstance(row, dict)
            and row.get("name") == "kite-explorer"
            and Path(str(row.get("manifest_path", ""))).resolve() == manifest_path
        ),
        None,
    )
    version = package.get("version") if isinstance(package, dict) else None
    if not isinstance(version, str) or not version.strip():
        raise RuntimeError("Cargo metadata did not contain kite-explorer version")
    return version.strip()


def kite_manifest_version(
    kite_executable: Path,
    repo_root: Path = REPO_ROOT,
) -> str:
    """Derive the manifest version and fail if a Windows binary disagrees."""
    cargo_version = cargo_package_version(repo_root)
    binary_version = windows_file_version(kite_executable)
    if binary_version:
        observed = binary_version.strip()
        if observed not in {cargo_version, f"{cargo_version}.0"}:
            raise RuntimeError(
                f"Kite binary version {observed!r} does not match Cargo metadata "
                f"version {cargo_version!r}"
            )
    return cargo_version


def normalize_xmind_release(version: str | None) -> str | None:
    if not version:
        return None
    match = re.search(r"(?<!\d)(\d+)\.(\d+)\.(\d+)(?!\d)", version)
    if not match:
        return version.strip()
    major, minor, patch = (int(part) for part in match.groups())
    return f"{major}.{minor:02d}.{patch:05d}"


def normalize_xmind_build(version: str | None) -> str | None:
    if not version:
        return None
    match = re.search(
        r"(?<!\d)(\d+)\.(\d+)\.(\d+)\.(\d+)(?!\d)",
        version,
    )
    return match.group(4) if match else None


def xmind_installer_identity(installer: Path | None) -> dict[str, Any]:
    if installer is None:
        return {
            "filename": None,
            "sha256": None,
            "version": None,
            "normalized_version": None,
            "build": None,
            "matches_required": False,
        }
    resolved = installer.expanduser().resolve()
    digest = sha256_file(resolved) if resolved.is_file() else None
    detected_version = windows_file_version(resolved)
    normalized_version = normalize_xmind_release(detected_version)
    detected_build = normalize_xmind_build(detected_version)
    return {
        "filename": resolved.name,
        "sha256": digest,
        "version": detected_version,
        "normalized_version": normalized_version,
        "build": detected_build,
        "matches_required": bool(
            resolved.is_file()
            and digest == XMIND_WINDOWS_INSTALLER_SHA256
            and normalized_version == XMIND_VERSION
            and detected_build == XMIND_WINDOWS_BUILD
        ),
    }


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


def _json_type_matches(value: Any, expected: str) -> bool:
    if expected == "object":
        return isinstance(value, dict)
    if expected == "array":
        return isinstance(value, list)
    if expected == "string":
        return isinstance(value, str)
    if expected == "integer":
        return isinstance(value, int) and not isinstance(value, bool)
    if expected == "number":
        return isinstance(value, (int, float)) and not isinstance(value, bool)
    if expected == "boolean":
        return isinstance(value, bool)
    if expected == "null":
        return value is None
    raise ValueError(f"unsupported JSON schema type: {expected}")


def _resolve_schema_ref(root_schema: dict[str, Any], reference: str) -> dict[str, Any]:
    if not reference.startswith("#/"):
        raise ValueError(f"unsupported JSON schema reference: {reference}")
    current: Any = root_schema
    for part in reference[2:].split("/"):
        part = part.replace("~1", "/").replace("~0", "~")
        current = current[part]
    if not isinstance(current, dict):
        raise ValueError(f"JSON schema reference is not an object: {reference}")
    return current


def validate_json_schema(
    value: Any,
    schema: dict[str, Any],
    *,
    root_schema: dict[str, Any] | None = None,
    path: str = "$",
) -> list[str]:
    """Validate the JSON Schema subset used by the release-gate contracts.

    The repository intentionally has no Python package dependency for the
    release gate. This validator covers the declarative schema features used by
    the committed contracts and fails closed on unsupported features.
    """
    root = root_schema or schema
    failures: list[str] = []

    if "$ref" in schema:
        return validate_json_schema(
            value,
            _resolve_schema_ref(root, str(schema["$ref"])),
            root_schema=root,
            path=path,
        )

    if "oneOf" in schema:
        candidates = schema["oneOf"]
        matches = [
            candidate
            for candidate in candidates
            if not validate_json_schema(value, candidate, root_schema=root, path=path)
        ]
        if len(matches) != 1:
            failures.append(f"{path}: expected exactly one schema variant, got {len(matches)}")
        return failures

    if "anyOf" in schema:
        if not any(
            not validate_json_schema(value, candidate, root_schema=root, path=path)
            for candidate in schema["anyOf"]
        ):
            failures.append(f"{path}: value does not match any allowed schema")
        return failures

    if "const" in schema and value != schema["const"]:
        failures.append(f"{path}: expected constant {schema['const']!r}")
    if "enum" in schema and value not in schema["enum"]:
        failures.append(f"{path}: value {value!r} is not in {schema['enum']!r}")

    expected_type = schema.get("type")
    if expected_type is not None:
        allowed_types = expected_type if isinstance(expected_type, list) else [expected_type]
        if not any(_json_type_matches(value, item) for item in allowed_types):
            failures.append(f"{path}: expected type {expected_type!r}")
            return failures

    if isinstance(value, dict):
        required = schema.get("required", [])
        for key in required:
            if key not in value:
                failures.append(f"{path}: missing required property {key!r}")
        properties = schema.get("properties", {})
        if schema.get("additionalProperties") is False:
            for key in value:
                if key not in properties:
                    failures.append(f"{path}: unexpected property {key!r}")
        for key, child_schema in properties.items():
            if key in value:
                failures.extend(
                    validate_json_schema(
                        value[key],
                        child_schema,
                        root_schema=root,
                        path=f"{path}.{key}",
                    )
                )

    if isinstance(value, list):
        minimum_items = schema.get("minItems")
        if minimum_items is not None and len(value) < minimum_items:
            failures.append(f"{path}: expected at least {minimum_items} items")
        if schema.get("uniqueItems") is True:
            encoded = [json.dumps(item, sort_keys=True) for item in value]
            if len(encoded) != len(set(encoded)):
                failures.append(f"{path}: array items must be unique")
        item_schema = schema.get("items")
        if isinstance(item_schema, dict):
            for index, item in enumerate(value):
                failures.extend(
                    validate_json_schema(
                        item,
                        item_schema,
                        root_schema=root,
                        path=f"{path}[{index}]",
                    )
                )

    if isinstance(value, str):
        minimum_length = schema.get("minLength")
        if minimum_length is not None and len(value) < minimum_length:
            failures.append(f"{path}: string is shorter than {minimum_length}")
        pattern = schema.get("pattern")
        if pattern and re.fullmatch(pattern, value) is None:
            failures.append(f"{path}: string does not match {pattern}")
        if schema.get("format") == "date-time":
            try:
                parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
                if parsed.tzinfo is None:
                    raise ValueError("timezone is required")
            except ValueError:
                failures.append(f"{path}: expected an RFC 3339 date-time")

    if isinstance(value, (int, float)) and not isinstance(value, bool):
        minimum = schema.get("minimum")
        if minimum is not None and value < minimum:
            failures.append(f"{path}: value is below minimum {minimum}")

    return failures


def validate_schema_file(value: Any, schema_path: Path) -> list[str]:
    schema = read_json(schema_path)
    return validate_json_schema(value, schema)


def command_output(args: list[str], *, check: bool = True) -> str:
    result = subprocess.run(
        args,
        text=True,
        encoding="utf-8",
        errors="replace",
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


def normalize_ocr_text(value: str) -> str:
    normalized = unicodedata.normalize("NFKC", value).casefold()
    normalized = normalized.replace("×", "x")
    return re.sub(r"\s+", " ", normalized).strip()


def evaluate_ocr_terms(
    text: str,
    required_terms: tuple[str, ...] | list[str],
    forbidden_terms: tuple[str, ...] | list[str] = (),
) -> dict[str, Any]:
    normalized = normalize_ocr_text(text)
    compact = normalized.replace(" ", "")

    def present(term: str) -> bool:
        normalized_term = normalize_ocr_text(term)
        if normalized_term in normalized:
            return True
        return " " not in normalized_term and normalized_term in compact

    matched = [term for term in required_terms if present(term)]
    missing = [term for term in required_terms if not present(term)]
    forbidden = [term for term in forbidden_terms if present(term)]
    return {
        "status": "passed" if not missing and not forbidden else "failed",
        "passed": not missing and not forbidden,
        "required_terms": list(required_terms),
        "matched_terms": matched,
        "missing_terms": missing,
        "forbidden_terms_found": forbidden,
    }


def analyze_macos_screenshot(
    path: Path,
    *,
    minimum_width: int = 600,
    minimum_height: int = 400,
) -> dict[str, Any]:
    """Reject blank, tiny, or implausibly flat physical screenshots."""
    try:
        from PIL import Image, ImageFilter, ImageOps, ImageStat
    except ImportError as error:
        raise RuntimeError(
            "Pillow is required for physical macOS screenshot validation"
        ) from error
    failures: list[str] = []
    with Image.open(path) as source:
        image_format = source.format
        width, height = source.size
        source.verify()
    if image_format != "PNG":
        failures.append(f"format is {image_format!r}, expected PNG")
    if width < minimum_width or height < minimum_height:
        failures.append(
            f"dimensions {width}x{height} are below {minimum_width}x{minimum_height}"
        )
    with Image.open(path) as source:
        rgb = source.convert("RGB")
        box = (
            int(width * 0.02),
            int(height * 0.14),
            int(width * 0.98),
            int(height * 0.86),
        )
        crop = rgb.crop(box)
        data = crop.tobytes()
        colors = {
            (data[index] // 16, data[index + 1] // 16, data[index + 2] // 16)
            for index in range(0, len(data), 3)
        }
        gray = ImageOps.grayscale(crop)
        stddev = float(ImageStat.Stat(gray).stddev[0])
        edge_ratio = sum(gray.filter(ImageFilter.FIND_EDGES).histogram()[33:]) / float(
            max(1, crop.width * crop.height)
        )
    if len(colors) < 16:
        failures.append(f"quantized colors {len(colors)} < 16")
    if stddev < 4.0:
        failures.append(f"luminance stddev {stddev:.2f} < 4.0")
    if edge_ratio < 0.0008:
        failures.append(f"edge ratio {edge_ratio:.4%} < 0.0800%")
    return {
        "passed": not failures,
        "failures": failures,
        "format": image_format,
        "width": width,
        "height": height,
        "quantized_colors": len(colors),
        "luminance_stddev": round(stddev, 4),
        "edge_ratio": round(edge_ratio, 8),
    }


def macos_processes_for_app(app: Path) -> list[int]:
    if platform.system() != "Darwin":
        return []
    executable = (app / "Contents/MacOS/Xmind").resolve()
    if not executable.is_file():
        return []
    process_fragment = f"{app.name}/Contents/MacOS/{executable.name}"
    result = subprocess.run(
        ["pgrep", "-f", re.escape(process_fragment)],
        text=True,
        capture_output=True,
        check=False,
    )
    if result.returncode not in (0, 1):
        raise RuntimeError(result.stderr.strip() or "pgrep failed")
    candidates = sorted(
        {int(line) for line in result.stdout.splitlines() if line.strip()}
    )
    verified: list[int] = []
    for pid in candidates:
        command = subprocess.run(
            ["ps", "-p", str(pid), "-o", "command="],
            text=True,
            capture_output=True,
            check=False,
        ).stdout
        if process_fragment in command:
            verified.append(pid)
    return verified


def macos_window_info(pid: int) -> list[dict[str, Any]]:
    if platform.system() != "Darwin":
        return []
    script = REPO_ROOT / MACOS_WINDOW_INFO_SCRIPT
    result = subprocess.run(
        ["/usr/bin/xcrun", "swift", str(script), str(pid)],
        text=True,
        capture_output=True,
        check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(
            f"could not enumerate macOS windows: {result.stderr.strip()}"
        )
    try:
        windows = json.loads(result.stdout or "[]")
    except json.JSONDecodeError as error:
        raise RuntimeError(f"invalid macOS window metadata: {result.stdout!r}") from error
    if not isinstance(windows, list):
        raise RuntimeError("macOS window metadata must be an array")
    return windows


def macos_vision_ocr(image: Path) -> dict[str, Any]:
    if platform.system() != "Darwin":
        raise RuntimeError("Apple Vision OCR is available only on macOS")
    script = REPO_ROOT / MACOS_VISION_OCR_SCRIPT
    result = subprocess.run(
        ["osascript", "-l", "JavaScript", str(script), str(image.resolve())],
        text=True,
        capture_output=True,
        check=False,
        timeout=60,
    )
    if result.returncode != 0:
        raise RuntimeError(f"Apple Vision OCR failed: {result.stderr.strip()}")
    try:
        payload = json.loads(result.stdout or "{}")
    except json.JSONDecodeError as error:
        raise RuntimeError(f"invalid Apple Vision OCR output: {result.stdout!r}") from error
    if not payload.get("passed"):
        raise RuntimeError(f"Apple Vision OCR failed: {payload.get('error')}")
    return payload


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


def resolve_artifact_relative_evidence(
    artifact_dir: Path, value: Any, *, label: str
) -> Path:
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{label} is missing")
    windows_path = PureWindowsPath(value)
    if windows_path.is_absolute() or windows_path.drive or windows_path.root:
        raise ValueError(f"{label} must be artifact-relative: {value!r}")
    if ".." in windows_path.parts:
        raise ValueError(f"{label} must not contain '..': {value!r}")
    root = artifact_dir.resolve()
    resolved = (root / Path(value)).resolve(strict=False)
    if resolved == root or root not in resolved.parents:
        raise ValueError(f"{label} escapes artifact directory: {value!r}")
    return resolved


def manifest_capture_audit(manifest_path: Path, manifest: dict[str, Any]) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    for capture in manifest.get("captures", []):
        if not isinstance(capture, dict):
            rows.append(
                {
                    "manifest": manifest_path.as_posix(),
                    "path": None,
                    "exists": False,
                    "expected_sha256": None,
                    "actual_sha256": None,
                    "passed": False,
                }
            )
            continue
        path_value = capture.get("path")
        if not path_value:
            continue
        try:
            if manifest.get("schema_version") == 2:
                path = resolve_artifact_relative_evidence(
                    manifest_path.parent, path_value, label=f"{manifest_path}: capture path"
                )
            else:
                path = (REPO_ROOT / str(path_value)).resolve()
        except ValueError as error:
            rows.append(
                {
                    "manifest": manifest_path.as_posix(),
                    "path": path_value,
                    "exists": False,
                    "expected_sha256": capture.get("sha256"),
                    "actual_sha256": None,
                    "passed": False,
                    "error": str(error),
                }
            )
            continue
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


def audit_screenshot_manifest_v2(path: Path) -> dict[str, Any]:
    module_path = REPO_ROOT / "scripts/acceptance/mindmap_screenshots.py"
    module_name = "mindmap_screenshots_for_release_audit"
    module = sys.modules.get(module_name)
    if module is None:
        spec = importlib.util.spec_from_file_location(module_name, module_path)
        if spec is None or spec.loader is None:
            return {"failures": ["cannot import mindmap_screenshots.py"]}
        module = importlib.util.module_from_spec(spec)
        sys.modules[module_name] = module
        spec.loader.exec_module(module)
    manifest = read_json(path)
    require_acceptance = (
        manifest.get("validation_class") == "acceptance"
        and manifest.get("acceptance_validated") is True
    )
    return module.audit_capture_manifest(
        path,
        repo_root=REPO_ROOT,
        expectations_path=REPO_ROOT / module.EXPECTATIONS_PATH,
        require_acceptance=require_acceptance,
    )


def evidence_manifest_paths(root: Path = REPO_ROOT) -> list[Path]:
    evidence_root = root / "docs/acceptance/mindmap"
    return sorted(
        {
            path
            for name in ("manifest.json", "release-manifest.json")
            for path in evidence_root.rglob(name)
        }
    )


def audit_evidence_manifest(path: Path) -> tuple[dict[str, Any], list[str]]:
    try:
        manifest = read_json(path)
    except (OSError, json.JSONDecodeError) as error:
        return (
            {
                "path": portable_path(path),
                "schema_version": None,
                "evidence_class": None,
                "release_gate_eligible": None,
                "passed": False,
            },
            [f"{portable_path(path)}: invalid JSON: {error}"],
        )
    failures: list[str] = []
    if not isinstance(manifest, dict):
        return (
            {
                "path": portable_path(path),
                "schema_version": None,
                "evidence_class": None,
                "release_gate_eligible": None,
                "passed": False,
            },
            [f"{path}: manifest root must be an object"],
        )
    schema_version = manifest.get("schema_version")
    evidence_class = manifest.get("evidence_class")
    if schema_version == 3:
        if evidence_class not in EVIDENCE_CLASSES:
            failures.append(f"{path}: missing/unknown evidence_class")
            validation = {"failures": failures, "manifest": manifest}
        else:
            validation = validate_manifest(
                path,
                str(evidence_class),
                require_eligible=manifest.get("release_gate_eligible") is True,
            )
            failures = validation["failures"]
    elif schema_version == 2:
        validation = audit_screenshot_manifest_v2(path)
        failures.extend(validation.get("failures", []))
        if manifest.get("release_gate_eligible"):
            failures.append(
                f"{path}: screenshot manifests cannot be release-gate eligible by themselves"
            )
        if manifest.get("acceptance_validated") and not validation.get("accepted"):
            failures.append(f"{path}: acceptance_validated is not supported by evidence")
    elif schema_version == 1:
        if evidence_class not in EVIDENCE_CLASSES:
            failures.append(f"{path}: missing/unknown evidence_class")
        if evidence_class == "hosted-windows" and manifest.get("release_gate_eligible"):
            failures.append(f"{path}: hosted-windows cannot be release-gate eligible")
        for capture in manifest_capture_audit(path, manifest):
            if not capture["passed"]:
                failures.append(f"{capture['path']}: capture hash mismatch or missing")
    else:
        failures.append(f"{path}: unsupported manifest schema_version {schema_version!r}")
    row = {
        "path": portable_path(path),
        "schema_version": schema_version,
        "evidence_class": evidence_class,
        "release_gate_eligible": manifest.get("release_gate_eligible"),
        "passed": not failures,
    }
    return row, failures


def audit_command(args: argparse.Namespace) -> int:
    failures: list[str] = []
    manifest_rows: list[dict[str, Any]] = []
    capture_rows: list[dict[str, Any]] = []
    for path in evidence_manifest_paths():
        manifest = read_json(path)
        row, manifest_failures = audit_evidence_manifest(path)
        manifest_rows.append(row)
        failures.extend(manifest_failures)
        if isinstance(manifest, dict) and manifest.get("schema_version") in (1, 2):
            capture_rows.extend(manifest_capture_audit(path, manifest))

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
            PHYSICAL_ATTESTATION if hypervisor == "0" else "failed hypervisor check"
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
        if version != XMIND_VERSION or build != XMIND_MACOS_BUILD:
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


def macos_window_bounds(window: dict[str, Any]) -> tuple[float, float]:
    bounds = window.get("bounds", {})
    if not isinstance(bounds, dict):
        return 0.0, 0.0
    return float(bounds.get("Width", 0) or 0), float(bounds.get("Height", 0) or 0)


def macos_window_scale(
    window: dict[str, Any], image_width: int, image_height: int
) -> tuple[float | None, int | None]:
    point_width, point_height = macos_window_bounds(window)
    if point_width <= 0 or point_height <= 0:
        return None, None
    horizontal = image_width / point_width
    vertical = image_height / point_height
    if horizontal <= 0 or vertical <= 0:
        return None, None
    if abs(horizontal - vertical) / max(horizontal, vertical) > 0.08:
        return None, None
    scale = round((horizontal + vertical) / 2, 4)
    return scale, round(72 * scale)


def validate_macos_window(
    window: dict[str, Any],
    *,
    pid: int,
    image_width: int,
    image_height: int,
    expected_title_fragment: str | None = None,
) -> dict[str, Any]:
    failures: list[str] = []
    if window.get("owner_pid") != pid:
        failures.append("window owner PID does not match the live process")
    if window.get("layer") != 0:
        failures.append("window is not a normal layer-0 application window")
    if window.get("onscreen") is not True:
        failures.append("window is not on screen")
    title = str(window.get("title") or "")
    if not title:
        failures.append("window title is unavailable; grant Screen Recording permission")
    if expected_title_fragment and expected_title_fragment not in title:
        failures.append(
            f"window title does not contain expected source name {expected_title_fragment!r}"
        )
    scale, dpi = macos_window_scale(window, image_width, image_height)
    if scale is None or dpi is None or not 0.5 <= scale <= 4.0:
        failures.append("window-to-screenshot scale is unavailable or implausible")
    return {
        "passed": not failures,
        "failures": failures,
        "window_id": window.get("window_id"),
        "owner_pid": window.get("owner_pid"),
        "owner_name": window.get("owner_name"),
        "title": title,
        "layer": window.get("layer"),
        "onscreen": window.get("onscreen"),
        "bounds": window.get("bounds"),
        "live_process": True,
        "scale": scale,
        "dpi": dpi,
    }


def wait_for_macos_window_metadata(
    *,
    pid: int,
    window_number: int,
    expected_title: str,
    timeout_seconds: float = 15,
) -> dict[str, Any]:
    """Wait for app-authored window metadata to become visible to WindowServer."""
    deadline = time.monotonic() + timeout_seconds
    last_windows: list[dict[str, Any]] = []
    while time.monotonic() < deadline:
        last_windows = macos_window_info(pid)
        exact = next(
            (
                window
                for window in last_windows
                if window.get("window_id") == window_number
                and window.get("owner_pid") == pid
                and window.get("layer") == 0
                and window.get("onscreen") is True
            ),
            None,
        )
        if exact is not None:
            return exact
        title_matches = [
            window
            for window in last_windows
            if window.get("owner_pid") == pid
            and window.get("layer") == 0
            and window.get("onscreen") is True
            and str(window.get("title") or "") == expected_title
        ]
        if len(title_matches) == 1:
            return title_matches[0]
        if len(title_matches) > 1:
            raise RuntimeError(
                "multiple macOS windows match the acceptance-ready title: "
                f"{title_matches!r}"
            )
        time.sleep(0.2)
    raise RuntimeError(
        "acceptance-ready Kite window is not present in live macOS window metadata "
        f"after {timeout_seconds:.1f}s: window_number={window_number}, "
        f"title={expected_title!r}, observed={last_windows!r}"
    )


def wait_for_macos_window(
    *,
    pid: int,
    timeout_seconds: float,
    expected_title_fragment: str,
) -> dict[str, Any]:
    deadline = time.monotonic() + timeout_seconds
    last_windows: list[dict[str, Any]] = []
    while time.monotonic() < deadline:
        last_windows = macos_window_info(pid)
        candidates = []
        for window in last_windows:
            width, height = macos_window_bounds(window)
            if (
                window.get("owner_pid") == pid
                and window.get("layer") == 0
                and window.get("onscreen") is True
                and width >= 700
                and height >= 400
            ):
                candidates.append(window)
        titled = [
            window
            for window in candidates
            if expected_title_fragment in str(window.get("title") or "")
        ]
        if titled:
            return max(titled, key=lambda row: macos_window_bounds(row)[0] * macos_window_bounds(row)[1])
        if not expected_title_fragment and len(candidates) == 1:
            return candidates[0]
        time.sleep(0.5)
    raise RuntimeError(
        "timed out waiting for exactly one XMind window tied to "
        f"{expected_title_fragment!r}; observed windows={last_windows!r}. "
        "Close first-run/sign-in dialogs, grant Screen Recording permission, "
        "and ensure the Mac display is unlocked."
    )


def quit_macos_app(app: Path, launched_pids: list[int]) -> None:
    live_pids = set(launched_pids) | set(macos_processes_for_app(app))
    if not live_pids:
        return
    plist = app / "Contents/Info.plist"
    bundle_id = command_output(
        ["/usr/libexec/PlistBuddy", "-c", "Print :CFBundleIdentifier", str(plist)],
        check=False,
    )
    if bundle_id:
        subprocess.run(
            ["osascript", "-e", f'tell application id "{bundle_id}" to quit'],
            text=True,
            capture_output=True,
            check=False,
        )
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        if not any(_pid_exists(pid) for pid in live_pids):
            return
        time.sleep(0.2)
    for pid in live_pids:
        if _pid_exists(pid):
            try:
                os.kill(pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        if not any(_pid_exists(pid) for pid in live_pids):
            return
        time.sleep(0.2)
    for pid in live_pids:
        if _pid_exists(pid):
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass


def _pid_exists(pid: int) -> bool:
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def capture_macos_xmind_artifact(
    *,
    output_dir: Path,
    artifact_role: str,
    output_path: Path,
    xmind_app: Path,
    index: int,
    timeout_seconds: float = 90,
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Launch XMind on one Kite-written output and collect bound readback proof."""
    if platform.system() != "Darwin":
        raise RuntimeError("XMind readback capture is macOS-only")
    app = xmind_app.expanduser().resolve()
    executable = app / "Contents/MacOS/Xmind"
    if not executable.is_file():
        raise FileNotFoundError(executable)
    if sha256_file(executable) != XMIND_APP_SHA256:
        raise RuntimeError("installed XMind executable does not match the pinned app hash")
    existing = macos_processes_for_app(app)
    if existing:
        quit_macos_app(app, existing)
        existing = macos_processes_for_app(app)
        if existing:
            raise RuntimeError(
                "could not quit the existing pinned XMind process before "
                f"acceptance capture: {existing}"
            )

    artifact = output_path.expanduser().resolve()
    if not artifact.is_file() or not zipfile.is_zipfile(artifact):
        raise FileNotFoundError(f"Kite-written XMind output is missing: {artifact}")
    source_hash_before = sha256_file(artifact)
    launched_pids: list[int] = []
    destination = output_dir / f"xmind27-{artifact_role}-{index}.png"
    destination.unlink(missing_ok=True)
    try:
        launch_error = ""
        for attempt in range(4):
            opened = subprocess.run(
                ["open", "-n", "--fresh", "-a", str(app), str(artifact)],
                text=True,
                capture_output=True,
                check=False,
            )
            if opened.returncode == 0:
                break
            launch_error = opened.stderr.strip()
            if attempt == 3:
                raise RuntimeError(
                    "could not open the XMind readback document after retries: "
                    f"{launch_error}"
                )
            time.sleep(2)
        deadline = time.monotonic() + timeout_seconds
        while time.monotonic() < deadline:
            launched_pids = macos_processes_for_app(app)
            if launched_pids:
                break
            time.sleep(0.5)
        if len(launched_pids) != 1:
            raise RuntimeError(
                f"expected one newly launched XMind process, found {launched_pids}"
            )
        pid = launched_pids[0]
        window = wait_for_macos_window(
            pid=pid,
            timeout_seconds=timeout_seconds,
            expected_title_fragment=artifact.stem,
        )
        time.sleep(2)

        ocr_ready: dict[str, Any] | None = None
        ocr_terms: dict[str, Any] | None = None
        capture_deadline = time.monotonic() + min(timeout_seconds, 60)
        while time.monotonic() < capture_deadline:
            capture = subprocess.run(
                [
                    "/usr/sbin/screencapture",
                    "-x",
                    "-o",
                    "-l",
                    str(window["window_id"]),
                    str(destination),
                ],
                text=True,
                capture_output=True,
                check=False,
            )
            if capture.returncode != 0 or not destination.is_file():
                raise RuntimeError(
                    "screencapture -l failed; grant Screen Recording permission: "
                    f"{capture.stderr.strip()}"
                )
            ocr_ready = macos_vision_ocr(destination)
            ocr_terms = evaluate_ocr_terms(
                str(ocr_ready.get("text", "")),
                MACOS_XMIND_REQUIRED_TERMS[artifact_role],
                MACOS_XMIND_FORBIDDEN_TERMS,
            )
            if ocr_terms["passed"]:
                break
            time.sleep(2)
        if not ocr_ready or not ocr_terms or not ocr_terms["passed"]:
            raise RuntimeError(
                "XMind readback OCR did not reach a clean acceptance state: "
                f"{ocr_terms}. Close first-run/sign-in overlays and keep the "
                "requested Kite-written document visible."
            )

        width, height = png_size(destination)
        pixels = analyze_macos_screenshot(
            destination, minimum_width=1400, minimum_height=800
        )
        if not pixels["passed"]:
            raise RuntimeError(f"XMind readback pixel validation failed: {pixels}")
        window_validation = validate_macos_window(
            window,
            pid=pid,
            image_width=width,
            image_height=height,
            expected_title_fragment=artifact.stem,
        )
        if not window_validation["passed"]:
            raise RuntimeError(
                f"XMind readback window validation failed: {window_validation}"
            )
        source_hash_after = sha256_file(artifact)
        source_unchanged = source_hash_after == source_hash_before
        source_binding = {
            "passed": source_unchanged,
            "path": portable_path(artifact),
            "sha256_before": source_hash_before,
            "sha256_after": source_hash_after,
            "unchanged": source_unchanged,
        }
        if not source_unchanged:
            raise RuntimeError("XMind modified the Kite-written output during readback")

        capture_id = f"xmind27-{artifact_role}-{index}"
        ocr_text = str(ocr_ready.get("text", ""))
        ocr_relative = Path("ocr") / f"{capture_id}.txt"
        ocr_path = output_dir / ocr_relative
        ocr_path.parent.mkdir(parents=True, exist_ok=True)
        ocr_path.write_text(ocr_text, encoding="utf-8")
        validation = {
            "status": "passed",
            "passed": True,
            "screenshot_sha256": sha256_file(destination),
            "window": window_validation,
            "pixels": pixels,
            "ocr": {
                **ocr_terms,
                "engine": ocr_ready.get("engine"),
                "text_path": ocr_relative.as_posix(),
                "text_sha256": hashlib.sha256(ocr_text.encode("utf-8")).hexdigest(),
            },
            "source_binding": source_binding,
        }
        capture_record = {
            "id": capture_id,
            "role": "xmind-readback",
            "platform": "macOS",
            "artifact_role": artifact_role,
            "path": portable_path(destination),
            "sha256": sha256_file(destination),
            "width": width,
            "height": height,
            "capture_backend": "screencapture -l",
            "source_artifact_sha256": source_hash_before,
            "xmind_executable_sha256": XMIND_APP_SHA256,
            "xmind_version": XMIND_VERSION,
            "window_title": window_validation["title"],
            "window_owner_pid": pid,
            "live_process": True,
            "provenance_verified": True,
            "dpi": window_validation["dpi"],
            "scale": window_validation["scale"],
            "validation": validation,
        }
        readback = {
            "capture_id": capture_id,
            "artifact_role": artifact_role,
            "source_artifact_sha256": source_hash_before,
            "status": "passed",
            "verified": True,
        }
        return capture_record, readback
    finally:
        quit_macos_app(app, launched_pids)


def macos_processes_for_executable(executable: Path) -> list[int]:
    """Return processes whose complete command is the exact executable path."""
    if platform.system() != "Darwin":
        return []
    executable = executable.resolve()
    result = subprocess.run(
        ["pgrep", "-f", re.escape(str(executable))],
        text=True,
        capture_output=True,
        check=False,
    )
    if result.returncode not in (0, 1):
        raise RuntimeError(result.stderr.strip() or "pgrep failed")
    verified: list[int] = []
    for line in result.stdout.splitlines():
        if not line.strip():
            continue
        pid = int(line)
        command = subprocess.run(
            ["ps", "-p", str(pid), "-o", "command="],
            text=True,
            capture_output=True,
            check=False,
        ).stdout.strip()
        if command == str(executable):
            verified.append(pid)
    return sorted(set(verified))


def capture_macos_app(
    app_executable: Path,
    mode: str,
    fixture: Path,
    output_dir: Path,
    *,
    expected_topics: int | None = None,
    artifact_role: str | None = None,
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
    existing = macos_processes_for_executable(app_executable)
    if existing:
        raise RuntimeError(
            "quit the existing Kite Mindmap acceptance process before capture: "
            f"{existing}"
        )
    bundle = app_executable.parents[2]
    if bundle.suffix != ".app":
        raise RuntimeError(f"could not resolve the macOS app bundle for {app_executable}")
    environment_args: list[str] = []
    for key, value in env.items():
        if key.startswith("KITE_MINDMAP_ACCEPTANCE"):
            environment_args.extend(["--env", f"{key}={value}"])
    launch = subprocess.run(
        [
            "open",
            "-n",
            "--fresh",
            "-a",
            str(bundle),
            *environment_args,
            "-o",
            str(log),
            "--stderr",
            str(log),
        ],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
        check=False,
    )
    if launch.returncode != 0:
        raise RuntimeError(
            "could not launch the macOS acceptance app through LaunchServices: "
            f"{launch.stderr.strip()}"
        )
    launch_deadline = datetime.now().timestamp() + 20
    launched_pids: list[int] = []
    while datetime.now().timestamp() < launch_deadline:
        launched_pids = macos_processes_for_executable(app_executable)
        if launched_pids:
            break
        subprocess.run(["sleep", "0.2"], check=False)
    if len(launched_pids) != 1:
        raise RuntimeError(
            f"expected one macOS acceptance process, found {launched_pids}"
        )
    process_pid = launched_pids[0]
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
            if not _pid_exists(process_pid):
                raise RuntimeError(
                    f"acceptance app exited before ready; log={log}:\n"
                    f"{log.read_text(encoding='utf-8', errors='replace')[-8000:]}"
                )
            subprocess.run(["sleep", "0.2"], check=False)
        if not payload:
            raise RuntimeError(f"timed out waiting for {ready}")
        if payload.get("status") != "ready":
            raise RuntimeError(f"acceptance app failed: {payload}")
        ready_title = str(payload.get("windowTitle") or "")
        matching_window = wait_for_macos_window_metadata(
            pid=process_pid,
            window_number=int(payload["windowNumber"]),
            expected_title=ready_title,
        )
        window_number = int(matching_window["window_id"])
        capture = subprocess.run(
            ["/usr/sbin/screencapture", "-x", "-o", "-l", str(window_number), str(output)],
            text=True,
            capture_output=True,
            check=False,
        )
        if capture.returncode != 0 or not output.is_file() or output.stat().st_size == 0:
            raise RuntimeError(
                "screencapture -l is required for physical macOS evidence; "
                f"grant Screen Recording permission: {capture.stderr.strip()}"
            )
        width, height = png_size(output)
        pixels = analyze_macos_screenshot(output, minimum_width=1200, minimum_height=700)
        if not pixels["passed"]:
            raise RuntimeError(f"Kite readback pixel validation failed: {pixels}")
        window_validation = validate_macos_window(
            matching_window,
            pid=process_pid,
            image_width=width,
            image_height=height,
        )
        if ready_title and window_validation.get("title") != ready_title:
            window_validation["passed"] = False
            window_validation["failures"].append(
                "live window title does not match the acceptance-ready window title"
            )
        if not window_validation["passed"]:
            raise RuntimeError(
                f"Kite readback window validation failed: {window_validation}"
            )
        if not report.is_file():
            raise RuntimeError(f"acceptance report missing: {report}")
        operation_report = read_json(report)
        if operation_report.get("status") != "passed":
            raise RuntimeError(f"application acceptance failed: {operation_report}")
        source_sha256 = sha256_file(fixture)
        capture_record = {
            "id": f"macos-{label}",
            "role": "kite-ui",
            "platform": "macOS",
            "artifact_role": artifact_role,
            "path": portable_path(output),
            "sha256": sha256_file(output),
            "width": width,
            "height": height,
            "capture_backend": "screencapture -l",
            "source_artifact_sha256": source_sha256,
            "window_title": window_validation["title"],
            "window_owner_pid": process_pid,
            "live_process": True,
            "provenance_verified": True,
            "dpi": window_validation["dpi"],
            "scale": window_validation["scale"],
        }
        return capture_record, operation_report
    finally:
        if _pid_exists(process_pid):
            try:
                os.kill(process_pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline and _pid_exists(process_pid):
                time.sleep(0.1)
            if _pid_exists(process_pid):
                try:
                    os.kill(process_pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass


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


def advanced_objects_passed(counts: dict[str, Any]) -> bool:
    return all(int(counts.get(key, 0)) > 0 for key in REQUIRED_ADVANCED_OBJECTS)


def core_evidence_record(
    evidence_class: str,
    capability: dict[str, Any],
    advanced: dict[str, Any],
) -> dict[str, Any]:
    capability_document = capability["document"]
    advanced_counts = advanced["advanced_objects"]
    return {
        "kind": "rust-core",
        "evidence_class": evidence_class,
        "status": (
            "passed"
            if capability.get("status") == "passed"
            and advanced.get("status") == "passed"
            and advanced_objects_passed(advanced_counts)
            else "failed"
        ),
        "operations": {
            "open": {"status": "passed", "detail": capability_document},
            "search": {
                "status": "passed",
                "detail": {
                    "query": capability_document["search_query"],
                    "results": capability_document["search_result_count"],
                },
            },
            "collapse": {
                "status": "passed",
                "detail": {
                    "before": capability_document["full_outline_rows"],
                    "after": capability_document["collapsed_outline_rows"],
                },
            },
            "zoom": {
                "status": "passed",
                "detail": {
                    "base_width": capability_document["layout_width"],
                    "zoom_width": capability_document["zoom_layout_width"],
                },
            },
            "pan": {"status": "passed", "detail": capability_document["pan_delta"]},
            "edit": {"status": "passed", "detail": capability["edit"]},
            "save": {
                "status": "passed",
                "detail": {
                    "working_copy_sha256": capability["working_copy"]["sha256"],
                },
            },
            "reopen": {"status": "passed", "detail": capability["edit"]},
            "advanced_objects": {
                "status": "passed" if advanced_objects_passed(advanced_counts) else "failed",
                **advanced_counts,
            },
        },
        "advanced_objects": {
            "status": "passed" if advanced_objects_passed(advanced_counts) else "failed",
            **advanced_counts,
        },
        "canonical_capability_sha256": capability["canonical"][
            "whole_tree_sha256_before_edit"
        ],
        "canonical_advanced_objects_sha256": advanced["canonical"][
            "whole_tree_sha256_before_edit"
        ],
    }


def blocked_native_ui_evidence(
    *,
    evidence_class: str,
    evidence_source: str,
    kite_sha256: str,
    output_roles: list[str],
) -> dict[str, Any]:
    observed_via = (
        "gpui-interaction" if evidence_source == "windows-gpui" else "swiftui-interaction"
    )
    operations = {
        operation: {
            "status": "blocked",
            "capture_ids": [],
            "observed_via": observed_via,
            "artifact_roles": output_roles,
            "detail": "native UI interaction evidence not supplied",
        }
        for operation in REQUIRED_OPERATIONS
    }
    operations["advanced_objects"] = {
        "status": "blocked",
        "capture_ids": [],
        "observed_via": observed_via,
        "artifact_roles": [OUTPUT_ROLES[1]],
        "detail": "native UI advanced-object evidence not supplied",
    }
    return {
        "kind": "native-ui",
        "evidence_class": evidence_class,
        "evidence_source": evidence_source,
        "status": "blocked",
        "captured_at": None,
        "operator_attestation": "",
        "kite_sha256": kite_sha256,
        "output_roles": output_roles,
        "operations": operations,
    }


def load_native_ui_evidence(
    path: Path,
    *,
    expected_class: str,
    expected_source: str,
    kite_sha256: str,
    output_roles: list[str],
) -> dict[str, Any]:
    evidence = read_json(path)
    schema_failures = validate_schema_file(evidence, REPO_ROOT / NATIVE_UI_SCHEMA)
    if schema_failures:
        raise RuntimeError(
            "native UI evidence schema validation failed: " + "; ".join(schema_failures)
        )
    if evidence.get("evidence_class") != expected_class:
        raise RuntimeError("native UI evidence_class does not match the collector")
    if evidence.get("evidence_source") != expected_source:
        raise RuntimeError("native UI evidence_source does not match the native editor")
    if evidence.get("kite_sha256") != kite_sha256:
        raise RuntimeError("native UI evidence does not belong to this Kite executable")
    if sorted(evidence.get("output_roles", [])) != sorted(output_roles):
        raise RuntimeError("native UI evidence does not cover both Kite-written outputs")
    if evidence.get("status") == "passed" and evidence.get(
        "operator_attestation"
    ) != NATIVE_UI_ATTESTATION:
        raise RuntimeError("native UI evidence has no valid native-interaction attestation")
    embedded = dict(evidence)
    embedded.pop("schema_version", None)
    return {
        **embedded,
        "recorded_evidence": {
            "path": portable_path(path),
            "sha256": sha256_file(path),
        },
    }


def output_artifact_record(
    report: dict[str, Any],
    *,
    role: str,
    fixture_role: str,
    output_dir: Path,
) -> dict[str, Any]:
    source = Path(report["working_copy"]["path"]).resolve()
    if not source.is_file():
        raise FileNotFoundError(f"Kite-written output is missing: {source}")
    if not zipfile.is_zipfile(source):
        raise RuntimeError(f"Kite-written output is not an XMind ZIP: {source}")
    destination = output_dir / f"{role}.xmind"
    if source != destination.resolve():
        try:
            shutil.copy2(source, destination)
        except shutil.SameFileError:
            pass
    digest = sha256_file(destination)
    if digest != report["working_copy"]["sha256"]:
        raise RuntimeError(f"Kite-written output hash mismatch: {destination}")
    return {
        "role": role,
        "path": portable_path(destination),
        "sha256": digest,
        "fixture_role": fixture_role,
        "source_fixture_sha256": report["fixture"]["sha256"],
    }


def xmind_readback_record(
    *,
    output_dir: Path,
    artifact_role: str,
    source_artifact_sha256: str,
    screenshot: Path,
    index: int,
    capture_backend: str,
    platform_name: str,
    verified: bool = True,
    validation: dict[str, Any] | None = None,
) -> tuple[dict[str, Any], dict[str, Any]]:
    source = screenshot.expanduser().resolve()
    if not source.is_file():
        raise FileNotFoundError(source)
    destination = output_dir / f"xmind27-{artifact_role}-{index}.png"
    shutil.copy2(source, destination)
    width, height = png_size(destination)
    capture_id = f"xmind27-{artifact_role}-{index}"
    capture = {
        "id": capture_id,
        "role": "xmind-readback",
        "platform": platform_name,
        "artifact_role": artifact_role,
        "path": portable_path(destination),
        "sha256": sha256_file(destination),
        "width": width,
        "height": height,
        "capture_backend": capture_backend,
        "source_artifact_sha256": source_artifact_sha256,
        "xmind_executable_sha256": None,
        "xmind_version": None,
        "window_title": None,
        "window_owner_pid": None,
        "live_process": False,
        "provenance_verified": False,
        "dpi": None,
        "scale": None,
        "validation": validation,
    }
    readback = {
        "capture_id": capture_id,
        "artifact_role": artifact_role,
        "source_artifact_sha256": source_artifact_sha256,
        "status": "passed" if verified else "blocked",
        "verified": verified,
    }
    return capture, readback


def parse_role_path(value: str) -> tuple[str, Path]:
    if "=" not in value:
        raise ValueError(f"expected ROLE=PATH, got {value!r}")
    role, path = value.split("=", 1)
    if role not in OUTPUT_ROLES:
        raise ValueError(f"unknown XMind readback artifact role: {role}")
    return role, Path(path)


def windows_xmind_evidence(
    executable: Path,
    *,
    installer: Path,
    version: str,
    build: str,
    overlay_attestation: str,
    capture_session_restored: bool,
    readbacks: list[dict[str, Any]],
) -> dict[str, Any]:
    resolved = executable.expanduser().resolve()
    if not resolved.is_file():
        raise FileNotFoundError(resolved)
    if version != XMIND_VERSION or build != XMIND_WINDOWS_BUILD:
        raise RuntimeError(
            "XMind Windows version/build must be "
            f"{XMIND_VERSION} ({XMIND_WINDOWS_BUILD})"
        )
    executable_hash = sha256_file(resolved)
    if executable_hash != XMIND_WINDOWS_SHA256:
        raise RuntimeError(
            "XMind Windows executable SHA-256 mismatch: "
            f"expected {XMIND_WINDOWS_SHA256}, observed {executable_hash}"
        )
    installer_identity = xmind_installer_identity(installer)
    if installer_identity["matches_required"] is not True:
        raise RuntimeError(
            "XMind Windows installer must match "
            f"{XMIND_VERSION} build {XMIND_WINDOWS_BUILD} and SHA-256 "
            f"{XMIND_WINDOWS_INSTALLER_SHA256}"
        )
    if overlay_attestation != XMIND_OVERLAY_ATTESTATION:
        raise RuntimeError("XMind overlay-dismissal attestation is missing or incorrect")
    if capture_session_restored is not True:
        raise RuntimeError("XMind temporary readback tabs were not fully restored")
    readback_roles = {str(row.get("artifact_role")) for row in readbacks}
    if readback_roles != set(OUTPUT_ROLES):
        raise RuntimeError(
            "XMind Windows evidence must contain readbacks for both Kite outputs"
        )
    if any(
        row.get("status") != "passed" or row.get("verified") is not True
        for row in readbacks
    ):
        raise RuntimeError("all XMind Windows readbacks must be verified")
    return {
        "platform": "windows",
        "evidence_available": True,
        "version": version,
        "build": build,
        "executable": {
            "path": portable_path(resolved),
            "sha256": executable_hash,
        },
        "installer": installer_identity,
        "overlay_attestation": overlay_attestation,
        "quick_start_overlay_dismissed": True,
        "capture_session_restored": True,
        "readbacks": readbacks,
    }


def write_validated_manifest(
    manifest_path: Path,
    manifest: dict[str, Any],
    *,
    evidence_class: str,
    eligible: bool,
) -> bool:
    """Write a manifest without ever persisting an unverified eligible claim."""
    manifest["release_gate_eligible"] = False
    write_json(manifest_path, manifest)
    precheck = validate_manifest(manifest_path, evidence_class, require_eligible=False)
    if precheck["failures"]:
        raise RuntimeError(
            "manifest evidence validation failed: " + "; ".join(precheck["failures"])
        )
    if not eligible:
        return False
    manifest["release_gate_eligible"] = True
    write_json(manifest_path, manifest)
    final = validate_manifest(manifest_path, evidence_class, require_eligible=True)
    if final["failures"]:
        manifest["release_gate_eligible"] = False
        write_json(manifest_path, manifest)
        raise RuntimeError(
            "release-gate validation failed: " + "; ".join(final["failures"])
        )
    return True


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
    kite_version = kite_manifest_version(app)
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
    capability_output = output_artifact_record(
        capability_core,
        role=OUTPUT_ROLES[0],
        fixture_role="capability",
        output_dir=output_dir,
    )
    advanced_output = output_artifact_record(
        advanced_core,
        role=OUTPUT_ROLES[1],
        fixture_role="advanced-objects",
        output_dir=output_dir,
    )
    outputs = [capability_output, advanced_output]
    initial_output_hashes = {output["role"]: output["sha256"] for output in outputs}
    capability_copy = REPO_ROOT / capability_output["path"]
    advanced_copy = REPO_ROOT / advanced_output["path"]
    capability_capture, capability_ui = capture_macos_app(
        app,
        "editor-full",
        capability_copy,
        output_dir,
        expected_topics=expected_topics,
        artifact_role=capability_output["role"],
    )
    advanced_capture, advanced_ui = capture_macos_app(
        app,
        "editor-advanced",
        advanced_copy,
        output_dir,
        artifact_role=advanced_output["role"],
    )
    if (
        capability_ui["fixture"].get("source_sha256_before")
        != initial_output_hashes[capability_output["role"]]
    ):
        raise RuntimeError("capability SwiftUI acceptance opened the wrong output hash")
    if (
        advanced_ui["fixture"].get("source_sha256")
        != initial_output_hashes[advanced_output["role"]]
    ):
        raise RuntimeError("advanced SwiftUI acceptance opened the wrong output hash")
    capability_native_hash = str(capability_ui["fixture"]["source_sha256_after_restore"])
    advanced_native_hash = str(advanced_ui["fixture"]["source_sha256"])
    for output, native_hash in (
        (capability_output, capability_native_hash),
        (advanced_output, advanced_native_hash),
    ):
        artifact_path = REPO_ROOT / output["path"]
        observed_hash = sha256_file(artifact_path)
        if observed_hash != native_hash:
            raise RuntimeError(
                f"native UI report hash does not match Kite-written output: {output['role']}"
            )
        output["sha256"] = observed_hash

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
    readbacks: list[dict[str, Any]] = []
    output_by_role = {output["role"]: output for output in outputs}
    if args.capture_xmind and args.xmind_screenshot:
        raise RuntimeError("use --capture-xmind or --xmind-screenshot, not both")
    if args.capture_xmind:
        if xmind is None:
            raise RuntimeError("--capture-xmind requires the pinned XMind DMG")
        if not args.xmind_app:
            raise RuntimeError("--capture-xmind requires --xmind-app")
        xmind_app = Path(args.xmind_app).expanduser().resolve()
        for index, output in enumerate(outputs, 1):
            capture, readback = capture_macos_xmind_artifact(
                output_dir=output_dir,
                artifact_role=output["role"],
                output_path=REPO_ROOT / output["path"],
                xmind_app=xmind_app,
                index=index,
            )
            captures.append(capture)
            readbacks.append(readback)
    else:
        for index, screenshot in enumerate(args.xmind_screenshot or [], 1):
            if "=" in screenshot:
                artifact_role, path = parse_role_path(screenshot)
            else:
                artifact_role = OUTPUT_ROLES[min(index - 1, len(OUTPUT_ROLES) - 1)]
                path = Path(screenshot)
            output = output_by_role[artifact_role]
            capture, readback = xmind_readback_record(
                output_dir=output_dir,
                artifact_role=artifact_role,
                source_artifact_sha256=output["sha256"],
                screenshot=path,
                index=index,
                capture_backend=args.xmind_capture_backend,
                platform_name="macOS",
                verified=False,
            )
            captures.append(capture)
            readbacks.append(readback)
    for role in OUTPUT_ROLES:
        if not any(
            readback["artifact_role"] == role and readback.get("verified") is True
            for readback in readbacks
        ):
            missing.append(f"XMind 27.01 readback for {role}")
    visual_review_passed = False
    missing.append(MACOS_VISUAL_REVIEW_MISSING)

    if xmind is None:
        xmind = {
            "platform": "macOS",
            "evidence_available": False,
            "version": None,
            "build": None,
            "dmg_sha256": None,
            "app_sha256": None,
            "quick_start_overlay_dismissed": False,
            "readbacks": readbacks,
        }
    else:
        xmind.update(
            {
                "platform": "macOS",
                "evidence_available": True,
                "quick_start_overlay_dismissed": all(
                    readback.get("verified") is True for readback in readbacks
                )
                and len(readbacks) >= len(OUTPUT_ROLES),
                "readbacks": readbacks,
            }
        )
        xmind.pop("readback_verified", None)
    xmind_executable_hash = xmind.get("app_sha256")
    for capture in captures:
        if capture.get("role") == "xmind-readback":
            capture["xmind_executable_sha256"] = xmind_executable_hash
            capture["xmind_version"] = xmind.get("version")

    advanced_counts = advanced_ui["objects"]
    all_advanced = advanced_objects_passed(advanced_counts)
    core_evidence = core_evidence_record("physical-macos", capability_core, advanced_core)
    native_operations: dict[str, Any] = {}
    for operation in REQUIRED_OPERATIONS:
        detail_key = operation
        native_operations[operation] = {
            "status": "passed",
            "capture_ids": [capability_capture["id"]],
            "observed_via": "swiftui-interaction",
            "artifact_roles": [capability_output["role"]],
            "detail": capability_ui.get(detail_key, {}),
        }
    native_operations["advanced_objects"] = {
        "status": "passed" if all_advanced else "failed",
        "capture_ids": [advanced_capture["id"]],
        "observed_via": "swiftui-interaction",
        "artifact_roles": [advanced_output["role"]],
        "detail": advanced_counts,
    }
    native_ui_evidence = {
        "kind": "native-ui",
        "evidence_class": "physical-macos",
        "evidence_source": "macos-swiftui",
        "status": (
            "passed"
            if capability_ui.get("status") == "passed"
            and advanced_ui.get("status") == "passed"
            and all_advanced
            else "failed"
        ),
        "captured_at": datetime.now(timezone.utc).isoformat(),
        "operator_attestation": NATIVE_UI_ATTESTATION,
        "kite_sha256": sha256_file(app),
        "output_roles": [output["role"] for output in outputs],
        "operations": native_operations,
    }
    native_evidence_path = output_dir / "native-ui-evidence.json"
    write_json(
        native_evidence_path,
        {
            "schema_version": 1,
            **{
                key: value
                for key, value in native_ui_evidence.items()
                if key not in ("kind", "recorded_evidence")
            },
        },
    )
    native_ui_evidence["recorded_evidence"] = {
        "path": portable_path(native_evidence_path),
        "sha256": sha256_file(native_evidence_path),
    }
    eligible = (
        not missing
        and visual_review_passed
        and all_advanced
        and xmind["evidence_available"]
        and len(readbacks) >= 2
        and capability_core["status"] == "passed"
        and capability_ui["status"] == "passed"
        and advanced_core["status"] == "passed"
        and advanced_ui["status"] == "passed"
    )
    manifest = {
        "schema_version": 3,
        "evidence_class": "physical-macos",
        "release_gate_eligible": False,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "git": git_info(REPO_ROOT),
        "environment": environment,
        "artifacts": {
            "kite": {
                "path": portable_path(app),
                "sha256": sha256_file(app),
                "build_profile": "debug",
                "version": kite_version,
            },
            "core_acceptance": {
                "path": portable_path(core_binary),
                "sha256": sha256_file(core_binary),
            },
            "outputs": outputs,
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
        "core_evidence": core_evidence,
        "native_ui_evidence": native_ui_evidence,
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
            "windows_macos_expected_equal": None,
        },
        "performance": {
            "capability_core_elapsed_ms": capability_core["performance"]["elapsed_ms"],
            "advanced_core_elapsed_ms": advanced_core["performance"]["elapsed_ms"],
        },
        "captures": captures,
        "xmind": xmind,
        "visual_review": {
            "platform": "macOS",
            "status": "passed" if visual_review_passed else "blocked",
            "attested_at": (
                datetime.now(timezone.utc).isoformat()
                if visual_review_passed
                else None
            ),
            "attestation": (
                MACOS_VISUAL_ATTESTATION if visual_review_passed else ""
            ),
            "capture_ids": [
                readback["capture_id"]
                for readback in readbacks
                if readback.get("verified") is True
            ],
        },
        "missing": missing,
    }
    manifest_path = output_dir / "release-manifest.json"
    eligible = write_validated_manifest(
        manifest_path,
        manifest,
        evidence_class="physical-macos",
        eligible=eligible,
    )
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


def finalize_macos_command(args: argparse.Namespace) -> int:
    if args.visual_review_attestation != MACOS_VISUAL_ATTESTATION:
        raise RuntimeError(
            "pass the exact attesting statement only after visually reviewing both readbacks"
        )
    manifest_path = evidence_path(args.manifest)
    manifest = read_json(manifest_path)
    if manifest.get("evidence_class") != "physical-macos":
        raise RuntimeError("finalize-macos requires a physical-macos manifest")
    if manifest.get("release_gate_eligible") is True:
        raise RuntimeError("manifest is already marked release-gate eligible")
    current_git = git_info(REPO_ROOT)
    if manifest.get("git", {}).get("commit") != current_git.get("commit"):
        raise RuntimeError(
            "finalize-macos must run at the exact commit recorded by the collector"
        )
    if current_git.get("working_tree") is not False:
        raise RuntimeError("finalize-macos requires a clean working tree")
    precheck = validate_manifest(
        manifest_path, "physical-macos", require_eligible=False
    )
    if precheck["failures"]:
        raise RuntimeError(
            "captured macOS manifest is not review-ready: "
            + "; ".join(precheck["failures"])
        )
    missing = list(manifest.get("missing", []))
    if MACOS_VISUAL_REVIEW_MISSING not in missing:
        raise RuntimeError(
            "manifest does not identify the pending macOS visual-review attestation"
        )
    readbacks = manifest.get("xmind", {}).get("readbacks", [])
    verified_capture_ids = sorted(
        str(readback.get("capture_id"))
        for readback in readbacks
        if isinstance(readback, dict) and readback.get("verified") is True
    )
    if len(verified_capture_ids) != len(OUTPUT_ROLES):
        raise RuntimeError(
            "both verified XMind readbacks are required before visual attestation"
        )
    manifest["missing"] = [
        item for item in missing if item != MACOS_VISUAL_REVIEW_MISSING
    ]
    manifest["visual_review"] = {
        "platform": "macOS",
        "status": "passed",
        "attested_at": datetime.now(timezone.utc).isoformat(),
        "attestation": MACOS_VISUAL_ATTESTATION,
        "capture_ids": verified_capture_ids,
    }
    eligible = write_validated_manifest(
        manifest_path,
        manifest,
        evidence_class="physical-macos",
        eligible=True,
    )
    print(manifest_path)
    print(
        json.dumps(
            {
                "evidence_class": "physical-macos",
                "release_gate_eligible": eligible,
                "visual_review": manifest["visual_review"]["status"],
            },
            indent=2,
        )
    )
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


def evidence_path(value: str | Path) -> Path:
    path = Path(value).expanduser()
    return path.resolve() if path.is_absolute() else (REPO_ROOT / path).resolve()


def infer_artifact_role(name: str) -> str | None:
    lowered = name.lower()
    if "capability" in lowered:
        return OUTPUT_ROLES[0]
    if "advanced" in lowered:
        return OUTPUT_ROLES[1]
    return None


def normalize_capture_validation(
    raw: object,
    *,
    screenshot_sha256: str,
    source_artifact_sha256: object,
) -> dict[str, Any] | None:
    """Project legacy screenshot validation into the strict release schema."""

    if not isinstance(raw, dict):
        return None
    strict_keys = (
        "status",
        "passed",
        "screenshot_sha256",
        "window",
        "pixels",
        "ocr",
        "source_binding",
    )
    if all(key in raw for key in strict_keys):
        return {key: raw.get(key) for key in strict_keys}

    evidence = raw.get("evidence") if isinstance(raw.get("evidence"), dict) else {}
    overlays = raw.get("overlays") if isinstance(raw.get("overlays"), dict) else {}
    passed = raw.get("passed") is True and raw.get("acceptance_passed") is True
    evidence_passed = (
        evidence.get("passed") is True
        and evidence.get("window_title_verified") is True
        and evidence.get("live_process") is True
        and evidence.get("failures", []) == []
    )
    before = evidence.get("source_fixture_sha256")
    after = evidence.get("actual_source_fixture_sha256")
    unchanged = isinstance(before, str) and before == after
    pixels = raw.get("pixels") if isinstance(raw.get("pixels"), dict) else {"passed": False}
    ocr = raw.get("ocr") if isinstance(raw.get("ocr"), dict) else {"passed": False}
    return {
        "status": "passed" if passed else "failed",
        "passed": passed,
        "screenshot_sha256": screenshot_sha256,
        "window": {
            "passed": passed and evidence_passed,
            "title": evidence.get("window_title"),
            "owner_pid": evidence.get("window_owner_pid"),
            "live_process": evidence.get("live_process"),
            "dpi": evidence.get("dpi"),
            "scale": evidence.get("scale"),
            "evidence": evidence,
            "overlays": overlays,
        },
        "pixels": pixels,
        "ocr": ocr,
        "source_binding": {
            "passed": passed and evidence_passed and unchanged,
            "unchanged": unchanged,
            "sha256_before": before,
            "sha256_after": after,
            "source_artifact_sha256": source_artifact_sha256,
        },
    }


def screenshot_captures(
    *,
    screenshots_dir: Path | None,
    screenshots_manifest: Path | None,
    output_dir: Path,
) -> list[dict[str, Any]]:
    records: list[dict[str, Any]] = []
    screenshots_context: dict[str, Any] = {}
    if screenshots_manifest is not None:
        manifest = read_json(screenshots_manifest)
        screenshots_context = manifest
        raw_captures = manifest.get("captures", [])
        if not isinstance(raw_captures, list):
            raise RuntimeError("screenshots manifest captures must be an array")
    elif screenshots_dir is not None:
        raw_captures = [{"path": str(path)} for path in sorted(screenshots_dir.glob("*.png"))]
    else:
        raw_captures = []

    for index, raw in enumerate(raw_captures):
        if not isinstance(raw, dict) or not raw.get("path"):
            continue
        if screenshots_context.get("schema_version") == 2:
            source = resolve_artifact_relative_evidence(
                screenshots_manifest.parent, raw["path"], label="screenshot path"
            )
        else:
            source = evidence_path(str(raw["path"]))
        if not source.is_file():
            raise FileNotFoundError(source)
        destination = output_dir / f"windows-ui-{index + 1}-{source.name}"
        shutil.copy2(source, destination)
        width, height = png_size(destination)
        artifact_role = raw.get("artifact_role") or infer_artifact_role(source.name)
        role = str(raw.get("role") or "kite-ui")
        if role not in ("kite-ui", "xmind-readback"):
            role = "kite-ui"
        screenshot_sha256 = sha256_file(destination)
        validation = normalize_capture_validation(
            raw.get("validation"),
            screenshot_sha256=screenshot_sha256,
            source_artifact_sha256=raw.get("source_artifact_sha256"),
        )
        evidence = (
            validation.get("window", {}).get("evidence", {})
            if isinstance(validation, dict)
            and isinstance(validation.get("window"), dict)
            else {}
        )
        live_process = raw.get("live_process")
        if live_process is None:
            live_process = evidence.get("live_process")
        provenance_verified = raw.get("provenance_verified")
        if provenance_verified is None:
            provenance_verified = (
                evidence.get("window_title_verified") is True
                and evidence.get("live_process") is True
            )
        record = {
            "id": str(raw.get("id") or f"windows-ui-{index + 1}"),
            "role": role,
            "platform": str(raw.get("platform") or "Windows"),
            "artifact_role": artifact_role,
            "path": portable_path(destination),
            "sha256": screenshot_sha256,
            "width": width,
            "height": height,
            "capture_backend": str(raw.get("capture_backend") or "PrintWindow"),
            "source_artifact_sha256": raw.get("source_artifact_sha256"),
            "xmind_executable_sha256": raw.get("xmind_executable_sha256"),
            "xmind_installer_sha256": raw.get("xmind_installer_sha256"),
            "xmind_version": raw.get("xmind_version"),
            "xmind_build": raw.get("xmind_build"),
            "window_title": raw.get("window_title", evidence.get("window_title")),
            "window_owner_pid": raw.get("window_owner_pid", evidence.get("window_owner_pid")),
            "live_process": live_process,
            "provenance_verified": provenance_verified,
            "dpi": raw.get("dpi", evidence.get("dpi")),
            "scale": raw.get("scale", evidence.get("scale")),
            "capture_class": raw.get("capture_class"),
            "validation_class": raw.get("validation_class"),
            "validation": validation,
        }
        session = raw.get("xmind_session")
        if isinstance(session, dict):
            record["xmind_session"] = {
                key: session.get(key)
                for key in (
                    "mode",
                    "original_window_title",
                    "target_window_title",
                    "restored",
                    "restored_window_title",
                )
            }
        records.append(record)
    return records


def xmind_capture_provenance_passed(capture: dict[str, Any]) -> bool:
    validation = capture.get("validation")
    if not isinstance(validation, dict):
        return False
    if validation.get("status") != "passed" or validation.get("passed") is not True:
        return False
    if validation.get("screenshot_sha256") != capture.get("sha256"):
        return False
    overlays = validation.get("overlays")
    if not isinstance(overlays, dict):
        window = validation.get("window")
        overlays = window.get("overlays") if isinstance(window, dict) else None
    if not isinstance(overlays, dict) or overlays.get("passed") is not True:
        return False
    if overlays.get("operator_attested") is not True:
        return False
    if overlays.get("found_terms") not in (None, []):
        return False
    if overlays.get("attestation") != XMIND_OVERLAY_ATTESTATION:
        return False
    session = capture.get("xmind_session")
    if not isinstance(session, dict) or session.get("restored") is not True:
        return False
    if session.get("mode") not in ("existing-window-tab", "new-window"):
        return False
    if session.get("mode") == "existing-window-tab" and not session.get(
        "original_window_title"
    ):
        return False
    if "xmind-readback-" not in str(session.get("target_window_title", "")):
        return False
    return (
        capture.get("capture_class") == "physical"
        and capture.get("validation_class") == "acceptance"
    )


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
    kite_version = kite_manifest_version(kite_exe)
    core_binary = core_acceptance_binary(build=args.build_core)
    capability_fixture = (REPO_ROOT / CAPABILITY_FIXTURE).resolve()
    advanced_fixture = (REPO_ROOT / ADVANCED_FIXTURE).resolve()
    if args.reuse_core:
        capability_core = read_json(output_dir / "core/capability.core.json")
        advanced_core = read_json(output_dir / "core/advanced.core.json")
        if capability_core.get("status") != "passed":
            raise RuntimeError("reused capability Core evidence did not pass")
        if advanced_core.get("status") != "passed":
            raise RuntimeError("reused advanced-object Core evidence did not pass")
        if capability_core.get("fixture", {}).get("sha256") != sha256_file(
            capability_fixture
        ):
            raise RuntimeError("reused capability Core evidence belongs to another fixture")
        if advanced_core.get("fixture", {}).get("sha256") != sha256_file(
            advanced_fixture
        ):
            raise RuntimeError("reused advanced Core evidence belongs to another fixture")
    else:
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
    capability_output = output_artifact_record(
        capability_core,
        role=OUTPUT_ROLES[0],
        fixture_role="capability",
        output_dir=output_dir,
    )
    advanced_output = output_artifact_record(
        advanced_core,
        role=OUTPUT_ROLES[1],
        fixture_role="advanced-objects",
        output_dir=output_dir,
    )
    outputs = [capability_output, advanced_output]
    output_by_role = {output["role"]: output for output in outputs}
    screenshots_manifest_path = (
        Path(args.screenshots_manifest).expanduser().resolve()
        if args.screenshots_manifest
        else None
    )
    screenshots_context = (
        read_json(screenshots_manifest_path)
        if screenshots_manifest_path is not None
        else {}
    )
    screenshot_manifest_accepted = bool(
        screenshots_manifest_path is not None
        and screenshots_context.get("acceptance_validated") is True
        and screenshots_context.get("validation", {}).get("accepted") is True
    )
    captures = screenshot_captures(
        screenshots_dir=Path(args.screenshots_dir).expanduser()
        if args.screenshots_dir
        else None,
        screenshots_manifest=screenshots_manifest_path,
        output_dir=output_dir,
    )
    readbacks: list[dict[str, Any]] = []
    readback_roles: set[str] = set()
    capture_session_restored = True
    for capture in captures:
        role = capture.get("artifact_role")
        if capture.get("role") != "xmind-readback" or role not in OUTPUT_ROLES:
            continue
        output = output_by_role[str(role)]
        if capture.get("source_artifact_sha256") != output["sha256"]:
            raise RuntimeError(f"XMind screenshot {capture['id']} references the wrong output")
        verified = screenshot_manifest_accepted and xmind_capture_provenance_passed(capture)
        session = capture.get("xmind_session")
        if not isinstance(session, dict) or session.get("restored") is not True:
            capture_session_restored = False
        if str(role) not in readback_roles:
            readbacks.append(
                {
                    "capture_id": capture["id"],
                    "artifact_role": role,
                    "source_artifact_sha256": output["sha256"],
                    "status": "passed" if verified else "blocked",
                    "verified": verified,
                }
            )
            readback_roles.add(str(role))
    xmind_screenshots = list(args.xmind_readback or []) + list(args.xmind_screenshot or [])
    for index, screenshot in enumerate(xmind_screenshots, 1):
        if "=" in screenshot:
            artifact_role, path = parse_role_path(screenshot)
        else:
            artifact_role = OUTPUT_ROLES[min(index - 1, len(OUTPUT_ROLES) - 1)]
            path = Path(screenshot)
        if artifact_role in readback_roles:
            continue
        output = output_by_role[artifact_role]
        capture, readback = xmind_readback_record(
            output_dir=output_dir,
            artifact_role=artifact_role,
            source_artifact_sha256=output["sha256"],
            screenshot=path,
            index=index,
            capture_backend="PrintWindow",
            platform_name="Windows",
        )
        readback["status"] = "blocked"
        readback["verified"] = False
        captures.append(capture)
        readbacks.append(readback)
        readback_roles.add(artifact_role)
        capture_session_restored = False

    xmind: dict[str, Any]
    xmind_missing: list[str] = []
    verified_readback_roles = {
        str(row.get("artifact_role"))
        for row in readbacks
        if row.get("status") == "passed" and row.get("verified") is True
    }
    if (
        args.xmind_exe
        and args.xmind_installer
        and args.xmind_version
        and args.xmind_build
        and args.xmind_overlay_attestation
        and verified_readback_roles == set(OUTPUT_ROLES)
        and capture_session_restored
        and screenshot_manifest_accepted
    ):
        xmind = windows_xmind_evidence(
            Path(args.xmind_exe),
            installer=Path(args.xmind_installer),
            version=args.xmind_version,
            build=args.xmind_build,
            overlay_attestation=args.xmind_overlay_attestation,
            capture_session_restored=capture_session_restored,
            readbacks=readbacks,
        )
    else:
        xmind = {
            "platform": "windows",
            "evidence_available": False,
            "version": args.xmind_version or None,
            "build": args.xmind_build or None,
            "executable": None,
            "installer": xmind_installer_identity(
                Path(args.xmind_installer) if args.xmind_installer else None
            ),
            "overlay_attestation": args.xmind_overlay_attestation or None,
            "quick_start_overlay_dismissed": False,
            "capture_session_restored": False,
            "readbacks": readbacks,
        }
        xmind_missing.append(
            "Windows XMind executable/installer/version/overlay/session evidence"
        )
    xmind_executable_hash = (xmind.get("executable") or {}).get("sha256")
    xmind_installer_hash = (xmind.get("installer") or {}).get("sha256")
    for capture in captures:
        if capture.get("role") == "xmind-readback":
            capture["xmind_executable_sha256"] = xmind_executable_hash
            capture["xmind_installer_sha256"] = xmind_installer_hash
            capture["xmind_version"] = xmind.get("version")
            capture["xmind_build"] = xmind.get("build")

    advanced_counts = advanced_core["advanced_objects"]
    all_advanced = advanced_objects_passed(advanced_counts)
    core_evidence = core_evidence_record("physical-windows", capability_core, advanced_core)
    kite_sha256 = sha256_file(kite_exe)
    if args.native_ui_evidence:
        native_ui_evidence = load_native_ui_evidence(
            evidence_path(args.native_ui_evidence),
            expected_class="physical-windows",
            expected_source="windows-gpui",
            kite_sha256=kite_sha256,
            output_roles=[output["role"] for output in outputs],
        )
    else:
        native_ui_evidence = blocked_native_ui_evidence(
            evidence_class="physical-windows",
            evidence_source="windows-gpui",
            kite_sha256=kite_sha256,
            output_roles=[output["role"] for output in outputs],
        )

    missing: list[str] = []
    if not captures:
        missing.append("physical Windows Kite editor screenshot(s)")
    ui_roles = {
        capture.get("artifact_role")
        for capture in captures
        if capture.get("role") == "kite-ui"
    }
    for role in OUTPUT_ROLES:
        if role not in ui_roles:
            missing.append(f"native Windows UI screenshot for {role}")
    if native_ui_evidence.get("status") != "passed":
        missing.append("explicit native Windows UI interaction evidence")
    if not screenshot_manifest_accepted:
        missing.append("accepted Windows screenshot manifest")
    if not xmind["evidence_available"]:
        missing.extend(xmind_missing)
    if xmind.get("capture_session_restored") is not True:
        missing.append("XMind temporary readback tab restoration evidence")
    for role in OUTPUT_ROLES:
        if not any(readback["artifact_role"] == role for readback in readbacks):
            missing.append(f"XMind 27.01 Windows readback for {role}")
    if not all_advanced:
        missing.append("all required advanced objects in the advanced fixture")
    if core_evidence.get("status") != "passed":
        missing.append("Rust Core acceptance")

    baseline = read_json(REPO_ROOT / CANONICAL_BASELINE)
    expected_capability_hash = baseline["capability"]["canonical_sha256"]
    expected_advanced_hash = baseline["advanced_objects"]["canonical_sha256"]
    capability_hash = core_evidence["canonical_capability_sha256"]
    advanced_hash = core_evidence["canonical_advanced_objects_sha256"]
    if capability_hash != expected_capability_hash:
        raise RuntimeError("Windows capability canonical hash differs from the committed baseline")
    if advanced_hash != expected_advanced_hash:
        raise RuntimeError("Windows advanced canonical hash differs from the committed baseline")

    manifest = {
        "schema_version": 3,
        "evidence_class": "physical-windows",
        "release_gate_eligible": False,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "git": git_info(REPO_ROOT),
        "environment": environment,
        "artifacts": {
            "kite": {
                "path": portable_path(kite_exe),
                "sha256": kite_sha256,
                "build_profile": args.build_profile,
                "version": kite_version,
            },
            "core_acceptance": {
                "path": portable_path(core_binary),
                "sha256": sha256_file(core_binary),
            },
            "outputs": outputs,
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
        "core_evidence": core_evidence,
        "native_ui_evidence": native_ui_evidence,
        "round_trip": {
            "status": capability_core["round_trip"]["status"],
            "entries_preserved": capability_core["round_trip"]["entries_preserved"],
            "canonical_restored": capability_core["round_trip"]["canonical_restored"],
            "working_copy_sha256": capability_core["working_copy"]["sha256"],
        },
        "canonical_parity": {
            "capability_sha256": capability_hash,
            "advanced_objects_sha256": advanced_hash,
            "rust_swift_equal": None,
            "windows_macos_expected_equal": None,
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
    eligible = write_validated_manifest(
        manifest_path,
        manifest,
        evidence_class="physical-windows",
        eligible=not missing,
    )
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
    return 0 if eligible else 2


def _verify_file_record(
    record: Any,
    label: str,
    failures: list[str],
    *,
    require_zip: bool = False,
) -> Path | None:
    if not isinstance(record, dict):
        failures.append(f"{label}: record must be an object")
        return None
    path_value = record.get("path")
    if not path_value:
        failures.append(f"{label}: path is required")
        return None
    path = evidence_path(str(path_value))
    if not path.is_file():
        failures.append(f"{label}: file is missing: {path_value}")
        return None
    expected_hash = record.get("sha256")
    actual_hash = sha256_file(path)
    if actual_hash != expected_hash:
        failures.append(f"{label}: sha256 mismatch: {path_value}")
    if require_zip and not zipfile.is_zipfile(path):
        failures.append(f"{label}: not an XMind ZIP: {path_value}")
    return path


def validate_manifest(
    path: Path,
    expected_class: str,
    *,
    require_eligible: bool = True,
) -> dict[str, Any]:
    manifest = read_json(path)
    failures: list[str] = []
    if not isinstance(manifest, dict):
        return {
            "path": path.as_posix(),
            "failures": ["manifest root must be an object"],
            "manifest": {},
        }

    failures.extend(validate_schema_file(manifest, REPO_ROOT / MANIFEST_SCHEMA))
    if manifest.get("schema_version") != 3:
        failures.append("schema_version must be 3")
    if manifest.get("evidence_class") != expected_class:
        failures.append(f"evidence_class must be {expected_class}")
    if require_eligible and manifest.get("release_gate_eligible") is not True:
        failures.append("release_gate_eligible must be true")
    if manifest.get("release_gate_eligible") is True and manifest.get("missing"):
        failures.append("release_gate_eligible cannot be true while missing is non-empty")

    environment = manifest.get("environment", {})
    expected_os = "Windows" if expected_class.endswith("windows") else "macOS"
    if environment.get("os") != expected_os:
        failures.append(f"environment.os must be {expected_os}")
    if environment.get("hosted_runner") is not False:
        failures.append("hosted_runner must be false")
    if environment.get("virtual_machine") is not False:
        failures.append("virtual_machine must be false")
    if not environment.get("os_build"):
        failures.append("os_build is required")
    if environment.get("physical_attestation") != PHYSICAL_ATTESTATION:
        failures.append("physical_attestation must use the required statement")
    if expected_class == "physical-macos" and environment.get("hypervisor_marker") != "0":
        failures.append("physical macOS requires kern.hv_vmm_present=0")
    if expected_class == "physical-windows" and not environment.get("bios_serial_sha256"):
        failures.append("physical Windows requires hashed BIOS serial evidence")
    git = manifest.get("git", {})
    if require_eligible and git.get("working_tree") is not False:
        failures.append("release evidence must be collected from a clean working tree")

    schema_version = manifest.get("schema_version")
    if schema_version != 3:
        return {"path": path.as_posix(), "failures": failures, "manifest": manifest}

    artifacts = manifest.get("artifacts", {})
    _verify_file_record(artifacts.get("kite"), "artifacts.kite", failures)
    _verify_file_record(
        artifacts.get("core_acceptance"), "artifacts.core_acceptance", failures
    )
    outputs = artifacts.get("outputs", [])
    output_by_role: dict[str, dict[str, Any]] = {}
    if not isinstance(outputs, list):
        failures.append("artifacts.outputs must be an array")
        outputs = []
    for index, output in enumerate(outputs):
        output_path = _verify_file_record(
            output, f"artifacts.outputs[{index}]", failures, require_zip=True
        )
        if not isinstance(output, dict):
            continue
        role = output.get("role")
        if role in output_by_role:
            failures.append(f"duplicate output artifact role: {role}")
        if role in OUTPUT_ROLES:
            output_by_role[str(role)] = output
        fixture_role = output.get("fixture_role")
        fixture_sha = output.get("source_fixture_sha256")
        if not isinstance(fixture_sha, str) or len(fixture_sha) != 64:
            failures.append(f"artifacts.outputs[{index}]: source_fixture_sha256 is invalid")
        if output_path is not None and fixture_role not in ("capability", "advanced-objects"):
            failures.append(f"artifacts.outputs[{index}]: fixture_role is invalid")
    for role in OUTPUT_ROLES:
        if role not in output_by_role:
            failures.append(f"missing Kite-written output artifact: {role}")

    fixture_by_role: dict[str, dict[str, Any]] = {}
    fixtures = manifest.get("fixtures", [])
    if not isinstance(fixtures, list):
        failures.append("fixtures must be an array")
        fixtures = []
    for index, fixture in enumerate(fixtures):
        _verify_file_record(fixture, f"fixtures[{index}]", failures)
        if not isinstance(fixture, dict):
            continue
        role = fixture.get("role")
        if role in fixture_by_role:
            failures.append(f"duplicate fixture role: {role}")
        if role in ("capability", "advanced-objects"):
            fixture_by_role[str(role)] = fixture
        if int(fixture.get("topics", 0)) <= 0:
            failures.append(f"fixtures[{index}]: topics must be positive")
    for role in ("capability", "advanced-objects"):
        if role not in fixture_by_role:
            failures.append(f"missing fixture role: {role}")

    for role, output in output_by_role.items():
        fixture_role = output.get("fixture_role")
        fixture = fixture_by_role.get(str(fixture_role))
        if fixture and output.get("source_fixture_sha256") != fixture.get("sha256"):
            failures.append(f"output {role} was not produced from its declared fixture")

    core = manifest.get("core_evidence", {})
    if core.get("kind") != "rust-core":
        failures.append("core_evidence.kind must be rust-core")
    if core.get("evidence_class") != expected_class:
        failures.append("core_evidence.evidence_class must match the manifest")
    if core.get("status") != "passed":
        failures.append("core_evidence.status must be passed")
    core_operations = core.get("operations", {})
    for operation in REQUIRED_OPERATIONS:
        if core_operations.get(operation, {}).get("status") != "passed":
            failures.append(f"core operation {operation} did not pass")
    core_advanced = core.get("advanced_objects", {})
    if core_advanced.get("status") != "passed":
        failures.append("core advanced_objects.status must be passed")
    for key in REQUIRED_ADVANCED_OBJECTS:
        if int(core_advanced.get(key, 0)) <= 0:
            failures.append(f"core advanced object {key} is missing")

    round_trip = manifest.get("round_trip", {})
    if round_trip.get("status") != "passed":
        failures.append("round trip did not pass")
    if round_trip.get("entries_preserved") is not True:
        failures.append("round trip did not preserve ZIP entries")
    if round_trip.get("canonical_restored") is not True:
        failures.append("round trip did not restore the canonical tree")

    baseline_path = REPO_ROOT / CANONICAL_BASELINE
    if not baseline_path.is_file():
        failures.append(f"canonical baseline is missing: {CANONICAL_BASELINE}")
        baseline = {}
    else:
        baseline = read_json(baseline_path)
    canonical = manifest.get("canonical_parity", {})
    capability_hash = canonical.get("capability_sha256")
    advanced_hash = canonical.get("advanced_objects_sha256")
    expected_capability_hash = baseline.get("capability", {}).get("canonical_sha256")
    expected_advanced_hash = baseline.get("advanced_objects", {}).get("canonical_sha256")
    if capability_hash != expected_capability_hash:
        failures.append("capability canonical hash differs from the committed baseline")
    if advanced_hash != expected_advanced_hash:
        failures.append("advanced canonical hash differs from the committed baseline")
    if core.get("canonical_capability_sha256") != capability_hash:
        failures.append("core capability hash differs from canonical_parity")
    if core.get("canonical_advanced_objects_sha256") != advanced_hash:
        failures.append("core advanced-object hash differs from canonical_parity")

    captures = manifest.get("captures", [])
    capture_by_id: dict[str, dict[str, Any]] = {}
    capture_hashes: dict[str, str] = {}
    if not isinstance(captures, list):
        failures.append("captures must be an array")
        captures = []
    for index, capture in enumerate(captures):
        capture_path = _verify_file_record(
            capture, f"captures[{index}]", failures
        )
        if not isinstance(capture, dict):
            continue
        capture_id = capture.get("id")
        if not isinstance(capture_id, str) or not capture_id:
            failures.append(f"captures[{index}]: id is required")
            continue
        if capture_id in capture_by_id:
            failures.append(f"duplicate capture id: {capture_id}")
        capture_by_id[capture_id] = capture
        expected_capture_platform = expected_os
        if capture.get("platform") != expected_capture_platform:
            failures.append(
                f"capture {capture_id} platform must be {expected_capture_platform}"
            )
        digest = capture.get("sha256")
        if digest in capture_hashes:
            failures.append(
                f"capture screenshot reused by {capture_hashes[digest]} and {capture_id}"
            )
        elif isinstance(digest, str):
            capture_hashes[digest] = capture_id
        if capture_path is not None:
            try:
                if png_size(capture_path) != (capture.get("width"), capture.get("height")):
                    failures.append(f"capture dimensions mismatch: {capture.get('path')}")
            except (OSError, ValueError) as error:
                failures.append(f"capture is not a readable PNG: {capture.get('path')}: {error}")
    if not captures:
        failures.append("at least one capture is required")

    native = manifest.get("native_ui_evidence", {})
    expected_source = "windows-gpui" if expected_os == "Windows" else "macos-swiftui"
    expected_observed_via = "gpui-interaction" if expected_os == "Windows" else "swiftui-interaction"
    if native.get("kind") != "native-ui":
        failures.append("native_ui_evidence.kind must be native-ui")
    if native.get("evidence_class") != expected_class:
        failures.append("native UI evidence class does not match the manifest")
    if native.get("evidence_source") != expected_source:
        failures.append("native UI evidence was not produced by the platform-native editor")
    if native.get("kite_sha256") != artifacts.get("kite", {}).get("sha256"):
        failures.append("native UI evidence does not belong to the manifest Kite executable")
    if set(native.get("output_roles", [])) != set(OUTPUT_ROLES):
        failures.append("native UI evidence does not cover both Kite-written outputs")

    native_passed = native.get("status") == "passed"
    if require_eligible and not native_passed:
        failures.append("native_ui_evidence.status must be passed for release")
    if native_passed:
        if native.get("operator_attestation") != NATIVE_UI_ATTESTATION:
            failures.append("native UI evidence lacks the required native-interaction attestation")
        recorded = native.get("recorded_evidence")
        if not isinstance(recorded, dict):
            failures.append("native UI evidence record is missing")
        else:
            recorded_path = _verify_file_record(
                recorded, "native_ui_evidence.recorded_evidence", failures
            )
            if recorded_path is not None:
                try:
                    recorded_value = read_json(recorded_path)
                except (OSError, json.JSONDecodeError) as error:
                    failures.append(f"native UI evidence record is unreadable: {error}")
                else:
                    if recorded_value.get("schema_version") != 1:
                        failures.append(
                            "native UI evidence record schema_version must be 1"
                        )
                    for key in (
                        "evidence_class",
                        "evidence_source",
                        "status",
                        "captured_at",
                        "operator_attestation",
                        "kite_sha256",
                        "output_roles",
                        "operations",
                    ):
                        if recorded_value.get(key) != native.get(key):
                            failures.append(
                                f"native UI evidence record differs from manifest field {key}"
                            )
        native_operations = native.get("operations", {})
        referenced_ui_captures: set[str] = set()
        for operation in (*REQUIRED_OPERATIONS, "advanced_objects"):
            row = native_operations.get(operation, {})
            if row.get("status") != "passed":
                failures.append(f"native UI operation {operation} did not pass")
            if row.get("observed_via") != expected_observed_via:
                failures.append(f"native UI operation {operation} used the wrong observation channel")
            capture_ids = row.get("capture_ids", [])
            if not capture_ids:
                failures.append(f"native UI operation {operation} has no capture evidence")
            operation_roles = set(row.get("artifact_roles", []))
            if not operation_roles or not operation_roles.issubset(set(OUTPUT_ROLES)):
                failures.append(f"native UI operation {operation} has invalid artifact roles")
            for capture_id in capture_ids:
                capture = capture_by_id.get(capture_id)
                if capture is None:
                    failures.append(f"native UI operation {operation} references missing capture {capture_id}")
                    continue
                if capture.get("role") != "kite-ui":
                    failures.append(f"native UI operation {operation} references non-UI capture {capture_id}")
                referenced_ui_captures.add(capture_id)
                if capture.get("artifact_role") not in operation_roles:
                    failures.append(
                        f"native UI operation {operation} capture {capture_id} has the wrong artifact role"
                    )
        advanced_row = native_operations.get("advanced_objects", {})
        if advanced_row.get("artifact_roles") != [OUTPUT_ROLES[1]]:
            failures.append("native UI advanced_objects must use the advanced output artifact")
        if require_eligible and len(referenced_ui_captures) < 2:
            failures.append("native UI evidence must reference both capability and advanced screenshots")

    xmind = manifest.get("xmind", {})
    xmind_platform = "windows" if expected_os == "Windows" else "macOS"
    if xmind.get("platform") != xmind_platform:
        failures.append(f"XMind evidence platform must be {xmind_platform}")
    if xmind.get("evidence_available") is True:
        expected_xmind_build = (
            XMIND_WINDOWS_BUILD if xmind_platform == "windows" else XMIND_MACOS_BUILD
        )
        if (
            xmind.get("version") != XMIND_VERSION
            or xmind.get("build") != expected_xmind_build
        ):
            failures.append(
                "XMind version/build mismatch: expected "
                f"{XMIND_VERSION} ({expected_xmind_build})"
            )
        if xmind_platform == "windows":
            executable = xmind.get("executable")
            _verify_file_record(executable, "xmind.executable", failures)
            if (
                isinstance(executable, dict)
                and executable.get("sha256") != XMIND_WINDOWS_SHA256
            ):
                failures.append("XMind Windows executable SHA-256 mismatch")
            installer = xmind.get("installer")
            if not isinstance(installer, dict):
                failures.append("XMind Windows installer identity is missing")
            else:
                if installer.get("sha256") != XMIND_WINDOWS_INSTALLER_SHA256:
                    failures.append("XMind Windows installer SHA-256 mismatch")
                if installer.get("normalized_version") != XMIND_VERSION:
                    failures.append("XMind Windows installer version mismatch")
                if installer.get("build") != XMIND_WINDOWS_BUILD:
                    failures.append("XMind Windows installer build mismatch")
                if installer.get("matches_required") is not True:
                    failures.append("XMind Windows installer identity is not pinned")
            if xmind.get("overlay_attestation") != XMIND_OVERLAY_ATTESTATION:
                failures.append("XMind Windows overlay attestation is missing or wrong")
            if xmind.get("quick_start_overlay_dismissed") is not True:
                failures.append("XMind Windows overlay was not dismissed")
            if xmind.get("capture_session_restored") is not True:
                failures.append("XMind Windows temporary readback tab was not restored")
        else:
            if xmind.get("dmg_sha256") != XMIND_DMG_SHA256:
                failures.append("XMind DMG hash mismatch")
            if xmind.get("app_sha256") != XMIND_APP_SHA256:
                failures.append("XMind app hash mismatch")
    elif require_eligible:
        failures.append("XMind executable/hash/version evidence is missing")
    elif xmind_platform == "windows" and xmind.get("executable") is None:
        pass

    readbacks = xmind.get("readbacks", [])
    if not isinstance(readbacks, list):
        failures.append("xmind.readbacks must be an array")
        readbacks = []
    readback_roles: set[str] = set()
    readback_role_counts: dict[str, int] = {}
    xmind_executable_hash = (
        xmind.get("executable", {}).get("sha256")
        if xmind_platform == "windows" and isinstance(xmind.get("executable"), dict)
        else xmind.get("app_sha256")
    )
    if xmind.get("evidence_available") is True:
        for capture in captures:
            if not isinstance(capture, dict) or capture.get("role") != "xmind-readback":
                continue
            if capture.get("xmind_executable_sha256") != xmind_executable_hash:
                failures.append(
                    f"XMind capture {capture.get('id')} is not tied to the declared XMind executable"
                )
            if capture.get("xmind_version") != xmind.get("version"):
                failures.append(
                    f"XMind capture {capture.get('id')} has the wrong XMind version"
                )
            if capture.get("xmind_build") != xmind.get("build"):
                failures.append(
                    f"XMind capture {capture.get('id')} has the wrong XMind build"
                )
            if xmind_platform == "windows":
                installer = xmind.get("installer", {})
                if capture.get("xmind_installer_sha256") != installer.get("sha256"):
                    failures.append(
                        f"XMind capture {capture.get('id')} is not tied to the pinned installer"
                    )
                if not xmind_capture_provenance_passed(capture):
                    failures.append(
                        f"XMind capture {capture.get('id')} lacks verified overlay/session provenance"
                    )
    for index, readback in enumerate(readbacks):
        if not isinstance(readback, dict):
            failures.append(f"xmind.readbacks[{index}] must be an object")
            continue
        role = readback.get("artifact_role")
        readback_roles.add(str(role))
        readback_role_counts[str(role)] = readback_role_counts.get(str(role), 0) + 1
        output = output_by_role.get(str(role))
        if output is None:
            failures.append(f"XMind readback references unknown output role: {role}")
        if readback.get("source_artifact_sha256") != (output or {}).get("sha256"):
            failures.append(f"XMind readback {role} is not tied to the Kite-written output hash")
        capture = capture_by_id.get(str(readback.get("capture_id")))
        if capture is None:
            failures.append(f"XMind readback {role} references a missing capture")
        else:
            if capture.get("role") != "xmind-readback":
                failures.append(f"XMind readback {role} references a non-XMind capture")
            if capture.get("artifact_role") != role:
                failures.append(f"XMind readback {role} capture has the wrong artifact role")
            if capture.get("source_artifact_sha256") != (output or {}).get("sha256"):
                failures.append(f"XMind readback {role} capture is not tied to the output hash")
            if expected_class == "physical-macos" and require_eligible:
                if capture.get("capture_backend") != "screencapture -l":
                    failures.append(
                        f"XMind readback {role} did not use screencapture -l"
                    )
                if capture.get("live_process") is not True:
                    failures.append(
                        f"XMind readback {role} is not tied to a live process"
                    )
                if capture.get("provenance_verified") is not True:
                    failures.append(
                        f"XMind readback {role} has no verified window provenance"
                    )
                if capture.get("window_owner_pid") is None:
                    failures.append(
                        f"XMind readback {role} has no live window owner PID"
                    )
                validation = capture.get("validation")
                if not isinstance(validation, dict):
                    failures.append(
                        f"XMind readback {role} has no screenshot validation record"
                    )
                else:
                    if (
                        validation.get("status") != "passed"
                        or validation.get("passed") is not True
                    ):
                        failures.append(
                            f"XMind readback {role} screenshot validation did not pass"
                        )
                    if validation.get("screenshot_sha256") != capture.get("sha256"):
                        failures.append(
                            f"XMind readback {role} validation has the wrong screenshot hash"
                        )
                    window = validation.get("window", {})
                    pixels = validation.get("pixels", {})
                    ocr = validation.get("ocr", {})
                    source_binding = validation.get("source_binding", {})
                    if not isinstance(window, dict) or window.get("passed") is not True:
                        failures.append(
                            f"XMind readback {role} live-window validation did not pass"
                        )
                    if not isinstance(pixels, dict) or pixels.get("passed") is not True:
                        failures.append(
                            f"XMind readback {role} pixel validation did not pass"
                        )
                    if not isinstance(ocr, dict) or ocr.get("passed") is not True:
                        failures.append(
                            f"XMind readback {role} OCR validation did not pass"
                        )
                    if (
                        not isinstance(source_binding, dict)
                        or source_binding.get("passed") is not True
                        or source_binding.get("unchanged") is not True
                        or source_binding.get("sha256_before") != (output or {}).get("sha256")
                        or source_binding.get("sha256_after") != (output or {}).get("sha256")
                    ):
                        failures.append(
                            f"XMind readback {role} is not bound to an unchanged Kite output"
                        )
        if readback.get("status") != "passed" or readback.get("verified") is not True:
            failures.append(f"XMind readback {role} is not verified")
    for role, count in readback_role_counts.items():
        if count != 1:
            failures.append(f"XMind readback role {role} must appear exactly once")
    if require_eligible:
        for role in OUTPUT_ROLES:
            if role not in readback_roles:
                failures.append(f"missing XMind readback for Kite-written output {role}")

    readback_capture_ids = {
        str(readback.get("capture_id"))
        for readback in readbacks
        if isinstance(readback, dict) and readback.get("capture_id")
    }

    if require_eligible and not xmind.get("quick_start_overlay_dismissed"):
        failures.append("XMind first-run/quick-start overlay is not verified as dismissed")

    if expected_class == "physical-macos" and require_eligible:
        visual_review = manifest.get("visual_review", {})
        if not isinstance(visual_review, dict):
            failures.append("macOS visual review record is missing")
        else:
            if visual_review.get("platform") != "macOS":
                failures.append("macOS visual review has the wrong platform")
            if visual_review.get("status") != "passed":
                failures.append("macOS visual review did not pass")
            if visual_review.get("attestation") != MACOS_VISUAL_ATTESTATION:
                failures.append("macOS visual review attestation is missing or incorrect")
            if set(visual_review.get("capture_ids", [])) != readback_capture_ids:
                failures.append("macOS visual review does not cover both XMind readbacks")

    if require_eligible and manifest.get("missing"):
        failures.append(f"manifest still reports missing evidence: {manifest['missing']}")

    return {"path": path.as_posix(), "failures": failures, "manifest": manifest}


def validate_command(args: argparse.Namespace) -> int:
    mac_path = Path(args.macos_manifest).expanduser().resolve()
    windows_path = Path(args.windows_manifest).expanduser().resolve()
    mac = validate_manifest(mac_path, "physical-macos", require_eligible=True)
    windows = validate_manifest(windows_path, "physical-windows", require_eligible=True)
    failures = mac["failures"] + windows["failures"]
    mac_manifest = mac["manifest"]
    windows_manifest = windows["manifest"]
    mac_hash = mac_manifest.get("canonical_parity", {}).get("capability_sha256")
    win_hash = windows_manifest.get("canonical_parity", {}).get("capability_sha256")
    mac_advanced = mac_manifest.get("canonical_parity", {}).get(
        "advanced_objects_sha256"
    )
    win_advanced = windows_manifest.get("canonical_parity", {}).get(
        "advanced_objects_sha256"
    )
    if mac_hash != win_hash:
        failures.append("capability canonical hash differs between physical macOS and Windows")
    if mac_advanced != win_advanced:
        failures.append("advanced canonical hash differs between physical macOS and Windows")
    if mac_manifest.get("native_ui_evidence", {}).get("evidence_source") != "macos-swiftui":
        failures.append("macOS manifest lacks SwiftUI native UI evidence")
    if windows_manifest.get("native_ui_evidence", {}).get("evidence_source") != "windows-gpui":
        failures.append("Windows manifest lacks GPUI native UI evidence")
    if mac_manifest.get("xmind", {}).get("platform") != "macOS":
        failures.append("macOS manifest has non-macOS XMind evidence")
    if windows_manifest.get("xmind", {}).get("platform") != "windows":
        failures.append("Windows manifest has non-Windows XMind evidence")
    mac_kite_hash = mac_manifest.get("artifacts", {}).get("kite", {}).get("sha256")
    windows_kite_hash = windows_manifest.get("artifacts", {}).get("kite", {}).get(
        "sha256"
    )
    if mac_kite_hash == windows_kite_hash:
        failures.append("macOS and Windows manifests reuse the same Kite executable hash")
    mac_core_hash = mac_manifest.get("artifacts", {}).get("core_acceptance", {}).get(
        "sha256"
    )
    windows_core_hash = windows_manifest.get("artifacts", {}).get(
        "core_acceptance", {}
    ).get("sha256")
    if mac_core_hash == windows_core_hash:
        failures.append("macOS and Windows manifests reuse the same Core executable hash")
    if mac_manifest.get("canonical_parity", {}).get("rust_swift_equal") is not True:
        failures.append("macOS Swift/Rust canonical equality is not verified")
    mac_capture_hashes = {
        capture.get("sha256")
        for capture in mac_manifest.get("captures", [])
        if isinstance(capture, dict) and capture.get("sha256")
    }
    windows_capture_hashes = {
        capture.get("sha256")
        for capture in windows_manifest.get("captures", [])
        if isinstance(capture, dict) and capture.get("sha256")
    }
    reused_capture_hashes = sorted(mac_capture_hashes & windows_capture_hashes)
    if reused_capture_hashes:
        failures.append(
            "capture screenshots were reused across physical macOS and Windows manifests: "
            + ", ".join(reused_capture_hashes)
        )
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
        "schema_version": 2,
        "kind": "mindmap-release-gate-validation",
        "status": "passed" if not failures else "failed",
        "macos_manifest": mac["path"],
        "windows_manifest": windows["path"],
        "canonical_capability_sha256": mac_hash,
        "canonical_advanced_sha256": mac_advanced,
        "native_ui_evidence": {
            "macos": mac_manifest.get("native_ui_evidence", {}).get("evidence_source"),
            "windows": windows_manifest.get("native_ui_evidence", {}).get(
                "evidence_source"
            ),
        },
        "xmind_platforms": {
            "macos": mac_manifest.get("xmind", {}).get("platform"),
            "windows": windows_manifest.get("xmind", {}).get("platform"),
        },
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
    macos.add_argument("--xmind-app")
    macos.add_argument(
        "--capture-xmind",
        action="store_true",
        help="Launch the pinned installed XMind app for both readbacks.",
    )
    macos.add_argument(
        "--xmind-screenshot",
        action="append",
        metavar="ROLE=PATH",
        help="Diagnostic-only XMind screenshot; it cannot become release eligible.",
    )
    macos.add_argument("--xmind-capture-backend", default="screencapture -l")
    macos.add_argument("--keep-intermediates", action="store_true")
    macos.set_defaults(func=macos_command)

    finalize_macos = subparsers.add_parser(
        "finalize-macos",
        help="apply post-review attestation to a captured physical macOS manifest",
    )
    finalize_macos.add_argument("--manifest", required=True)
    finalize_macos.add_argument(
        "--visual-review-attestation",
        required=True,
        help="Exact attestation after manually reviewing both XMind readbacks.",
    )
    finalize_macos.set_defaults(func=finalize_macos_command)

    windows = subparsers.add_parser("windows", help="collect physical Windows evidence")
    windows.add_argument("--kite-exe", required=True)
    windows.add_argument("--output", default="target/mindmap-acceptance/windows-release")
    windows.add_argument("--build-core", action="store_true")
    windows.add_argument(
        "--reuse-core",
        action="store_true",
        help="Use the Core reports already written by the physical wrapper.",
    )
    windows.add_argument("--build-profile", default="release")
    windows.add_argument("--screenshots-dir")
    windows.add_argument("--screenshots-manifest")
    windows.add_argument("--native-ui-evidence")
    windows.add_argument("--xmind-exe")
    windows.add_argument("--xmind-installer")
    windows.add_argument("--xmind-version")
    windows.add_argument("--xmind-build")
    windows.add_argument("--xmind-overlay-attestation")
    windows.add_argument(
        "--xmind-readback",
        action="append",
        metavar="ROLE=PATH",
        help="Bind an XMind screenshot to a Kite-written output role.",
    )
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
