#!/usr/bin/env python3
"""Capture diagnostic or acceptance-grade Kite Mindmap evidence on Windows.

``capture_class`` records where evidence came from (``ci``, ``hosted`` or
``physical``). ``validation_class`` records what the run attempted
(``diagnostic`` or ``acceptance``). Diagnostic output is useful for inspection
but can never set ``acceptance_validated`` or ``release_gate_eligible``.

Acceptance requires every capture, OCR title/marker checks, exact XMind
27.01.05089 identity, physical attestation, and replace-with-backup publication.
A failed acceptance run is written to a sibling ``*.rejected-*`` directory and
never replaces prior evidence. If publication is interrupted, the sibling
``*.backup-*`` directory is retained for restart/manual recovery.

Requirements (Windows only):
  py -m pip install pillow psutil pywin32
  # Acceptance also requires tesseract on PATH or --ocr-command.
"""
from __future__ import annotations

import argparse
import ctypes
import hashlib
import importlib.metadata
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unicodedata
import uuid
from dataclasses import dataclass, replace
from datetime import datetime, timezone
from difflib import SequenceMatcher
from pathlib import Path, PureWindowsPath
from typing import Any, Callable

from PIL import Image, ImageFilter, ImageOps, ImageStat

SCHEMA_VERSION = 2
CAPTURE_BACKEND = "PrintWindow(PW_RENDERFULLCONTENT)"
REQUIRED_XMIND_VERSION = "27.01.05089"
# The signed Windows installer Xmind-for-Windows-x64bit-27.01.05089-202611160719.exe
# contains Xmind.exe 27.1.5089.202611160719. Windows and macOS use different
# build identifiers for the same 27.01.05089 release.
REQUIRED_XMIND_WINDOWS_BUILD = "202611160719"
REQUIRED_XMIND_BUILD = REQUIRED_XMIND_WINDOWS_BUILD
REQUIRED_XMIND_WINDOWS_SHA256 = (
    "f7ce67bbfbcaf3552197a1a1efd8671b66892b488056bb3e5fe766b3f72926e5"
)
REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256 = (
    "4aa219de610ba2040ff9f634afa8ec5b34dceecc8a728722f1409b2a1b21050c"
)
XMIND_OVERLAY_ATTESTATION = (
    "I confirm XMind quick-start, repair, compatibility, and upgrade overlays "
    "were dismissed before every readback capture."
)
XMIND_BLOCKING_OVERLAY_TERMS = (
    "quick start",
    "getting started",
    "welcome to xmind",
    "repair file",
    "compatibility mode",
    "unsupported file",
    "快速入门",
    "开始使用",
    "欢迎使用",
    "修复文件",
    "兼容模式",
)
PHYSICAL_ATTESTATION = "I confirm this is physical hardware, not a VM or hosted runner."
CAPTURE_ENVIRONMENTS = {"ci", "hosted", "physical"}
VALIDATION_CLASSES = {"diagnostic", "acceptance"}
EXPECTATIONS_PATH = Path("scripts/acceptance/mindmap_capture_expectations.v1.json")
DEFAULT_CARGO_FEATURES = ("windows-ui", "mindmap-acceptance")
MIN_FOREGROUND_RATIO = 0.008
MIN_EDGE_RATIO = 0.0008
MIN_LUMINANCE_STDDEV = 4.0
MIN_QUANTIZED_COLORS = 16
DIAGNOSTIC_MIN_WIDTH = 900
DIAGNOSTIC_MIN_HEIGHT = 600
WM_CLOSE = 0x0010
CREATE_NEW_PROCESS_GROUP = 0x00000200


@dataclass(frozen=True)
class WindowInfo:
    hwnd: int
    pid: int
    title: str
    class_name: str
    rect: tuple[int, int, int, int]

    @property
    def area(self) -> int:
        left, top, right, bottom = self.rect
        return max(0, right - left) * max(0, bottom - top)


@dataclass(frozen=True)
class CaptureExpectation:
    id: str
    role: str
    mode: str
    fixture: Path
    window_title_terms: tuple[str, ...]
    input_name_in_title: bool
    xmind_input_stem_in_title: bool
    expected_titles: tuple[str, ...]
    issue_markers: tuple[str, ...]
    minimum_width: int
    minimum_height: int
    required_for_acceptance: bool
    artifact_role: str | None = None

    @property
    def required_ocr_terms(self) -> tuple[str, ...]:
        return tuple(dict.fromkeys((*self.expected_titles, *self.issue_markers)))


def effective_capture_expectation(
    expectation: CaptureExpectation,
    validation_class: str,
) -> CaptureExpectation:
    if validation_class != "diagnostic":
        return expectation
    return replace(
        expectation,
        minimum_width=min(expectation.minimum_width, DIAGNOSTIC_MIN_WIDTH),
        minimum_height=min(expectation.minimum_height, DIAGNOSTIC_MIN_HEIGHT),
    )


class CaptureValidationError(RuntimeError):
    def __init__(self, message: str, validation: dict[str, Any] | None = None):
        super().__init__(message)
        self.validation = validation

    def __str__(self) -> str:
        message = super().__str__()
        if self.validation is None:
            return message
        structure = self.validation.get("structure", {})
        pixels = self.validation.get("pixels", {})
        evidence = self.validation.get("evidence", {})
        ocr = self.validation.get("ocr", {})
        details = {
            "structure_failures": structure.get("failures", []),
            "pixel_failures": pixels.get("failures", []),
            "title_failures": evidence.get("failures", []),
            "ocr_status": ocr.get("status"),
            "ocr_missing_terms": ocr.get("missing_terms", []),
        }
        return f"{message}; validation={json.dumps(details, ensure_ascii=False, sort_keys=True)}"


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def sha256_text(value: str) -> str:
    return hashlib.sha256(value.encode("utf-8")).hexdigest()


def portable_path(path: Path, repo_root: Path) -> str:
    resolved = path.resolve()
    try:
        return resolved.relative_to(repo_root.resolve()).as_posix()
    except ValueError:
        try:
            return "<home>/" + resolved.relative_to(Path.home()).as_posix()
        except ValueError:
            return str(resolved)


def read_json(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8"))


def resolve_artifact_relative_path(
    artifact_dir: Path, value: Any, *, label: str
) -> Path:
    """Resolve a manifest path without allowing absolute or escaping paths."""
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{label} is missing")
    windows_path = PureWindowsPath(value)
    if windows_path.is_absolute() or windows_path.drive or windows_path.root:
        raise ValueError(f"{label} must be artifact-relative, got absolute path {value!r}")
    if ".." in windows_path.parts:
        raise ValueError(f"{label} must not contain '..': {value!r}")
    root = artifact_dir.resolve()
    resolved = (root / Path(value)).resolve(strict=False)
    if resolved == root or root not in resolved.parents:
        raise ValueError(f"{label} escapes artifact directory: {value!r}")
    return resolved


def write_text_atomic(path: Path, value: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + f".tmp-{uuid.uuid4().hex}")
    temporary.write_bytes(value.encode("utf-8"))
    temporary.replace(path)


def write_json_atomic(path: Path, value: Any) -> None:
    write_text_atomic(path, json.dumps(value, indent=2, ensure_ascii=False) + "\n")


def command_output(args: list[str], *, check: bool = False) -> str:
    try:
        result = subprocess.run(
            args,
            text=True,
            encoding="utf-8",
            errors="replace",
            capture_output=True,
            check=False,
        )
    except OSError:
        return ""
    if check and result.returncode != 0:
        raise RuntimeError((result.stderr or result.stdout).strip())
    return result.stdout.strip()


def git_snapshot(repo_root: Path) -> dict[str, Any]:
    commit = command_output(["git", "-C", str(repo_root), "rev-parse", "HEAD"])
    branch = command_output(
        ["git", "-C", str(repo_root), "rev-parse", "--abbrev-ref", "HEAD"]
    )
    status = command_output(
        ["git", "-C", str(repo_root), "status", "--porcelain=v1", "--untracked-files=normal"]
    )
    dirty_paths = [line[3:] for line in status.splitlines() if len(line) >= 4]
    return {
        "commit": commit or "unknown",
        "branch": branch or "unknown",
        "working_tree_dirty": bool(status),
        "dirty_paths": dirty_paths,
    }


def package_version(name: str) -> str | None:
    try:
        return importlib.metadata.version(name)
    except importlib.metadata.PackageNotFoundError:
        return None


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
    match = re.search(r"(?<!\d)(\d+)\.(\d+)\.(\d+)\.(\d+)(?!\d)", version)
    return match.group(4) if match else None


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


def xmind_installer_identity(installer: Path | None) -> dict[str, Any]:
    if installer is None:
        return {
            "filename": None,
            "sha256": None,
            "version": None,
            "normalized_version": None,
            "build": None,
            "required_sha256": REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256,
            "sha256_matches_required": False,
            "version_matches_required": False,
            "build_matches_required": False,
            "matches_required": False,
        }
    resolved = installer.expanduser().resolve()
    detected_version = windows_file_version(resolved)
    normalized_version = normalize_xmind_release(detected_version)
    detected_build = normalize_xmind_build(detected_version)
    digest = sha256_file(resolved) if resolved.is_file() else None
    matches = bool(
        resolved.is_file()
        and digest == REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256
        and normalized_version == REQUIRED_XMIND_VERSION
        and detected_build == REQUIRED_XMIND_BUILD
    )
    return {
        "filename": resolved.name,
        "sha256": digest,
        "version": detected_version,
        "normalized_version": normalized_version,
        "build": detected_build,
        "required_sha256": REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256,
        "sha256_matches_required": (
            digest == REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256
        ),
        "version_matches_required": normalized_version == REQUIRED_XMIND_VERSION,
        "build_matches_required": detected_build == REQUIRED_XMIND_BUILD,
        "matches_required": matches,
    }


def xmind_identity(
    xmind_exe: Path,
    *,
    installer: Path | None = None,
    declared_version: str = "",
    declared_build: str = "",
) -> dict[str, Any]:
    detected_version = windows_file_version(xmind_exe)
    detected_build = normalize_xmind_build(detected_version)
    # Detection is authoritative. A CLI declaration is evidence input only and
    # must never substitute for a missing or different executable version.
    normalized_detected = normalize_xmind_release(detected_version)
    declaration_matches_detection = (
        not declared_version
        or (
            detected_version is not None
            and normalize_xmind_release(declared_version) == normalized_detected
        )
    )
    declared_build_matches_detection = (
        not declared_build
        or (detected_build is not None and declared_build == detected_build)
    )
    executable_sha256 = sha256_file(xmind_exe) if xmind_exe.is_file() else None
    installer_identity = xmind_installer_identity(installer)
    return {
        "path": str(xmind_exe),
        "sha256": executable_sha256,
        "installer": installer_identity,
        "declared_version": declared_version or None,
        "declared_build": declared_build or None,
        "detected_version": detected_version,
        "detected_normalized_version": normalized_detected,
        "detected_build": detected_build,
        "version": detected_version,
        "normalized_version": normalized_detected,
        "build": detected_build,
        "required_version": REQUIRED_XMIND_VERSION,
        "required_build": REQUIRED_XMIND_WINDOWS_BUILD,
        "detected_version_matches_required": normalized_detected
        == REQUIRED_XMIND_VERSION,
        "detected_build_matches_required": detected_build == REQUIRED_XMIND_WINDOWS_BUILD,
        "version_matches_required": (
            normalized_detected == REQUIRED_XMIND_VERSION
            and detected_build == REQUIRED_XMIND_WINDOWS_BUILD
        ),
        "declaration_matches_detection": (
            declaration_matches_detection and declared_build_matches_detection
        ),
        "installer_pin_status": (
            "pinned" if installer_identity["matches_required"] else "unpinned"
        ),
        "executable_pin_status": (
            "pinned"
            if executable_sha256 == REQUIRED_XMIND_WINDOWS_SHA256
            else "unpinned"
        ),
        "pinned_sha256": REQUIRED_XMIND_WINDOWS_SHA256,
        "pinned_sha256_matches": executable_sha256
        == REQUIRED_XMIND_WINDOWS_SHA256,
        "version_source": "detected" if detected_version else "unavailable",
    }


def xmind_launch_arguments(
    xmind_exe: Path,
    package_path: Path,
    *,
    xmind_user_data_dir: Path | None = None,
) -> list[str]:
    """Build an argv-only XMind launch command without shell interpolation."""
    arguments = [str(xmind_exe)]
    if xmind_user_data_dir is not None:
        profile = xmind_user_data_dir.expanduser().resolve()
        arguments.append(f"--user-data-dir={profile}")
    arguments.append(str(package_path))
    return arguments


def xmind_launch_provenance(
    repo_root: Path,
    xmind_user_data_dir: Path | None,
) -> dict[str, str | None]:
    profile = (
        portable_path(xmind_user_data_dir, repo_root)
        if xmind_user_data_dir is not None
        else None
    )
    return {
        "package_argument": "positional",
        "user_data_dir": profile,
        "user_data_dir_switch": "--user-data-dir" if profile else None,
    }


def prepare_xmind_profile_session(user_data_dir: Path | None) -> bool:
    """Clear stale restored-document state while preserving first-run flags."""
    if user_data_dir is None:
        return False
    profile_root = user_data_dir.expanduser().resolve()
    vana_root = profile_root / "Electron v3" / "vana"
    prepared = False
    state_path = vana_root / "state" / "editors.json"
    if state_path.is_file():
        state = read_json(state_path)
        if not isinstance(state, dict):
            raise RuntimeError(f"XMind editor state is not an object: {state_path}")
        state["recentlyOpenedItems"] = []
        state["docBrowsingInfos"] = []
        state["lastViewStatuses"] = []
        write_json_atomic(state_path, state)
        prepared = True
    workbooks = (vana_root / "workbooks").resolve()
    if profile_root not in workbooks.parents:
        raise RuntimeError(f"unsafe XMind workbooks path: {workbooks}")
    if workbooks.is_dir():
        backup = workbooks.with_name(f"workbooks.reset-{uuid.uuid4().hex}")
        os.replace(workbooks, backup)
        prepared = True
    return prepared


def enable_dpi_awareness() -> None:
    if os.name != "nt":
        return
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(2)
    except Exception:
        try:
            ctypes.windll.user32.SetProcessDPIAware()
        except Exception:
            pass


def window_dpi(hwnd: int) -> int:
    if os.name != "nt":
        return 96
    try:
        return int(ctypes.windll.user32.GetDpiForWindow(hwnd)) or 96
    except Exception:
        return 96


def system_dpi() -> int:
    if os.name != "nt":
        return 96
    try:
        return int(ctypes.windll.user32.GetDpiForSystem()) or 96
    except Exception:
        return 96


def windows_theme() -> str:
    if os.name != "nt":
        return "unknown"
    try:
        import winreg

        with winreg.OpenKey(
            winreg.HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        ) as key:
            value, _ = winreg.QueryValueEx(key, "AppsUseLightTheme")
            return "light" if int(value) else "dark"
    except Exception:
        return "unknown"

def environment_snapshot(ocr_command: str, ocr_language: str) -> dict[str, Any]:
    dpi = system_dpi()
    return {
        "os": platform.system(),
        "release": platform.release(),
        "version": platform.version(),
        "machine": platform.machine(),
        "python": platform.python_version(),
        "pillow": package_version("Pillow"),
        "psutil": package_version("psutil"),
        "pywin32": package_version("pywin32"),
        "cargo": command_output(["cargo", "-V"]),
        "rustc": command_output(["rustc", "-V"]),
        "dpi_awareness": "per-monitor-v2" if os.name == "nt" else "not-applicable",
        "system_dpi": dpi,
        "system_scale": round(dpi / 96.0, 4),
        "theme": windows_theme(),
        "ocr": {
            "command": ocr_command or None,
            "language": ocr_language,
            "version": tesseract_version(ocr_command),
        },
    }


def tesseract_version(command: str) -> str | None:
    executable = resolve_ocr_command(command)
    if executable is None:
        return None
    output = command_output([executable, "--version"])
    return output.splitlines()[0].strip() if output else None


def resolve_ocr_command(command: str) -> str | None:
    candidates = [
        command,
        os.environ.get("TESSERACT_CMD", ""),
        shutil.which("tesseract") or "",
    ]
    for candidate in candidates:
        if not candidate:
            continue
        if Path(candidate).is_file():
            return str(Path(candidate).resolve())
        resolved = shutil.which(candidate)
        if resolved:
            return resolved
    return None


def load_expectations(path: Path, repo_root: Path) -> dict[str, CaptureExpectation]:
    config = read_json(path)
    if config.get("schema_version") != 1:
        raise ValueError("capture expectations schema_version must be 1")
    xmind = config.get("xmind", {})
    if xmind.get("required_version") != REQUIRED_XMIND_VERSION:
        raise ValueError(
            "capture expectations XMind version does not match the Windows collector"
        )
    if xmind.get("required_build") != REQUIRED_XMIND_WINDOWS_BUILD:
        raise ValueError(
            "capture expectations XMind build does not match the Windows collector"
        )
    rows: dict[str, CaptureExpectation] = {}
    for raw in config.get("captures", []):
        fixture = (repo_root / str(raw["fixture"])).resolve()
        if not fixture.is_file():
            raise FileNotFoundError(fixture)
        expectation = CaptureExpectation(
            id=str(raw["id"]),
            role=str(raw["role"]),
            mode=str(raw["mode"]),
            fixture=fixture,
            window_title_terms=tuple(
                str(value) for value in raw.get("window_title_terms", [])
            ),
            input_name_in_title=bool(raw.get("input_name_in_title", False)),
            xmind_input_stem_in_title=bool(
                raw.get("xmind_input_stem_in_title", False)
            ),
            expected_titles=tuple(str(value) for value in raw.get("expected_titles", [])),
            issue_markers=tuple(str(value) for value in raw.get("issue_markers", [])),
            minimum_width=int(raw.get("minimum_width", 900)),
            minimum_height=int(raw.get("minimum_height", 600)),
            required_for_acceptance=bool(raw.get("required_for_acceptance", False)),
            artifact_role=raw.get("artifact_role"),
        )
        if expectation.id in rows:
            raise ValueError(f"duplicate capture expectation id: {expectation.id}")
        if not expectation.required_ocr_terms:
            raise ValueError(f"capture expectation {expectation.id} has no OCR terms")
        rows[expectation.id] = expectation
    if not rows:
        raise ValueError("capture expectations contain no captures")
    return rows


def normalize_ocr_text(value: str) -> str:
    normalized = unicodedata.normalize("NFKC", value).casefold()
    return re.sub(r"[\W_]+", "", normalized, flags=re.UNICODE)


def ocr_word_tokens(value: str) -> list[str]:
    normalized = unicodedata.normalize("NFKC", value).casefold()
    return re.findall(r"[^\W_]+", normalized, flags=re.UNICODE)


def fuzzy_ocr_term_match(term: str, text: str) -> bool:
    """Match ambiguous OCR spelling without accepting unrelated short terms."""
    expected = normalize_ocr_text(term)
    expected_tokens = ocr_word_tokens(term)
    observed_tokens = ocr_word_tokens(text)
    if len(expected) < 8 or not expected_tokens or not observed_tokens:
        return False

    spans = (
        (1,)
        if len(expected_tokens) == 1
        else range(max(1, len(expected_tokens) - 1), len(expected_tokens) + 3)
    )
    max_length_delta = max(4, len(expected) // 4)
    for start in range(len(observed_tokens)):
        for span in spans:
            candidate = "".join(observed_tokens[start : start + span])
            if abs(len(candidate) - len(expected)) > max_length_delta:
                continue
            if SequenceMatcher(None, expected, candidate).ratio() >= 0.88:
                return True
    return False


def xmind_overlay_observation(text: str, attestation: str) -> dict[str, Any]:
    haystack = normalize_ocr_text(text)
    found = [
        term
        for term in XMIND_BLOCKING_OVERLAY_TERMS
        if normalize_ocr_text(term) in haystack
    ]
    attested = attestation == XMIND_OVERLAY_ATTESTATION
    return {
        "applicable": True,
        "attestation": attestation or None,
        "required_attestation": XMIND_OVERLAY_ATTESTATION,
        "forbidden_terms": list(XMIND_BLOCKING_OVERLAY_TERMS),
        "found_terms": found,
        "operator_attested": attested,
        "passed": attested and not found,
    }


def match_terms(text: str, required_terms: tuple[str, ...]) -> dict[str, Any]:
    haystack = normalize_ocr_text(text)
    matched: list[str] = []
    fuzzy_matched: list[str] = []
    for term in required_terms:
        if normalize_ocr_text(term) in haystack:
            matched.append(term)
        elif fuzzy_ocr_term_match(term, text):
            matched.append(term)
            fuzzy_matched.append(term)
    missing = [term for term in required_terms if term not in matched]
    return {
        "required_terms": list(required_terms),
        "matched_terms": matched,
        "fuzzy_matched_terms": fuzzy_matched,
        "missing_terms": missing,
        "passed": not missing,
    }


def run_ocr(path: Path, command: str, language: str) -> dict[str, Any]:
    executable = resolve_ocr_command(command)
    if executable is None:
        return {
            "status": "unavailable",
            "passed": False,
            "engine": None,
            "error": "tesseract was not found; pass --ocr-command or install tesseract",
            "text_sha256": None,
            "matched_terms": [],
            "missing_terms": [],
            "_text": "",
        }
    try:
        with tempfile.TemporaryDirectory(prefix="kite-ocr-") as temporary:
            with Image.open(path) as source:
                gray = ImageOps.grayscale(source)
                prepared = ImageOps.autocontrast(gray).resize(
                    (max(1, gray.width * 2), max(1, gray.height * 2)),
                    Image.Resampling.LANCZOS,
                )
                variants = [
                    ("scan", prepared, "11"),
                    ("inverse", ImageOps.invert(prepared), "11"),
                    ("threshold-80", prepared.point(lambda value: 0 if value < 80 else 255), "6"),
                    ("threshold-140", prepared.point(lambda value: 0 if value < 140 else 255), "6"),
                ]
                texts: list[str] = []
                for index, (variant_name, variant, psm) in enumerate(variants):
                    variant_path = Path(temporary) / f"variant-{index}-{variant_name}.png"
                    variant.save(variant_path)
                    result = subprocess.run(
                        [
                            executable,
                            str(variant_path),
                            "stdout",
                            "-l",
                            language,
                            "--psm",
                            psm,
                        ],
                        text=True,
                        encoding="utf-8",
                        errors="replace",
                        capture_output=True,
                        timeout=45,
                        check=False,
                    )
                    if result.returncode != 0:
                        raise RuntimeError(
                            result.stderr.strip()
                            or result.stdout.strip()
                            or "tesseract failed"
                        )
                    texts.append(result.stdout)
        text = "\n".join(texts)
        version = tesseract_version(executable) or "unknown"
        observation = {
            "status": "passed",
            "passed": False,
            "engine": f"tesseract {version}",
            "language": language,
            "error": None,
            "text_sha256": sha256_text(text),
            "_text": text,
        }
        observation.update(match_terms(text, ()))
        return observation
    except Exception as error:
        return {
            "status": "failed",
            "passed": False,
            "engine": f"tesseract {tesseract_version(executable) or 'unknown'}",
            "language": language,
            "error": str(error),
            "text_sha256": None,
            "matched_terms": [],
            "missing_terms": [],
            "_text": "",
        }


def default_region(mode: str, width: int, height: int) -> tuple[int, int, int, int]:
    if mode == "editor":
        return (
            int(width * 0.18),
            int(height * 0.10),
            int(width * 0.82),
            int(height * 0.90),
        )
    if mode == "xmind":
        return (
            int(width * 0.02),
            int(height * 0.14),
            int(width * 0.98),
            int(height * 0.86),
        )
    return (
        int(width * 0.30),
        int(height * 0.08),
        int(width * 0.98),
        int(height * 0.94),
    )


def analyze_pixels(
    path: Path,
    box: tuple[int, int, int, int] | None = None,
    *,
    minimum_foreground_ratio: float = MIN_FOREGROUND_RATIO,
    minimum_edge_ratio: float = MIN_EDGE_RATIO,
    minimum_luminance_stddev: float = MIN_LUMINANCE_STDDEV,
    minimum_quantized_colors: int = MIN_QUANTIZED_COLORS,
) -> dict[str, Any]:
    with Image.open(path) as source:
        image = source.convert("RGB")
    width, height = image.size
    if box is None:
        box = default_region("preview", width, height)
    left, top, right, bottom = box
    box = (max(0, left), max(0, top), min(width, right), min(height, bottom))
    crop = image.crop(box)
    if crop.width <= 0 or crop.height <= 0:
        return {
            "passed": False,
            "failures": ["empty pixel-analysis region"],
            "region": {
                "left": box[0],
                "top": box[1],
                "right": box[2],
                "bottom": box[3],
            },
        }
    data = crop.tobytes()
    corners = (
        crop.getpixel((0, 0)),
        crop.getpixel((crop.width - 1, 0)),
        crop.getpixel((0, crop.height - 1)),
        crop.getpixel((crop.width - 1, crop.height - 1)),
    )
    background = tuple(
        sorted(pixel[channel] for pixel in corners)[1] for channel in range(3)
    )
    foreground = 0
    saturated = 0
    colors: set[tuple[int, int, int]] = set()
    for offset in range(0, len(data), 3):
        red, green, blue = data[offset : offset + 3]
        if (
            abs(red - background[0])
            + abs(green - background[1])
            + abs(blue - background[2])
            > 60
        ):
            foreground += 1
        if max(red, green, blue) - min(red, green, blue) > 40:
            saturated += 1
        colors.add((red // 16, green // 16, blue // 16))
    pixel_count = crop.width * crop.height
    foreground_ratio = foreground / float(pixel_count)
    saturated_ratio = saturated / float(pixel_count)
    gray = ImageOps.grayscale(crop)
    stddev = float(ImageStat.Stat(gray).stddev[0])
    edge_image = gray.filter(ImageFilter.FIND_EDGES)
    edge_count = sum(edge_image.histogram()[33:])
    edge_ratio = edge_count / float(pixel_count)
    failures: list[str] = []
    if foreground_ratio < minimum_foreground_ratio:
        failures.append(
            f"foreground ratio {foreground_ratio:.4%} < {minimum_foreground_ratio:.4%}"
        )
    if edge_ratio < minimum_edge_ratio:
        failures.append(f"edge ratio {edge_ratio:.4%} < {minimum_edge_ratio:.4%}")
    if stddev < minimum_luminance_stddev:
        failures.append(
            f"luminance stddev {stddev:.2f} < {minimum_luminance_stddev:.2f}"
        )
    if len(colors) < minimum_quantized_colors:
        failures.append(f"quantized colors {len(colors)} < {minimum_quantized_colors}")
    return {
        "passed": not failures,
        "failures": failures,
        "region": {
            "left": box[0],
            "top": box[1],
            "right": box[2],
            "bottom": box[3],
        },
        "foreground_ratio": foreground_ratio,
        "saturated_ratio": saturated_ratio,
        "edge_ratio": edge_ratio,
        "luminance_stddev": stddev,
        "quantized_colors": len(colors),
        "thresholds": {
            "minimum_foreground_ratio": minimum_foreground_ratio,
            "minimum_edge_ratio": minimum_edge_ratio,
            "minimum_luminance_stddev": minimum_luminance_stddev,
            "minimum_quantized_colors": minimum_quantized_colors,
        },
    }


def validate_png_structure(
    path: Path,
    *,
    minimum_width: int,
    minimum_height: int,
) -> dict[str, Any]:
    failures: list[str] = []
    width = height = 0
    try:
        with Image.open(path) as image:
            if image.format != "PNG":
                failures.append(f"format is {image.format!r}, expected PNG")
            width, height = image.size
            image.verify()
    except Exception as error:
        return {
            "passed": False,
            "width": width,
            "height": height,
            "failures": [f"unreadable PNG: {error}"],
            "minimum_width": minimum_width,
            "minimum_height": minimum_height,
        }
    if width < minimum_width or height < minimum_height:
        failures.append(
            f"dimensions {width}x{height} below {minimum_width}x{minimum_height}"
        )
    aspect_ratio = width / float(height) if height else 0
    if not 0.5 <= aspect_ratio <= 6.0:
        failures.append(f"implausible aspect ratio {aspect_ratio:.3f}")
    return {
        "passed": not failures,
        "width": width,
        "height": height,
        "aspect_ratio": aspect_ratio,
        "minimum_width": minimum_width,
        "minimum_height": minimum_height,
        "failures": failures,
    }

def validate_capture_artifact(
    path: Path,
    expectation: CaptureExpectation,
    *,
    actual_window_title: str | None,
    window_class: str | None,
    dpi: int,
    source_fixture_path: Path,
    source_fixture_sha256: str,
    ocr_observation: dict[str, Any] | None,
    require_ocr: bool,
    live_process: bool,
    title_required_fragment: str | None = None,
    overlay_attestation: str = "",
) -> dict[str, Any]:
    structure = validate_png_structure(
        path,
        minimum_width=expectation.minimum_width,
        minimum_height=expectation.minimum_height,
    )
    default_box = default_region(
        expectation.mode, structure["width"], structure["height"]
    )
    pixels = analyze_pixels(path, default_box)
    required_terms = expectation.required_ocr_terms
    if ocr_observation is None:
        ocr = {
            "status": "not-run",
            "passed": False,
            "engine": None,
            "error": "OCR was not executed",
            "matched_terms": [],
            "missing_terms": list(required_terms),
            "_text": "",
        }
    else:
        ocr = dict(ocr_observation)
        term_result = match_terms(str(ocr.get("_text", "")), required_terms)
        ocr.update(term_result)
        ocr["passed"] = bool(
            ocr.get("status") == "passed" and term_result["passed"]
        )
        if ocr.get("status") == "passed" and not term_result["passed"]:
            ocr["status"] = "failed"
            ocr["error"] = "required title/marker OCR terms were not found"

    actual_title = actual_window_title or ""
    title_failures: list[str] = []
    normalized_title = normalize_ocr_text(actual_title)
    for term in expectation.window_title_terms:
        if normalize_ocr_text(term) not in normalized_title:
            title_failures.append(f"window title is missing {term!r}")
    if expectation.input_name_in_title:
        expected_input_name = title_required_fragment or expectation.fixture.name
        if expected_input_name not in actual_title:
            title_failures.append(
                f"window title is missing input name {expected_input_name!r}"
            )
    if expectation.xmind_input_stem_in_title:
        if not title_required_fragment or title_required_fragment not in actual_title:
            title_failures.append("XMind window title is not tied to its live input stem")
    if not live_process:
        title_failures.append("capture is not tied to a live observed process/window")
    fixture_exists = source_fixture_path.is_file()
    actual_fixture_sha256 = sha256_file(source_fixture_path) if fixture_exists else None
    if not fixture_exists:
        title_failures.append(f"source fixture is missing: {source_fixture_path}")
    elif actual_fixture_sha256 != source_fixture_sha256:
        title_failures.append("source fixture SHA-256 changed during capture")
    evidence = {
        "passed": not title_failures,
        "failures": title_failures,
        "window_title": actual_window_title,
        "window_class": window_class,
        "window_title_verified": not title_failures,
        "live_process": live_process,
        "source_fixture": str(source_fixture_path),
        "source_fixture_sha256": source_fixture_sha256,
        "actual_source_fixture_sha256": actual_fixture_sha256,
        "dpi": dpi,
        "scale": round(dpi / 96.0, 4),
    }
    artifact_passed = structure["passed"] and pixels["passed"] and evidence["passed"]
    overlays = (
        xmind_overlay_observation(str(ocr.get("_text", "")), overlay_attestation)
        if expectation.mode == "xmind"
        else {
            "applicable": False,
            "operator_attested": True,
            "found_terms": [],
            "passed": True,
        }
    )
    acceptance_passed = (
        artifact_passed
        and ocr.get("passed") is True
        and live_process
        and overlays["passed"]
    )
    if require_ocr and not ocr.get("passed"):
        acceptance_passed = False
    return {
        "passed": artifact_passed,
        "acceptance_passed": bool(acceptance_passed),
        "require_ocr": require_ocr,
        "structure": structure,
        "pixels": pixels,
        "ocr": ocr,
        "overlays": overlays,
        "evidence": evidence,
    }


def attach_ocr_sidecar(
    validation: dict[str, Any], artifact_dir: Path, capture_id: str
) -> dict[str, Any]:
    ocr = validation.get("ocr", {})
    text = str(ocr.pop("_text", ""))
    if text:
        relative = Path("ocr") / f"{capture_id}.txt"
        destination = artifact_dir / relative
        write_text_atomic(destination, text)
        ocr["text_path"] = relative.as_posix()
        ocr["text_sha256"] = sha256_text(text)
    else:
        ocr["text_path"] = None
        ocr["text_sha256"] = None
    return validation


def capture_until_ready(
    hwnd: int,
    output_path: Path,
    expectation: CaptureExpectation,
    *,
    actual_window_title: str,
    window_class: str,
    dpi: int,
    source_fixture_path: Path,
    source_fixture_sha256: str,
    ocr_command: str,
    ocr_language: str,
    require_ocr: bool,
    live_process: bool,
    title_required_fragment: str | None = None,
    overlay_attestation: str = "",
    timeout_seconds: float = 45.0,
    poll_seconds: float = 1.0,
) -> tuple[int, int, str, dict[str, Any]]:
    deadline = time.monotonic() + timeout_seconds
    last_validation: dict[str, Any] | None = None
    while time.monotonic() < deadline:
        width, height, digest = capture_window(hwnd, output_path)
        observation = run_ocr(output_path, ocr_command, ocr_language)
        validation = validate_capture_artifact(
            output_path,
            expectation,
            actual_window_title=actual_window_title,
            window_class=window_class,
            dpi=dpi,
            source_fixture_path=source_fixture_path,
            source_fixture_sha256=source_fixture_sha256,
            ocr_observation=observation,
            require_ocr=require_ocr,
            live_process=live_process,
            title_required_fragment=title_required_fragment,
            overlay_attestation=overlay_attestation,
        )
        last_validation = validation
        if validation["acceptance_passed"]:
            return width, height, digest, validation
        if not require_ocr and validation["passed"]:
            return width, height, digest, validation
        if observation.get("status") == "unavailable" and validation["passed"]:
            return width, height, digest, validation
        time.sleep(poll_seconds)
    raise CaptureValidationError(
        f"capture did not reach the expected evidence state: {output_path}",
        last_validation,
    )


def capture_window(hwnd: int, output_path: Path) -> tuple[int, int, str]:
    import win32gui
    import win32ui

    left, top, right, bottom = win32gui.GetWindowRect(hwnd)
    width = right - left
    height = bottom - top
    if width <= 0 or height <= 0:
        raise RuntimeError(f"window {hwnd} has invalid size {width}x{height}")
    window_dc = win32gui.GetWindowDC(hwnd)
    source_dc = win32ui.CreateDCFromHandle(window_dc)
    memory_dc = source_dc.CreateCompatibleDC()
    bitmap = win32ui.CreateBitmap()
    try:
        bitmap.CreateCompatibleBitmap(source_dc, width, height)
        memory_dc.SelectObject(bitmap)
        ok = ctypes.windll.user32.PrintWindow(hwnd, memory_dc.GetSafeHdc(), 2)
        if not ok:
            raise RuntimeError(f"PrintWindow failed for hwnd={hwnd}")
        info = bitmap.GetInfo()
        image = Image.frombuffer(
            "RGB",
            (info["bmWidth"], info["bmHeight"]),
            bitmap.GetBitmapBits(True),
            "raw",
            "BGRX",
            0,
            1,
        )
        output_path.parent.mkdir(parents=True, exist_ok=True)
        image.save(output_path, format="PNG")
    finally:
        win32gui.DeleteObject(bitmap.GetHandle())
        memory_dc.DeleteDC()
        source_dc.DeleteDC()
        win32gui.ReleaseDC(hwnd, window_dc)
    return width, height, sha256_file(output_path)


def enumerate_windows() -> list[WindowInfo]:
    import win32gui
    import win32process

    rows: list[WindowInfo] = []

    def visit(hwnd: int, _: object) -> bool:
        if not win32gui.IsWindowVisible(hwnd):
            return True
        title = win32gui.GetWindowText(hwnd)
        if not title:
            return True
        _, pid = win32process.GetWindowThreadProcessId(hwnd)
        rows.append(
            WindowInfo(
                hwnd=hwnd,
                pid=pid,
                title=title,
                class_name=win32gui.GetClassName(hwnd),
                rect=tuple(win32gui.GetWindowRect(hwnd)),  # type: ignore[arg-type]
            )
        )
        return True

    win32gui.EnumWindows(visit, None)
    return rows


def process_image(pid: int) -> str:
    try:
        import psutil

        return psutil.Process(pid).exe().lower()
    except Exception:
        return ""


def current_executable_pids(executable: Path) -> set[int]:
    target = str(executable.resolve()).lower()
    pids: set[int] = set()
    try:
        import psutil

        for process in psutil.process_iter(["pid", "exe"]):
            try:
                image = process.info.get("exe")
                if image and str(Path(image).resolve()).lower() == target:
                    pids.add(int(process.info["pid"]))
            except (psutil.Error, OSError):
                continue
    except ImportError:
        for window in enumerate_windows():
            if process_image(window.pid) == target:
                pids.add(window.pid)
    return pids


def active_xmind_processes() -> list[dict[str, Any]]:
    import psutil

    rows: list[dict[str, Any]] = []
    for process in psutil.process_iter(["pid", "name", "exe", "cmdline"]):
        try:
            info = process.info
            executable = info.get("exe")
            name = str(info.get("name") or "")
            if Path(str(executable or name)).name.casefold() != "xmind.exe":
                continue
            rows.append(
                {
                    "pid": int(info["pid"]),
                    "executable": executable,
                    "command_line": list(info.get("cmdline") or []),
                }
            )
        except (psutil.Error, OSError, ValueError, KeyError):
            continue
    return rows


def wait_for_no_xmind_processes(timeout_seconds: float = 5.0) -> None:
    deadline = time.monotonic() + timeout_seconds
    while True:
        rows = active_xmind_processes()
        if not rows:
            return
        if time.monotonic() >= deadline:
            details = ", ".join(
                f"pid={row['pid']} exe={row.get('executable')!r}" for row in rows
            )
            raise RuntimeError(
                "refusing XMind capture because pre-existing XMind "
                f"process(es) remain: {details}"
            )
        time.sleep(0.25)


def process_executable_and_command_line(pid: int) -> tuple[str, list[str]]:
    import psutil

    process = psutil.Process(pid)
    return process.exe(), process.cmdline()


def verify_xmind_process(
    pid: int,
    expected_executable: Path,
    user_data_dir: Path | None,
    *,
    repo_root: Path,
) -> dict[str, Any]:
    executable, command_line = process_executable_and_command_line(pid)
    expected = expected_executable.expanduser().resolve()
    actual = Path(executable).expanduser().resolve()
    if str(actual).casefold() != str(expected).casefold():
        raise RuntimeError(
            f"XMind capture window belongs to {actual}, expected portable {expected}"
        )
    profile = user_data_dir.expanduser().resolve() if user_data_dir else None
    expected_profile_arg = f"--user-data-dir={profile}" if profile else None
    profile_verified = bool(
        expected_profile_arg
        and any(argument.casefold() == expected_profile_arg.casefold() for argument in command_line)
    )
    if expected_profile_arg and not profile_verified:
        raise RuntimeError(
            "XMind process is missing the requested --user-data-dir profile: "
            f"{profile}"
        )
    return {
        "pid": pid,
        "executable": portable_path(actual, repo_root),
        "executable_sha256": sha256_file(expected),
        "user_data_dir": portable_path(profile, repo_root) if profile else None,
        "user_data_dir_verified": profile_verified,
    }


def wait_for_window(
    predicate: Callable[[WindowInfo], bool],
    timeout_seconds: float = 20.0,
    poll_seconds: float = 0.25,
) -> WindowInfo:
    deadline = time.monotonic() + timeout_seconds
    while time.monotonic() < deadline:
        for window in enumerate_windows():
            if predicate(window):
                return window
        time.sleep(poll_seconds)
    raise TimeoutError("timed out waiting for the expected window")


def describe_window_wait_failure(
    mode: str,
    input_path: Path,
    exit_code: int | None,
    windows: list[WindowInfo],
) -> str:
    visible = ", ".join(
        f"pid={window.pid} title={window.title!r} class={window.class_name!r}"
        for window in windows
    ) or "<none>"
    lifecycle = f"exited={exit_code}" if exit_code is not None else "running"
    return (
        "timed out waiting for the expected window; "
        f"mode={mode!r} input={input_path.name!r} process={lifecycle}; "
        f"visible_windows={visible}"
    )


def launch_kite(
    kite_exe: Path,
    mode: str,
    input_path: Path,
    working_directory: Path,
) -> subprocess.Popen[str]:
    env = os.environ.copy()
    env["KITE_MINDMAP_ACCEPTANCE"] = mode
    env["KITE_MINDMAP_ACCEPTANCE_PATH"] = str(input_path)
    return subprocess.Popen(
        [str(kite_exe)],
        cwd=str(working_directory),
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        text=True,
        creationflags=CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0,
    )

def stop_process_tree(process: subprocess.Popen[str], executable: Path) -> None:
    candidates = []
    try:
        import psutil

        root = psutil.Process(process.pid)
        candidates = [root, *root.children(recursive=True)]
    except Exception:
        pass
    # Kill only processes rooted in the child we launched. Do not enumerate by
    # executable name, which could terminate an unrelated user session.
    owned = candidates
    for candidate in owned:
        try:
            candidate.terminate()
        except Exception:
            pass
    if owned:
        import psutil

        _, alive = psutil.wait_procs(owned, timeout=5)
        for candidate in alive:
            try:
                candidate.kill()
            except Exception:
                pass
    try:
        process.wait(timeout=2)
    except Exception:
        pass


def stop_xmind_processes(
    process: subprocess.Popen[str],
    xmind_exe: Path,
    existing_pids: set[int],
    package_stem: str,
) -> None:
    import psutil

    try:
        root = psutil.Process(process.pid)
        descendants = root.children(recursive=True)
    except Exception:
        descendants = []
    current_pids = current_executable_pids(xmind_exe)
    title_pids = {
        window.pid
        for window in enumerate_windows()
        if package_stem.lower() in window.title.lower()
    }
    # The launched process tree is owned by this capture. Detached XMind
    # renderer processes are included only when a new window is tied to the
    # unique acceptance package stem. Existing user XMind processes are excluded.
    candidate_pids = {process.pid} | {row.pid for row in descendants}
    candidate_pids |= (current_pids - existing_pids) & title_pids
    candidates = []
    for pid in sorted(candidate_pids):
        try:
            candidates.append(psutil.Process(pid))
        except Exception:
            continue
    for candidate in candidates:
        try:
            candidate.terminate()
        except Exception:
            pass
    _, alive = psutil.wait_procs(candidates, timeout=5) if candidates else ([], [])
    for candidate in alive:
        try:
            candidate.kill()
        except Exception:
            pass
    try:
        process.wait(timeout=2)
    except Exception:
        pass


def close_stale_acceptance_xmind_windows(xmind_exe: Path) -> int:
    """Close only windows with the exact reserved acceptance temp-name pattern."""
    import win32gui

    target = str(xmind_exe.resolve()).lower()
    pattern = re.compile(r"xmind-readback-[0-9a-f]{32}", re.IGNORECASE)
    closed = 0
    for window in enumerate_windows():
        if process_image(window.pid) == target and pattern.search(window.title):
            win32gui.PostMessage(window.hwnd, WM_CLOSE, 0, 0)
            closed += 1
    if closed:
        time.sleep(2)
    return closed


def title_matches_expectation(
    title: str, expectation: CaptureExpectation, input_path: Path
) -> bool:
    normalized = normalize_ocr_text(title)
    if any(
        normalize_ocr_text(term) not in normalized
        for term in expectation.window_title_terms
    ):
        return False
    if expectation.input_name_in_title and input_path.name not in title:
        return False
    return True


def capture_kite_window(
    kite_exe: Path,
    expectation: CaptureExpectation,
    input_path: Path,
    working_directory: Path,
    output_path: Path,
    *,
    repo_root: Path,
    capture_class: str,
    validation_class: str,
    ocr_command: str,
    ocr_language: str,
) -> dict[str, Any]:
    effective_expectation = effective_capture_expectation(
        expectation, validation_class
    )
    process = launch_kite(
        kite_exe, effective_expectation.mode, input_path, working_directory
    )
    try:
        try:
            window = wait_for_window(
                lambda candidate: candidate.pid == process.pid
                and title_matches_expectation(
                    candidate.title, effective_expectation, input_path
                )
            )
        except TimeoutError as error:
            expected_image = str(kite_exe.resolve()).lower()
            observed = [
                candidate
                for candidate in enumerate_windows()
                if candidate.pid == process.pid
                or process_image(candidate.pid) == expected_image
            ]
            raise TimeoutError(
                describe_window_wait_failure(
                    expectation.mode,
                    input_path,
                    process.poll(),
                    observed,
                )
            ) from error
        time.sleep(1.0)
        dpi = window_dpi(window.hwnd)
        width, height, digest, validation = capture_until_ready(
            window.hwnd,
            output_path,
            effective_expectation,
            actual_window_title=window.title,
            window_class=window.class_name,
            dpi=dpi,
            source_fixture_path=input_path,
            source_fixture_sha256=sha256_file(input_path),
            ocr_command=ocr_command,
            ocr_language=ocr_language,
            require_ocr=validation_class == "acceptance",
            live_process=True,
            title_required_fragment=input_path.name,
        )
        validation = attach_ocr_sidecar(
            validation, output_path.parent, expectation.id
        )
        return {
            "id": expectation.id,
            "mode": expectation.mode,
            "role": "kite-ui",
            "platform": "Windows",
            "artifact_role": expectation.artifact_role,
            "capture_class": capture_class,
            "validation_class": validation_class,
            "capture_backend": CAPTURE_BACKEND,
            "path": output_path.name,
            "input": portable_path(input_path, repo_root),
            "source_fixture_sha256": sha256_file(input_path),
            "fixture_sha256": sha256_file(expectation.fixture),
            "width": width,
            "height": height,
            "sha256": digest,
            "window": {
                "title": window.title,
                "class": window.class_name,
                "dpi": dpi,
                "scale": round(dpi / 96.0, 4),
            },
            "validation": validation,
        }
    finally:
        stop_process_tree(process, kite_exe)


def xmind_windows_for_executable(xmind_exe: Path) -> list[WindowInfo]:
    expected_image = str(xmind_exe.resolve()).lower()
    return [
        window
        for window in enumerate_windows()
        if window.class_name == "Chrome_WidgetWin_1"
        and process_image(window.pid) == expected_image
    ]


def xmind_window_is_readback(window: WindowInfo, package_stem: str) -> bool:
    return package_stem.lower() in window.title.lower()


def wait_for_xmind_readback_window(
    xmind_exe: Path,
    package_stem: str,
    timeout_seconds: float,
) -> WindowInfo:
    """Wait for either a new XMind window or an existing window's temporary tab."""
    deadline = time.monotonic() + timeout_seconds
    while time.monotonic() < deadline:
        candidates = [
            window
            for window in xmind_windows_for_executable(xmind_exe)
            if xmind_window_is_readback(window, package_stem)
        ]
        if candidates:
            return max(candidates, key=lambda row: row.area)
        time.sleep(0.5)
    raise TimeoutError(
        "timed out waiting for a rendered XMind window or tab tied to the live input"
    )


def xmind_capture_session_mode(
    window: WindowInfo,
    baseline_hwnds: set[int],
) -> str:
    return "existing-window-tab" if window.hwnd in baseline_hwnds else "new-window"


def xmind_window_restored(
    window: WindowInfo,
    *,
    original_title: str,
    package_stem: str,
) -> bool:
    return (
        package_stem.lower() not in window.title.lower()
        and window.title == original_title
    )


def wait_for_xmind_window_restoration(
    hwnd: int,
    *,
    original_title: str,
    package_stem: str,
    timeout_seconds: float,
) -> WindowInfo:
    deadline = time.monotonic() + timeout_seconds
    while time.monotonic() < deadline:
        for window in enumerate_windows():
            if window.hwnd == hwnd and xmind_window_restored(
                window,
                original_title=original_title,
                package_stem=package_stem,
            ):
                return window
        time.sleep(0.25)
    raise TimeoutError(
        "XMind temporary readback tab did not restore the original window title"
    )


def bring_window_to_foreground(hwnd: int) -> None:
    user32 = ctypes.windll.user32
    kernel32 = ctypes.windll.kernel32
    foreground = user32.GetForegroundWindow()
    current_thread = kernel32.GetCurrentThreadId()
    foreground_thread = (
        user32.GetWindowThreadProcessId(foreground, None) if foreground else 0
    )
    attached = False
    try:
        if foreground_thread and foreground_thread != current_thread:
            attached = bool(
                user32.AttachThreadInput(current_thread, foreground_thread, True)
            )
        user32.BringWindowToTop(hwnd)
        user32.ShowWindow(hwnd, 9)  # SW_RESTORE
        user32.SetForegroundWindow(hwnd)
        user32.SetActiveWindow(hwnd)
        user32.SetFocus(hwnd)
    finally:
        if attached:
            user32.AttachThreadInput(current_thread, foreground_thread, False)
    time.sleep(0.25)
    if user32.GetForegroundWindow() != hwnd:
        raise RuntimeError("refusing input because the target window is not foreground")


def send_window_ctrl_w(hwnd: int) -> None:
    user32 = ctypes.windll.user32
    bring_window_to_foreground(hwnd)
    try:
        user32.keybd_event(0x11, 0, 0, 0)  # VK_CONTROL down
        user32.keybd_event(0x57, 0, 0, 0)  # W down
        user32.keybd_event(0x57, 0, 0x0002, 0)  # W up
    finally:
        user32.keybd_event(0x11, 0, 0x0002, 0)  # VK_CONTROL up


def prepare_xmind_view_for_capture(hwnd: int) -> str:
    user32 = ctypes.windll.user32
    bring_window_to_foreground(hwnd)

    def ctrl_key(vk: int) -> None:
        try:
            user32.keybd_event(0x11, 0, 0, 0)  # VK_CONTROL down
            user32.keybd_event(vk, 0, 0, 0)
            user32.keybd_event(vk, 0, 0x0002, 0)
        finally:
            user32.keybd_event(0x11, 0, 0x0002, 0)  # VK_CONTROL up
        time.sleep(0.2)

    ctrl_key(0x52)  # Ctrl+R: center the root topic.
    for _ in range(2):
        ctrl_key(0xBD)  # Ctrl+-: zoom out to include nearby branches.
    time.sleep(0.75)
    return "center-root-zoom-out-2"


def close_existing_xmind_readback_tab(
    window: WindowInfo,
    *,
    original_title: str,
    package_stem: str,
    timeout_seconds: float,
) -> WindowInfo:
    """Close only the temporary tab created by this capture and wait for restore."""
    send_window_ctrl_w(window.hwnd)
    return wait_for_xmind_window_restoration(
        window.hwnd,
        original_title=original_title,
        package_stem=package_stem,
        timeout_seconds=timeout_seconds,
    )


def capture_xmind(
    xmind_exe: Path,
    expectation: CaptureExpectation,
    package_path: Path,
    display_input: Path,
    output_path: Path,
    *,
    repo_root: Path,
    xmind_info: dict[str, Any],
    xmind_user_data_dir: Path | None,
    capture_class: str,
    validation_class: str,
    ocr_command: str,
    ocr_language: str,
    overlay_attestation: str,
    timeout_seconds: float,
) -> dict[str, Any]:
    effective_expectation = effective_capture_expectation(
        expectation, validation_class
    )
    wait_for_no_xmind_processes()
    profile_session_prepared = prepare_xmind_profile_session(xmind_user_data_dir)
    baseline_windows = xmind_windows_for_executable(xmind_exe)
    baseline_by_hwnd = {window.hwnd: window for window in baseline_windows}
    baseline_hwnds = set(baseline_by_hwnd)
    existing_pids = current_executable_pids(xmind_exe)
    process = subprocess.Popen(
        xmind_launch_arguments(
            xmind_exe,
            package_path,
            xmind_user_data_dir=xmind_user_data_dir,
        ),
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        text=True,
        creationflags=CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0,
    )
    try:
        window = wait_for_xmind_readback_window(
            xmind_exe,
            package_path.stem,
            timeout_seconds,
        )
        process_verification = verify_xmind_process(
            window.pid,
            xmind_exe,
            xmind_user_data_dir,
            repo_root=repo_root,
        )
        view_preparation = prepare_xmind_view_for_capture(window.hwnd)
        session_mode = xmind_capture_session_mode(window, baseline_hwnds)
        original_title = (
            baseline_by_hwnd[window.hwnd].title
            if session_mode == "existing-window-tab"
            else ""
        )
        capture_failure: Exception | None = None
        width = height = 0
        digest = ""
        validation: dict[str, Any] = {}
        try:
            dpi = window_dpi(window.hwnd)
            width, height, digest, validation = capture_until_ready(
                window.hwnd,
                output_path,
                effective_expectation,
                actual_window_title=window.title,
                window_class=window.class_name,
                dpi=dpi,
                source_fixture_path=expectation.fixture,
                source_fixture_sha256=sha256_file(expectation.fixture),
                ocr_command=ocr_command,
                ocr_language=ocr_language,
                require_ocr=validation_class == "acceptance",
                live_process=True,
                title_required_fragment=package_path.stem,
                overlay_attestation=overlay_attestation,
                timeout_seconds=min(timeout_seconds, 90.0),
            )
        except Exception as error:
            capture_failure = error

        restored_window: WindowInfo | None = None
        restore_failure: Exception | None = None
        if session_mode == "existing-window-tab":
            try:
                restored_window = close_existing_xmind_readback_tab(
                    window,
                    original_title=original_title,
                    package_stem=package_path.stem,
                    timeout_seconds=min(timeout_seconds, 20.0),
                )
            except Exception as error:
                restore_failure = error
        if restore_failure is not None:
            if capture_failure is not None:
                raise RuntimeError(
                    f"XMind capture failed ({capture_failure}); "
                    f"temporary-tab cleanup also failed ({restore_failure})"
                ) from capture_failure
            raise restore_failure
        if capture_failure is not None:
            raise capture_failure

        validation = attach_ocr_sidecar(
            validation, output_path.parent, expectation.id
        )
        return {
            "id": expectation.id,
            "mode": expectation.mode,
            "role": "xmind-readback",
            "platform": "Windows",
            "artifact_role": expectation.artifact_role,
            "capture_class": capture_class,
            "validation_class": validation_class,
            "capture_backend": CAPTURE_BACKEND,
            "path": output_path.name,
            "input": portable_path(display_input, repo_root),
            "source_artifact_sha256": sha256_file(display_input),
            "source_fixture_sha256": sha256_file(expectation.fixture),
            "fixture_sha256": sha256_file(expectation.fixture),
            "xmind_executable_sha256": xmind_info.get("sha256"),
            "xmind_installer_sha256": (
                xmind_info.get("installer", {}).get("sha256")
            ),
            "xmind_version": xmind_info.get("version"),
            "xmind_build": xmind_info.get("build"),
            "width": width,
            "height": height,
            "sha256": digest,
            "window": {
                "title": window.title,
                "class": window.class_name,
                "dpi": window_dpi(window.hwnd),
                "scale": round(window_dpi(window.hwnd) / 96.0, 4),
            },
            "xmind_session": {
                "mode": session_mode,
                "original_window_title": original_title or None,
                "target_window_title": window.title,
                "process": process_verification,
                "profile_session_state_prepared": profile_session_prepared,
                "view_preparation": view_preparation,
                "restored": (
                    restored_window is not None
                    or session_mode == "new-window"
                ),
                "restored_window_title": (
                    restored_window.title if restored_window is not None else None
                ),
            },
            "validation": validation,
        }
    finally:
        stop_xmind_processes(process, xmind_exe, existing_pids, package_path.stem)


def capture_prebuilt(
    source_image: Path,
    expectation: CaptureExpectation,
    output_path: Path,
    *,
    repo_root: Path,
    capture_class: str,
    validation_class: str,
    ocr_command: str,
    ocr_language: str,
    xmind_info: dict[str, Any],
) -> dict[str, Any]:
    shutil.copy2(source_image, output_path)
    with Image.open(output_path) as image:
        width, height = image.size
    observation = run_ocr(output_path, ocr_command, ocr_language)
    dpi = system_dpi()
    validation = validate_capture_artifact(
        output_path,
        expectation,
        actual_window_title=None,
        window_class=None,
        dpi=dpi,
        source_fixture_path=expectation.fixture,
        source_fixture_sha256=sha256_file(expectation.fixture),
        ocr_observation=observation,
        require_ocr=validation_class == "acceptance",
        live_process=False,
    )
    validation = attach_ocr_sidecar(validation, output_path.parent, expectation.id)
    return {
        "id": expectation.id,
        "mode": expectation.mode,
        "role": "xmind-readback",
        "platform": "Windows",
        "artifact_role": expectation.artifact_role,
        "capture_class": capture_class,
        "validation_class": validation_class,
        "capture_backend": CAPTURE_BACKEND,
        "capture_source": "prebuilt",
        "path": output_path.name,
        "input": portable_path(expectation.fixture, repo_root),
        "source_artifact_sha256": sha256_file(expectation.fixture),
        "source_fixture_sha256": sha256_file(expectation.fixture),
        "fixture_sha256": sha256_file(expectation.fixture),
        "xmind_executable_sha256": xmind_info.get("sha256"),
        "xmind_version": xmind_info.get("version"),
        "xmind_build": xmind_info.get("build"),
        "width": width,
        "height": height,
        "sha256": sha256_file(output_path),
        "window": {
            "title": None,
            "class": None,
            "dpi": dpi,
            "scale": round(dpi / 96.0, 4),
        },
        "validation": validation,
    }

def make_base_manifest(
    *,
    repo_root: Path,
    git: dict[str, Any],
    environment: dict[str, Any],
    xmind_info: dict[str, Any],
    xmind_user_data_dir: Path | None,
    expectations: dict[str, CaptureExpectation],
    expectations_path: Path,
    kite_exe: Path,
    cargo_features: tuple[str, ...],
    capture_class: str,
    validation_class: str,
    physical_attestation: str,
    skips: list[str],
) -> dict[str, Any]:
    limitations: list[str] = []
    if capture_class != "physical":
        limitations.append(
            f"{capture_class} capture cannot satisfy the physical-machine release gate"
        )
    if physical_attestation != PHYSICAL_ATTESTATION:
        limitations.append("physical-hardware attestation is absent or incorrect")
    if not xmind_info.get("version_matches_required"):
        limitations.append(
            f"XMind {xmind_info.get('version') or 'unknown'} does not match required "
            f"{REQUIRED_XMIND_VERSION}"
        )
    if not xmind_info.get("declaration_matches_detection"):
        limitations.append("declared XMind version/build differs from executable identity")
    installer = xmind_info.get("installer", {})
    if installer.get("matches_required") is not True:
        limitations.append(
            "XMind Windows installer does not match the pinned 27.01.05089 "
            "build 202611160719 SHA-256"
        )
    if skips:
        limitations.append("required capture steps were skipped: " + ", ".join(skips))
    return {
        "schema_version": SCHEMA_VERSION,
        "kind": "mindmap-screenshot-manifest",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "capture_class": capture_class,
        "validation_class": validation_class,
        "acceptance_validated": False,
        "release_gate_eligible": False,
        "git": git,
        "cargo": {
            "features": list(cargo_features),
            "features_provenance": "declared CLI arguments; not embedded in binary",
            "binary": {
                "path": portable_path(kite_exe, repo_root),
                "sha256": sha256_file(kite_exe) if kite_exe.is_file() else None,
            },
        },
        "environment": environment,
        "xmind": {
            **xmind_info,
            "path": portable_path(Path(str(xmind_info["path"])), repo_root),
            "launch": xmind_launch_provenance(repo_root, xmind_user_data_dir),
        },
        "scripts": [
            {
                "path": portable_path(Path(__file__).resolve(), repo_root),
                "sha256": sha256_file(Path(__file__).resolve()),
            },
            {
                "path": portable_path(expectations_path, repo_root),
                "sha256": sha256_file(expectations_path),
            },
        ],
        "fixtures": [
            {
                "capture_id": expectation.id,
                "path": portable_path(expectation.fixture, repo_root),
                "sha256": sha256_file(expectation.fixture),
            }
            for expectation in expectations.values()
        ],
        "physical_attestation": physical_attestation or None,
        "skips": skips,
        "captures": [],
        "limitations": limitations,
        "validation": {
            "status": "running",
            "passed": False,
            "accepted": False,
            "diagnostic_capture_completed": False,
            "failures": [],
            "limitations": limitations,
        },
    }


def _is_sha256(value: Any) -> bool:
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value) is not None


def _verify_manifest_fixtures(
    manifest: dict[str, Any],
    expectations: dict[str, CaptureExpectation],
    repo_root: Path,
) -> list[str]:
    failures: list[str] = []
    fixtures = manifest.get("fixtures")
    if not isinstance(fixtures, list):
        return ["fixtures must be an array"]
    rows: dict[str, list[dict[str, Any]]] = {}
    for row in fixtures:
        if not isinstance(row, dict):
            failures.append("fixtures entries must be objects")
            continue
        capture_id = row.get("capture_id")
        if not isinstance(capture_id, str) or not capture_id:
            failures.append("fixtures entry is missing capture_id")
            continue
        rows.setdefault(capture_id, []).append(row)
        if capture_id not in expectations:
            failures.append(f"fixtures references unknown capture id {capture_id!r}")
    for expectation in expectations.values():
        matching = rows.get(expectation.id, [])
        if len(matching) != 1:
            failures.append(
                f"{expectation.id}: expected exactly one fixture binding, got {len(matching)}"
            )
            continue
        row = matching[0]
        expected_path = portable_path(expectation.fixture, repo_root)
        expected_hash = sha256_file(expectation.fixture)
        if row.get("path") != expected_path:
            failures.append(f"{expectation.id}: fixture path does not match expectation")
        if row.get("sha256") != expected_hash:
            failures.append(f"{expectation.id}: fixture SHA-256 does not match expectation")
    return failures


def _verify_capture_record(
    record: dict[str, Any],
    artifact_dir: Path,
    expectation: CaptureExpectation,
    *,
    require_acceptance: bool,
) -> dict[str, Any]:
    failures: list[str] = []
    capture_id = expectation.id
    expected_fields = {
        "role": expectation.role,
        "mode": expectation.mode,
        "artifact_role": expectation.artifact_role,
        "platform": "Windows",
    }
    for field, expected in expected_fields.items():
        if record.get(field) != expected:
            failures.append(
                f"{capture_id}: {field} must be {expected!r}, got {record.get(field)!r}"
            )
    expected_filename = f"{capture_id}.png"
    if record.get("path") != expected_filename:
        failures.append(
            f"{capture_id}: path must be exactly {expected_filename!r}"
        )
    capture_path: Path | None = None
    try:
        capture_path = resolve_artifact_relative_path(
            artifact_dir, record.get("path"), label=f"{capture_id}.path"
        )
    except ValueError as error:
        failures.append(f"{capture_id}: {error}")
    actual_hash: str | None = None
    structure_passed = False
    pixels_passed = False
    actual_width = 0
    actual_height = 0
    if capture_path is not None:
        if not capture_path.is_file():
            failures.append(f"{capture_id}: capture is missing: {record.get('path')}")
        else:
            actual_hash = sha256_file(capture_path)
            if actual_hash != record.get("sha256"):
                failures.append(f"{capture_id}: capture sha256 mismatch")
            structure = validate_png_structure(
                capture_path,
                minimum_width=expectation.minimum_width,
                minimum_height=expectation.minimum_height,
            )
            actual_width = int(structure.get("width", 0))
            actual_height = int(structure.get("height", 0))
            structure_passed = bool(structure["passed"])
            if not structure_passed:
                failures.extend(
                    f"{capture_id}: structure: {value}"
                    for value in structure["failures"]
                )
            pixels = analyze_pixels(
                capture_path,
                default_region(expectation.mode, actual_width, actual_height),
                minimum_foreground_ratio=MIN_FOREGROUND_RATIO,
                minimum_edge_ratio=MIN_EDGE_RATIO,
                minimum_luminance_stddev=MIN_LUMINANCE_STDDEV,
                minimum_quantized_colors=MIN_QUANTIZED_COLORS,
            )
            pixels_passed = bool(pixels["passed"])
            if not pixels_passed:
                failures.extend(
                    f"{capture_id}: pixels: {value}" for value in pixels["failures"]
                )
            if (record.get("width"), record.get("height")) != (
                actual_width,
                actual_height,
            ):
                failures.append(f"{capture_id}: capture dimensions mismatch")

    expected_fixture_sha256 = sha256_file(expectation.fixture)
    if record.get("fixture_sha256") != expected_fixture_sha256:
        failures.append(f"{capture_id}: fixture SHA-256 does not match expectation")
    if not _is_sha256(record.get("source_fixture_sha256")):
        failures.append(f"{capture_id}: source_fixture_sha256 is missing or invalid")

    validation = record.get("validation", {})
    evidence = validation.get("evidence", {}) if isinstance(validation, dict) else {}
    title = evidence.get("window_title")
    evidence_passed = False
    if require_acceptance:
        title_failures: list[str] = []
        if not isinstance(title, str) or not title.strip():
            title_failures.append("live window title is missing")
        else:
            normalized_title = normalize_ocr_text(title)
            for term in expectation.window_title_terms:
                if normalize_ocr_text(term) not in normalized_title:
                    title_failures.append(f"window title is missing {term!r}")
            if expectation.input_name_in_title:
                input_name = PureWindowsPath(str(record.get("input") or "")).name
                if not input_name or input_name not in title:
                    title_failures.append(
                        f"window title is not bound to input name {input_name!r}"
                    )
            if expectation.xmind_input_stem_in_title and not re.search(
                r"xmind-readback-[0-9a-f]{32}", title, re.IGNORECASE
            ):
                title_failures.append(
                    "XMind window title is not bound to an acceptance temp stem"
                )
        if evidence.get("live_process") is not True:
            title_failures.append("capture is not tied to a live observed process/window")
        if title_failures:
            failures.extend(f"{capture_id}: {value}" for value in title_failures)
        else:
            evidence_passed = True

    ocr = validation.get("ocr", {}) if isinstance(validation, dict) else {}
    ocr_passed = False
    overlay_passed = expectation.mode != "xmind"
    session_passed = expectation.mode != "xmind"
    if expectation.mode == "xmind" and require_acceptance:
        overlays = validation.get("overlays", {}) if isinstance(validation, dict) else {}
        if not isinstance(overlays, dict) or overlays.get("passed") is not True:
            failures.append(f"{capture_id}: XMind overlay validation did not pass")
        elif overlays.get("attestation") != XMIND_OVERLAY_ATTESTATION:
            failures.append(f"{capture_id}: XMind overlay attestation is missing or wrong")
        else:
            overlay_passed = True
        session = record.get("xmind_session")
        if not isinstance(session, dict):
            failures.append(f"{capture_id}: XMind capture session evidence is missing")
        elif session.get("mode") not in ("existing-window-tab", "new-window"):
            failures.append(f"{capture_id}: XMind capture session mode is invalid")
        elif session.get("restored") is not True:
            failures.append(f"{capture_id}: XMind temporary readback tab was not restored")
        elif session.get("mode") == "existing-window-tab" and not session.get(
            "original_window_title"
        ):
            failures.append(f"{capture_id}: original XMind window title was not recorded")
        else:
            session_passed = True
    text_path = ocr.get("text_path")
    expected_text_path = f"ocr/{capture_id}.txt"
    if isinstance(text_path, str) and text_path:
        if text_path.replace("\\", "/") != expected_text_path:
            failures.append(
                f"{capture_id}: OCR text_path must be exactly {expected_text_path!r}"
            )
        try:
            sidecar = resolve_artifact_relative_path(
                artifact_dir, text_path, label=f"{capture_id}.text_path"
            )
        except ValueError as error:
            failures.append(f"{capture_id}: {error}")
        else:
            if not sidecar.is_file():
                failures.append(f"{capture_id}: OCR evidence file is missing")
            elif sha256_file(sidecar) != ocr.get("text_sha256"):
                failures.append(f"{capture_id}: OCR evidence hash mismatch")
            else:
                result = match_terms(
                    sidecar.read_text(encoding="utf-8"),
                    expectation.required_ocr_terms,
                )
                ocr_passed = bool(result["passed"])
                if not ocr_passed:
                    failures.append(
                        f"{capture_id}: OCR evidence lacks {result['missing_terms']}"
                    )
                if expectation.mode == "xmind" and require_acceptance:
                    overlays = validation.get("overlays", {})
                    actual_overlay = xmind_overlay_observation(
                        sidecar.read_text(encoding="utf-8"),
                        str(overlays.get("attestation") or ""),
                    )
                    overlay_passed = bool(actual_overlay["passed"])
                    if not overlay_passed:
                        failures.append(
                            f"{capture_id}: XMind overlay evidence failed: "
                            f"found_terms={actual_overlay['found_terms']}"
                        )
    elif require_acceptance:
        failures.append(f"{capture_id}: OCR evidence sidecar is missing")

    acceptance_passed = bool(
        structure_passed
        and pixels_passed
        and evidence_passed
        and ocr_passed
        and overlay_passed
        and session_passed
        and record.get("capture_class") is not None
        and record.get("validation_class") is not None
    )
    return {
        "failures": failures,
        "actual_hash": actual_hash,
        "acceptance_passed": acceptance_passed,
    }


def evaluate_manifest(
    manifest: dict[str, Any],
    artifact_dir: Path,
    expectations: dict[str, CaptureExpectation],
    *,
    repo_root: Path,
    require_acceptance: bool,
) -> dict[str, Any]:
    failures: list[str] = []
    limitations = list(manifest.get("limitations", []))
    capture_class = manifest.get("capture_class")
    validation_class = manifest.get("validation_class")
    if capture_class not in CAPTURE_ENVIRONMENTS:
        failures.append("capture_class must be ci, hosted, or physical")
    if validation_class not in VALIDATION_CLASSES:
        failures.append("validation_class must be diagnostic or acceptance")
    if manifest.get("schema_version") != SCHEMA_VERSION:
        failures.append(f"schema_version must be {SCHEMA_VERSION}")
    git = manifest.get("git", {})
    if not git.get("commit"):
        failures.append("git.commit is required")
    if "working_tree_dirty" not in git:
        failures.append("git.working_tree_dirty is required")
    if require_acceptance and git.get("working_tree_dirty") is not False:
        failures.append("acceptance requires git.working_tree_dirty=false")
    cargo = manifest.get("cargo", {})
    if not cargo.get("binary", {}).get("sha256"):
        failures.append("cargo binary SHA-256 is required")
    if not cargo.get("features"):
        failures.append("cargo features are required")
    failures.extend(_verify_manifest_fixtures(manifest, expectations, repo_root))

    captures = manifest.get("captures", [])
    if not isinstance(captures, list) or not captures:
        failures.append("at least one capture is required")
        captures = []
    actual_hashes: dict[str, str] = {}
    capture_ids: set[str] = set()
    for index, record in enumerate(captures):
        if not isinstance(record, dict):
            failures.append(f"captures[{index}] must be an object")
            continue
        capture_id = record.get("id")
        if not isinstance(capture_id, str) or not capture_id:
            failures.append(f"captures[{index}] has a missing id")
            continue
        if capture_id in capture_ids:
            failures.append(f"captures[{index}] has duplicate id {capture_id!r}")
            continue
        capture_ids.add(capture_id)
        expectation = expectations.get(capture_id)
        if expectation is None:
            failures.append(f"unknown capture id: {capture_id}")
            continue
        if record.get("capture_class") != capture_class:
            failures.append(f"{capture_id}: capture_class does not match manifest")
        if record.get("validation_class") != validation_class:
            failures.append(f"{capture_id}: validation_class does not match manifest")
        verified = _verify_capture_record(
            record,
            artifact_dir,
            effective_capture_expectation(
                expectation, str(validation_class)
            ),
            require_acceptance=require_acceptance,
        )
        failures.extend(verified["failures"])
        actual_hash = verified["actual_hash"]
        if actual_hash:
            if actual_hash in actual_hashes:
                failures.append(
                    f"capture screenshot reused by {actual_hashes[actual_hash]} "
                    f"and {capture_id}"
                )
            else:
                actual_hashes[actual_hash] = capture_id
        if require_acceptance and not verified["acceptance_passed"]:
            failures.append(f"{capture_id}: capture acceptance validation did not pass")

    if require_acceptance:
        required_ids = {
            expectation.id
            for expectation in expectations.values()
            if expectation.required_for_acceptance
        }
        missing = sorted(required_ids - capture_ids)
        if missing:
            failures.append("required captures are missing: " + ", ".join(missing))
        if manifest.get("skips"):
            failures.append(
                "required capture steps were skipped: " + ", ".join(manifest["skips"])
            )
        if capture_class != "physical":
            failures.append("acceptance requires capture_class=physical")
        if manifest.get("physical_attestation") != PHYSICAL_ATTESTATION:
            failures.append(
                "acceptance requires the exact physical-hardware attestation"
            )
        xmind = manifest.get("xmind", {})
        detected_version = normalize_xmind_release(xmind.get("detected_version"))
        detected_build = xmind.get("detected_build")
        if not xmind.get("detected_version"):
            failures.append("acceptance requires a detected XMind version")
        elif detected_version != REQUIRED_XMIND_VERSION:
            failures.append(
                f"detected XMind version must be {REQUIRED_XMIND_VERSION}; "
                f"observed {xmind.get('detected_version')!r}"
            )
        if not detected_build:
            failures.append("acceptance requires a detected XMind build")
        elif detected_build != REQUIRED_XMIND_WINDOWS_BUILD:
            failures.append(
                f"detected XMind build must be {REQUIRED_XMIND_WINDOWS_BUILD}; "
                f"observed {detected_build!r}"
            )
        if not xmind.get("sha256"):
            failures.append("acceptance requires XMind executable SHA-256")
        installer = xmind.get("installer", {})
        if installer.get("matches_required") is not True:
            message = (
                "XMind Windows installer does not match the pinned 27.01.05089 "
                "build 202611160719 SHA-256"
            )
            failures.append(message)
            if message not in limitations:
                limitations.append(message)
        if installer.get("sha256") != REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256:
            failures.append("XMind Windows installer SHA-256 differs from repository pin")
        if installer.get("version_matches_required") is not True:
            failures.append("XMind Windows installer version differs from repository pin")
        if installer.get("build_matches_required") is not True:
            failures.append("XMind Windows installer build differs from repository pin")
        if xmind.get("installer_pin_status") != "pinned":
            failures.append("XMind installer pin status is inconsistent")
        if not xmind.get("declaration_matches_detection"):
            failures.append(
                "declared XMind version/build differs from detected executable identity"
            )
        if xmind.get("quick_start_overlay_dismissed") is not True:
            failures.append("XMind quick-start/repair overlay was not dismissed")
        if xmind.get("capture_session_restored") is not True:
            failures.append("XMind temporary readback tab restoration is not verified")
        launch_profile = xmind.get("launch", {}).get("user_data_dir")
        for record in captures:
            if not isinstance(record, dict) or record.get("role") != "xmind-readback":
                continue
            if record.get("xmind_version") != xmind.get("detected_version"):
                failures.append(
                    f"{record.get('id')}: XMind capture version does not match detected version"
                )
            if record.get("xmind_build") != detected_build:
                failures.append(
                    f"{record.get('id')}: XMind capture build does not match detected build"
                )
            if record.get("xmind_executable_sha256") != xmind.get("sha256"):
                failures.append(
                    f"{record.get('id')}: XMind capture executable hash does not match manifest"
                )
            if record.get("xmind_installer_sha256") != installer.get("sha256"):
                failures.append(
                    f"{record.get('id')}: XMind capture installer hash does not match manifest"
                )
            if launch_profile:
                session = record.get("xmind_session")
                process = session.get("process") if isinstance(session, dict) else None
                if not isinstance(process, dict):
                    failures.append(
                        f"{record.get('id')}: XMind process provenance is missing"
                    )
                    continue
                if process.get("user_data_dir_verified") is not True:
                    failures.append(
                        f"{record.get('id')}: XMind dedicated profile was not verified"
                    )
                if process.get("user_data_dir") != launch_profile:
                    failures.append(
                        f"{record.get('id')}: XMind process profile does not match manifest"
                    )
                if process.get("executable") != xmind.get("path"):
                    failures.append(
                        f"{record.get('id')}: XMind process executable does not match manifest"
                    )
                if process.get("executable_sha256") != xmind.get("sha256"):
                    failures.append(
                        f"{record.get('id')}: XMind process executable hash does not match manifest"
                    )
                if session.get("profile_session_state_prepared") is not True:
                    failures.append(
                        f"{record.get('id')}: XMind profile session state was not prepared"
                    )
                if not session.get("view_preparation"):
                    failures.append(
                        f"{record.get('id')}: XMind view preparation is missing"
                    )
    accepted = bool(require_acceptance and not failures)
    status = (
        "passed" if accepted else "diagnostic" if not require_acceptance else "failed"
    )
    return {
        "status": status,
        "passed": accepted,
        "accepted": accepted,
        "diagnostic_capture_completed": bool(captures) and not failures,
        "failures": [] if accepted else failures,
        "limitations": limitations,
    }


def audit_capture_manifest(
    manifest_path: Path,
    *,
    repo_root: Path,
    expectations_path: Path,
    require_acceptance: bool = False,
) -> dict[str, Any]:
    try:
        manifest = read_json(manifest_path)
    except Exception as error:
        return {
            "passed": False,
            "accepted": False,
            "failures": [f"invalid manifest JSON: {error}"],
            "manifest": {},
        }
    expectations = load_expectations(expectations_path, repo_root)
    report = evaluate_manifest(
        manifest,
        manifest_path.parent,
        expectations,
        repo_root=repo_root,
        require_acceptance=require_acceptance,
    )
    report["manifest"] = manifest
    return report

def _safe_sibling(path: Path, parent: Path, prefix: str) -> Path:
    resolved_parent = parent.resolve()
    resolved = path.resolve(strict=False)
    if resolved.parent != resolved_parent or not resolved.name.startswith(prefix):
        raise RuntimeError(f"unsafe evidence path outside intended parent: {resolved}")
    return resolved


def recover_interrupted_publish(output_dir: Path) -> Path | None:
    """Restore the newest sibling backup when a prior publish left output absent."""
    output_dir = output_dir.resolve()
    if output_dir.exists():
        return None
    candidates = sorted(
        output_dir.parent.glob(f"{output_dir.name}.backup-*"),
        key=lambda path: path.stat().st_mtime,
        reverse=True,
    )
    for candidate in candidates:
        safe = _safe_sibling(
            candidate,
            output_dir.parent,
            output_dir.name + ".backup-",
        )
        if safe.is_dir():
            os.replace(safe, output_dir)
            return output_dir
    return None


def finalize_capture_directory(
    staging_dir: Path,
    output_dir: Path,
    *,
    acceptance_passed: bool,
    diagnostic_completed: bool,
    timestamp: str | None = None,
) -> Path:
    """Publish with replace-with-backup, preserving existing or rejected evidence."""
    output_dir = output_dir.resolve()
    output_dir.parent.mkdir(parents=True, exist_ok=True)
    staging_dir = staging_dir.resolve()
    if staging_dir.parent != output_dir.parent:
        raise RuntimeError("staging and output directories must share a parent")

    if acceptance_passed or diagnostic_completed:
        destination = output_dir
    else:
        stamp = timestamp or datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        destination = _safe_sibling(
            output_dir.with_name(
                f"{output_dir.name}.rejected-{stamp}-{uuid.uuid4().hex[:8]}"
            ),
            output_dir.parent,
            output_dir.name + ".rejected-",
        )

    backup: Path | None = None
    if destination.exists():
        backup = _safe_sibling(
            destination.with_name(f"{destination.name}.backup-{uuid.uuid4().hex}"),
            destination.parent,
            destination.name + ".backup-",
        )
        os.replace(destination, backup)
    try:
        os.replace(staging_dir, destination)
    except Exception:
        if backup is not None and backup.exists() and not destination.exists():
            os.replace(backup, destination)
        raise
    if backup is not None and backup.exists():
        shutil.rmtree(backup)
    return destination


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser()
    repo_default = Path(__file__).resolve().parents[2]
    parser.add_argument("--repo-root", type=Path, default=repo_default)
    parser.add_argument(
        "--kite-exe",
        type=Path,
        default=repo_default / "target" / "debug" / "kite-explorer.exe",
    )
    parser.add_argument(
        "--xmind-exe",
        type=Path,
        default=Path(os.environ.get("LOCALAPPDATA", ""))
        / "Programs"
        / "Xmind"
        / "Xmind.exe",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=repo_default / "target" / "mindmap-acceptance",
    )
    parser.add_argument("--capture-mode", choices=sorted(VALIDATION_CLASSES))
    parser.add_argument(
        "--capture-environment", choices=sorted(CAPTURE_ENVIRONMENTS)
    )
    parser.add_argument("--skip-kite", action="store_true")
    parser.add_argument("--skip-xmind", action="store_true")
    parser.add_argument(
        "--capability-fixture",
        type=Path,
        default=repo_default
        / "tests"
        / "fixtures"
        / "mindmap"
        / "kite-rust-gpui-capability.xmind",
    )
    parser.add_argument(
        "--advanced-fixture",
        type=Path,
        default=repo_default
        / "tests"
        / "fixtures"
        / "mindmap"
        / "acceptance"
        / "kite-mindmap-advanced-objects.xmind",
    )
    parser.add_argument(
        "--evidence-class",
        choices=["hosted-windows", "physical-windows"],
        default="hosted-windows",
        help="Compatibility alias; it never proves physical hardware itself.",
    )
    parser.add_argument("--physical-attestation", default="")
    parser.add_argument("--xmind-close-existing", action="store_true")
    parser.add_argument(
        "--xmind-user-data-dir",
        type=Path,
        help=(
            "Dedicated XMind profile directory. When supplied, it is passed "
            "to XMind as one --user-data-dir=<path> argument."
        ),
    )
    parser.add_argument("--xmind-timeout", type=float, default=90.0)
    parser.add_argument("--xmind-version", default="")
    parser.add_argument("--xmind-build", default="")
    parser.add_argument(
        "--xmind-installer",
        type=Path,
        help="Official Windows XMind installer used to verify build/hash identity.",
    )
    parser.add_argument(
        "--xmind-overlay-attestation",
        default="",
        help="Exact operator attestation that XMind overlays were dismissed.",
    )
    parser.add_argument(
        "--xmind-capability-input",
        type=Path,
        help="Kite-written capability output to capture in XMind.",
    )
    parser.add_argument(
        "--xmind-advanced-input",
        type=Path,
        help="Kite-written advanced-object output to capture in XMind.",
    )
    parser.add_argument(
        "--xmind-image",
        type=Path,
        help="Diagnostic-only prebuilt capture path; acceptance rejects it.",
    )
    parser.add_argument("--ocr-command", default=os.environ.get("TESSERACT_CMD", ""))
    parser.add_argument("--ocr-language", default="eng")
    parser.add_argument(
        "--cargo-features",
        default=",".join(DEFAULT_CARGO_FEATURES),
        help="Comma-separated build features to record as declared provenance.",
    )
    parser.add_argument(
        "--expectations",
        type=Path,
        default=repo_default / EXPECTATIONS_PATH,
    )
    return parser.parse_args()


def resolve_capture_settings(args: argparse.Namespace) -> tuple[str, str]:
    if args.capture_environment:
        capture_class = args.capture_environment
    elif args.evidence_class == "physical-windows":
        capture_class = "physical"
    elif os.environ.get("CI"):
        capture_class = "ci"
    else:
        capture_class = "hosted"
    validation_class = args.capture_mode or (
        "acceptance" if args.evidence_class == "physical-windows" else "diagnostic"
    )
    return capture_class, validation_class

def main() -> int:
    if os.name != "nt":
        raise RuntimeError(
            "mindmap_screenshots.py captures native Windows HWNDs only"
        )
    enable_dpi_awareness()
    args = parse_args()
    repo_root = args.repo_root.resolve()
    kite_exe = args.kite_exe.resolve()
    xmind_exe = args.xmind_exe.resolve()
    xmind_user_data_dir = (
        args.xmind_user_data_dir.expanduser().resolve()
        if args.xmind_user_data_dir is not None
        else None
    )
    if xmind_user_data_dir is not None and not xmind_user_data_dir.is_dir():
        raise FileNotFoundError(
            f"XMind user data directory is missing or not a directory: "
            f"{xmind_user_data_dir}"
        )
    output_dir = args.output_dir.resolve()
    expectations_path = args.expectations.resolve()
    expectations = load_expectations(expectations_path, repo_root)
    capture_class, validation_class = resolve_capture_settings(args)
    cargo_features = tuple(
        value.strip()
        for value in str(args.cargo_features).split(",")
        if value.strip()
    )
    xmind_info = xmind_identity(
        xmind_exe,
        installer=args.xmind_installer,
        declared_version=args.xmind_version,
        declared_build=args.xmind_build,
    )
    environment = environment_snapshot(args.ocr_command, args.ocr_language)
    skips: list[str] = []
    if args.skip_kite:
        skips.append("kite")
    if args.skip_xmind:
        skips.append("xmind")
    manifest = make_base_manifest(
        repo_root=repo_root,
        git=git_snapshot(repo_root),
        environment=environment,
        xmind_info=xmind_info,
        xmind_user_data_dir=xmind_user_data_dir,
        expectations=expectations,
        expectations_path=expectations_path,
        kite_exe=kite_exe,
        cargo_features=cargo_features,
        capture_class=capture_class,
        validation_class=validation_class,
        physical_attestation=args.physical_attestation,
        skips=skips,
    )
    output_dir.parent.mkdir(parents=True, exist_ok=True)
    recover_interrupted_publish(output_dir)
    staging_dir = output_dir.parent / f".{output_dir.name}.staging-{uuid.uuid4().hex}"
    staging_dir.mkdir(parents=True)
    captures: list[dict[str, Any]] = []
    manifest["captures"] = captures
    operational_error: str | None = None
    try:
        if not args.skip_kite:
            if not kite_exe.is_file():
                raise FileNotFoundError(
                    f"{kite_exe} is missing; build with "
                    "--features windows-ui,mindmap-acceptance"
                )
            kite_captures = [
                (
                    "windows-conversion-preview",
                    expectations["windows-conversion-preview"].fixture,
                ),
                ("windows-text-preview", expectations["windows-text-preview"].fixture),
                (
                    "windows-mindmap-editor",
                    expectations["windows-mindmap-editor"].fixture,
                ),
                ("windows-capability-editor", args.capability_fixture.resolve()),
                (
                    "windows-advanced-objects-editor",
                    args.advanced_fixture.resolve(),
                ),
            ]
            for capture_id, input_path in kite_captures:
                expectation = expectations[capture_id]
                if not input_path.is_file():
                    raise FileNotFoundError(input_path)
                captures.append(
                    capture_kite_window(
                        kite_exe,
                        expectation,
                        input_path,
                        staging_dir,
                        staging_dir / f"{capture_id}.png",
                        repo_root=repo_root,
                        capture_class=capture_class,
                        validation_class=validation_class,
                        ocr_command=args.ocr_command,
                        ocr_language=args.ocr_language,
                    )
                )

        supplied = [
            (
                "windows-xmind-capability",
                args.xmind_capability_input,
            ),
            (
                "windows-xmind-advanced-objects",
                args.xmind_advanced_input,
            ),
        ]
        supplied = [row for row in supplied if row[1] is not None]
        if supplied:
            if args.skip_xmind:
                raise RuntimeError(
                    "release XMind inputs require XMind capture; remove --skip-xmind"
                )
            if not xmind_exe.is_file():
                raise FileNotFoundError(xmind_exe)
            if args.xmind_close_existing:
                close_stale_acceptance_xmind_windows(xmind_exe)
            for capture_id, package_path in supplied:
                package_path = Path(package_path).resolve()
                if not package_path.is_file():
                    raise FileNotFoundError(package_path)
                temp_package = (
                    staging_dir / f"xmind-readback-{uuid.uuid4().hex}.xmind"
                )
                shutil.copy2(package_path, temp_package)
                try:
                    captures.append(
                        capture_xmind(
                            xmind_exe,
                            expectations[capture_id],
                            temp_package,
                            package_path,
                            staging_dir / f"{capture_id}.png",
                            repo_root=repo_root,
                            xmind_info=xmind_info,
                            xmind_user_data_dir=xmind_user_data_dir,
                            capture_class=capture_class,
                            validation_class=validation_class,
                            ocr_command=args.ocr_command,
                            ocr_language=args.ocr_language,
                            overlay_attestation=args.xmind_overlay_attestation,
                            timeout_seconds=args.xmind_timeout,
                        )
                    )
                finally:
                    temp_package.unlink(missing_ok=True)
        elif args.xmind_image is not None:
            if args.skip_xmind:
                raise RuntimeError("--skip-xmind conflicts with --xmind-image")
            if validation_class == "acceptance":
                raise RuntimeError(
                    "--xmind-image is diagnostic-only and cannot satisfy acceptance"
                )
            source_image = args.xmind_image.resolve()
            if not source_image.is_file():
                raise FileNotFoundError(source_image)
            captures.append(
                capture_prebuilt(
                    source_image,
                    expectations["xmind27-readback"],
                    staging_dir / "xmind27-readback.png",
                    repo_root=repo_root,
                    capture_class=capture_class,
                    validation_class=validation_class,
                    ocr_command=args.ocr_command,
                    ocr_language=args.ocr_language,
                    xmind_info=xmind_info,
                )
            )
        elif not args.skip_xmind:
            if not xmind_exe.is_file():
                raise FileNotFoundError(xmind_exe)
            if args.xmind_close_existing:
                close_stale_acceptance_xmind_windows(xmind_exe)
            sample = expectations["xmind27-readback"].fixture
            temp_package = staging_dir / f"xmind-readback-{uuid.uuid4().hex}.xmind"
            shutil.copy2(sample, temp_package)
            try:
                captures.append(
                    capture_xmind(
                        xmind_exe,
                        expectations["xmind27-readback"],
                        temp_package,
                        sample,
                        staging_dir / "xmind27-readback.png",
                        repo_root=repo_root,
                        xmind_info=xmind_info,
                        xmind_user_data_dir=xmind_user_data_dir,
                        capture_class=capture_class,
                        validation_class=validation_class,
                        ocr_command=args.ocr_command,
                        ocr_language=args.ocr_language,
                        overlay_attestation=args.xmind_overlay_attestation,
                        timeout_seconds=args.xmind_timeout,
                    )
                )
            finally:
                temp_package.unlink(missing_ok=True)
    except Exception as error:
        operational_error = f"{type(error).__name__}: {error}"

    xmind_captures = [
        record for record in captures if record.get("role") == "xmind-readback"
    ]
    manifest["xmind"]["overlay_attestation"] = (
        args.xmind_overlay_attestation or None
    )
    manifest["xmind"]["quick_start_overlay_dismissed"] = bool(
        xmind_captures
        and all(
            record.get("validation", {}).get("overlays", {}).get("passed") is True
            for record in xmind_captures
        )
    )
    manifest["xmind"]["capture_session_restored"] = bool(
        xmind_captures
        and all(
            record.get("xmind_session", {}).get("restored") is True
            for record in xmind_captures
        )
    )
    manifest["xmind"]["profile_session_state_prepared"] = bool(
        xmind_captures
        and all(
            record.get("xmind_session", {}).get(
                "profile_session_state_prepared"
            )
            is True
            for record in xmind_captures
        )
    )

    if operational_error:
        report = {
            "status": "failed",
            "passed": False,
            "accepted": False,
            "diagnostic_capture_completed": False,
            "failures": [operational_error],
            "limitations": list(manifest.get("limitations", [])),
        }
    else:
        report = evaluate_manifest(
            manifest,
            staging_dir,
            expectations,
            repo_root=repo_root,
            require_acceptance=validation_class == "acceptance",
        )
    manifest["validation"] = report
    manifest["acceptance_validated"] = bool(report.get("accepted"))
    manifest["release_gate_eligible"] = False
    manifest["limitations"] = report.get("limitations", [])
    write_json_atomic(staging_dir / "manifest.json", manifest)

    diagnostic_completed = (
        validation_class == "diagnostic"
        and not operational_error
        and bool(captures)
    )
    acceptance_passed = bool(report.get("accepted"))
    final_dir = finalize_capture_directory(
        staging_dir,
        output_dir,
        acceptance_passed=acceptance_passed,
        diagnostic_completed=diagnostic_completed,
    )
    print(final_dir / "manifest.json")
    print(
        f"capture_class={capture_class}\tvalidation_class={validation_class}\t"
        f"acceptance_validated={str(manifest['acceptance_validated']).lower()}"
    )
    if operational_error:
        print(f"capture failed: {operational_error}", file=sys.stderr)
    for failure in report.get("failures", []):
        print(f"failure: {failure}", file=sys.stderr)
    for limitation in report.get("limitations", []):
        print(f"limitation: {limitation}", file=sys.stderr)
    return 0 if acceptance_passed or diagnostic_completed else 2


if __name__ == "__main__":
    sys.exit(main())
