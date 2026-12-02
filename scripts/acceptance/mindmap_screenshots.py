#!/usr/bin/env python3
"""Programmatic Windows acceptance captures for Kite Mindmap.

This intentionally does not use accessibility automation or synthetic mouse
coordinates. It launches Kite with feature-gated acceptance windows, captures
the top-level HWNDs with PrintWindow(PW_RENDERFULLCONTENT), and optionally opens
the same package in XMind 27.1 for independent readback.

Requirements (Windows only):
  py -m pip install pillow psutil pywin32
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import time
import uuid
from datetime import datetime, timezone
from dataclasses import dataclass
from pathlib import Path

import ctypes
import psutil
import win32gui
import win32process
from PIL import Image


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


def enable_dpi_awareness() -> None:
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(2)
    except Exception:
        ctypes.windll.user32.SetProcessDPIAware()


def enumerate_windows() -> list[WindowInfo]:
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
        return psutil.Process(pid).exe().lower()
    except Exception:
        return ""


def portable_path(path: Path, repo_root: Path) -> str:
    resolved = path.resolve()
    try:
        return resolved.relative_to(repo_root.resolve()).as_posix()
    except ValueError:
        try:
            return "<home>/" + resolved.relative_to(Path.home()).as_posix()
        except ValueError:
            return str(resolved)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def capture_window(hwnd: int, output_path: Path) -> tuple[int, int, str]:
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
    bitmap.CreateCompatibleBitmap(source_dc, width, height)
    memory_dc.SelectObject(bitmap)
    try:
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
        image.save(output_path)
    finally:
        win32gui.DeleteObject(bitmap.GetHandle())
        memory_dc.DeleteDC()
        source_dc.DeleteDC()
        win32gui.ReleaseDC(hwnd, window_dc)

    digest = hashlib.sha256(output_path.read_bytes()).hexdigest()
    return width, height, digest


def foreground_ratio(path: Path, box: tuple[int, int, int, int]) -> float:
    """Return the fraction of pixels that differ from the dominant corner color."""
    image = Image.open(path).convert("RGB")
    crop = image.crop(box)
    corners = (
        crop.getpixel((0, 0)),
        crop.getpixel((crop.width - 1, 0)),
        crop.getpixel((0, crop.height - 1)),
        crop.getpixel((crop.width - 1, crop.height - 1)),
    )
    # The median corner channel is stable for both the light XMind canvas and
    # the dark Kite editor, while ignoring antialiased border pixels.
    background = tuple(sorted(pixel[channel] for pixel in corners)[1] for channel in range(3))
    data = crop.tobytes()
    foreground = sum(
        1
        for offset in range(0, len(data), 3)
        if (
            abs(data[offset] - background[0])
            + abs(data[offset + 1] - background[1])
            + abs(data[offset + 2] - background[2])
        )
        > 60
    )
    return foreground / float(crop.width * crop.height)


def saturated_ratio(path: Path, box: tuple[int, int, int, int]) -> float:
    """Return the fraction of colored pixels in a capture region."""
    image = Image.open(path).convert("RGB")
    crop = image.crop(box)
    data = crop.tobytes()
    saturated = sum(
        1
        for offset in range(0, len(data), 3)
        if max(data[offset : offset + 3]) - min(data[offset : offset + 3]) > 40
    )
    return saturated / float(crop.width * crop.height)


def validate_capture(path: Path, mode: str) -> dict:
    image = Image.open(path)
    width, height = image.size
    if mode == "editor":
        box = (
            int(width * 0.22),
            int(height * 0.13),
            int(width * 0.76),
            int(height * 0.88),
        )
    elif mode == "xmind":
        box = (
            int(width * 0.02),
            int(height * 0.18),
            int(width * 0.98),
            int(height * 0.82),
        )
    else:
        box = (
            int(width * 0.34),
            int(height * 0.10),
            int(width * 0.98),
            int(height * 0.92),
        )
    ratio = foreground_ratio(path, box)
    color_ratio = saturated_ratio(path, box)
    # A loading screen still has a small logo and spinner. Require visible
    # content rather than merely any non-black pixel in the capture region.
    minimum_ratio = 0.002
    if mode == "xmind":
        passed = color_ratio >= minimum_ratio
        observed_ratio = color_ratio
        label = "saturated"
    else:
        passed = ratio >= minimum_ratio
        observed_ratio = ratio
        label = "foreground"
    if not passed:
        raise RuntimeError(
            f"{path} appears blank in the acceptance region: "
            f"{observed_ratio:.3%} {label} pixels (minimum {minimum_ratio:.3%})"
        )
    return {
        "region": {"left": box[0], "top": box[1], "right": box[2], "bottom": box[3]},
        "foreground_ratio": ratio,
        "saturated_ratio": color_ratio,
        "minimum_ratio": minimum_ratio,
        "checked_ratio": label,
        "passed": True,
    }


def capture_until_ready(
    hwnd: int,
    output_path: Path,
    mode: str,
    timeout_seconds: float,
    poll_seconds: float = 1.0,
) -> tuple[int, int, str, dict]:
    deadline = time.monotonic() + timeout_seconds
    last_error: RuntimeError | None = None
    while time.monotonic() < deadline:
        width, height, digest = capture_window(hwnd, output_path)
        try:
            validation = validate_capture(output_path, mode)
            return width, height, digest, validation
        except RuntimeError as error:
            last_error = error
            time.sleep(poll_seconds)
    if last_error is not None:
        raise TimeoutError(f"capture did not become ready: {last_error}") from last_error
    raise TimeoutError("timed out waiting for a readable acceptance capture")


def capture_new_xmind_window(
    xmind_exe: Path,
    output_path: Path,
    existing_hwnds: set[int],
    expected_stem: str,
    timeout_seconds: float,
) -> tuple[WindowInfo, int, int, str, dict]:
    expected_image = str(xmind_exe.resolve()).lower()
    deadline = time.monotonic() + timeout_seconds
    while time.monotonic() < deadline:
        candidates = [
            window
            for window in enumerate_windows()
            if window.hwnd not in existing_hwnds
            and window.class_name == "Chrome_WidgetWin_1"
            and process_image(window.pid) == expected_image
            and expected_stem in window.title.lower()
        ]
        # XMind may create a hidden/loading window and a second rendered window.
        # Try the largest candidates first, but only accept a frame with actual
        # colored diagram content.
        for candidate in sorted(candidates, key=lambda row: row.area, reverse=True):
            try:
                width, height, digest = capture_window(candidate.hwnd, output_path)
                validation = validate_capture(output_path, "xmind")
                return candidate, width, height, digest, validation
            except RuntimeError:
                continue
        time.sleep(1)
    raise TimeoutError("timed out waiting for a rendered XMind window")


def wait_for_window(
    predicate,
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


def terminate_debug_kite(kite_exe: Path) -> None:
    target = str(kite_exe.resolve()).lower()
    for window in enumerate_windows():
        if process_image(window.pid) == target:
            subprocess.run(
                ["taskkill", "/PID", str(window.pid), "/F"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
            )


def close_acceptance_xmind_windows(xmind_exe: Path) -> None:
    target = str(xmind_exe.resolve()).lower()
    for window in enumerate_windows():
        if (
            process_image(window.pid) == target
            and (
                window.title.startswith("xmind-readback-")
                or "kite-mindmap-format-v1" in window.title
            )
        ):
            win32gui.PostMessage(window.hwnd, 0x0010, 0, 0)
    time.sleep(2)


def launch_kite(
    kite_exe: Path,
    mode: str,
    input_path: Path,
    working_directory: Path,
) -> subprocess.Popen:
    env = os.environ.copy()
    env["KITE_MINDMAP_ACCEPTANCE"] = mode
    env["KITE_MINDMAP_ACCEPTANCE_PATH"] = str(input_path)
    return subprocess.Popen(
        [str(kite_exe)],
        cwd=str(working_directory),
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def capture_kite_window(
    kite_exe: Path,
    mode: str,
    input_path: Path,
    working_directory: Path,
    output_path: Path,
    artifact_role: str | None = None,
) -> dict:
    process = launch_kite(kite_exe, mode, input_path, working_directory)
    try:
        expected_title = "Mindmap" if mode == "editor" else "Mindmap 转换"
        window = wait_for_window(
            lambda candidate: candidate.pid == process.pid
            and expected_title in candidate.title
        )
        # The conversion window intentionally debounces preview work. The
        # retrying capture waits for the real tree/inspector rather than taking
        # the first non-empty frame.
        time.sleep(1.0)
        width, height, digest, validation = capture_until_ready(
            window.hwnd,
            output_path,
            "editor" if mode == "editor" else "preview",
            timeout_seconds=20.0,
        )
        return {
            "id": output_path.stem,
            "mode": mode,
            "role": "kite-ui",
            "platform": "Windows",
            "artifact_role": artifact_role,
            "validation": validation,
            "input": str(input_path),
            "window_title": window.title,
            "window_class": window.class_name,
            "width": width,
            "height": height,
            "sha256": digest,
            "path": str(output_path),
        }
    finally:
        try:
            process.terminate()
            process.wait(timeout=8)
        except Exception:
            subprocess.run(
                ["taskkill", "/PID", str(process.pid), "/F"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
            )


def capture_xmind(
    xmind_exe: Path,
    package_path: Path,
    output_path: Path,
    timeout_seconds: float,
    display_input: Path | None = None,
    artifact_role: str | None = None,
) -> dict:
    existing_hwnds = {window.hwnd for window in enumerate_windows()}
    process = subprocess.Popen(
        [str(xmind_exe), str(package_path)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    window: WindowInfo | None = None
    try:
        window, width, height, digest, validation = capture_new_xmind_window(
            xmind_exe,
            output_path,
            existing_hwnds,
            package_path.stem.lower(),
            timeout_seconds,
        )
        return {
            "id": output_path.stem,
            "role": "xmind-readback",
            "platform": "Windows",
            "artifact_role": artifact_role,
            "source_artifact_sha256": sha256_file(
                display_input or package_path
            ),
            "xmind_executable_sha256": sha256_file(xmind_exe),
            "validation": validation,
            "input": str(display_input or package_path),
            "window_title": window.title,
            "window_class": window.class_name,
            "width": width,
            "height": height,
            "sha256": digest,
            "path": str(output_path),
        }
    finally:
        # Only stop the process that owns the captured window. If XMind routed
        # the open request to an existing process, leave that process alone.
        if process.poll() is None and (window is None or window.pid == process.pid):
            process.terminate()
            try:
                process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                subprocess.run(
                    ["taskkill", "/PID", str(process.pid), "/F"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    check=False,
                )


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
    parser.add_argument("--output-dir", type=Path, default=repo_default / "target" / "mindmap-acceptance")
    parser.add_argument("--skip-kite", action="store_true")
    parser.add_argument("--skip-xmind", action="store_true")
    parser.add_argument(
        "--capability-fixture",
        type=Path,
        default=repo_default / "tests" / "fixtures" / "mindmap" / "kite-rust-gpui-capability.xmind",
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
        help="Declared evidence context; the release-gate script independently verifies physical provenance.",
    )
    parser.add_argument("--xmind-close-existing", action="store_true")
    parser.add_argument("--xmind-timeout", type=float, default=45.0)
    parser.add_argument("--xmind-version", default="")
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
        help="Use a previously captured PrintWindow image when XMind first-run UI blocks automation",
    )
    return parser.parse_args()


def main() -> int:
    enable_dpi_awareness()
    args = parse_args()
    repo_root: Path = args.repo_root.resolve()
    kite_exe: Path = args.kite_exe.resolve()
    output_dir: Path = args.output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)

    markdown = repo_root / "tests/fixtures/mindmap/import/markdown-normal.md"
    low_confidence_text = repo_root / "tests/fixtures/mindmap/acceptance/low-confidence.txt"
    sample = repo_root / "tests/fixtures/mindmap/acceptance/kite-mindmap-format-v1.xmind"
    capability = args.capability_fixture.resolve()
    advanced = args.advanced_fixture.resolve()
    for path in (markdown, low_confidence_text, sample, capability, advanced):
        if not path.is_file():
            raise FileNotFoundError(path)

    manifest: dict[str, object] = {
        "schema_version": 1,
        "evidence_class": args.evidence_class,
        "release_gate_eligible": False,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "platform": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "kite": {
            "path": portable_path(kite_exe, repo_root),
            "sha256": sha256_file(kite_exe) if kite_exe.is_file() else None,
        },
        "xmind": {
            "path": portable_path(args.xmind_exe, repo_root),
            "version": args.xmind_version or None,
            "sha256": sha256_file(args.xmind_exe) if args.xmind_exe.is_file() else None,
        },
        "fixtures": [
            {
                "path": portable_path(path, repo_root),
                "sha256": sha256_file(path),
            }
            for path in (markdown, low_confidence_text, sample, capability, advanced)
        ],
        "captures": [],
    }

    if not args.skip_kite:
        if not kite_exe.is_file():
            raise FileNotFoundError(
                f"{kite_exe} is missing; build with --features windows-ui,mindmap-acceptance"
            )
        preview = capture_kite_window(
            kite_exe,
            "import",
            markdown,
            output_dir,
            output_dir / "windows-conversion-preview.png",
        )
        manifest["captures"].append(preview)  # type: ignore[union-attr]
        text_preview = capture_kite_window(
            kite_exe,
            "import",
            low_confidence_text,
            output_dir,
            output_dir / "windows-text-preview.png",
        )
        manifest["captures"].append(text_preview)  # type: ignore[union-attr]
        editor = capture_kite_window(
            kite_exe,
            "editor",
            sample,
            output_dir,
            output_dir / "windows-mindmap-editor.png",
        )
        manifest["captures"].append(editor)  # type: ignore[union-attr]
        capability_editor = capture_kite_window(
            kite_exe,
            "editor",
            capability,
            output_dir,
            output_dir / "windows-capability-editor.png",
            "kite-capability-output",
        )
        manifest["captures"].append(capability_editor)  # type: ignore[union-attr]
        advanced_editor = capture_kite_window(
            kite_exe,
            "editor",
            advanced,
            output_dir,
            output_dir / "windows-advanced-objects-editor.png",
            "kite-advanced-objects-output",
        )
        manifest["captures"].append(advanced_editor)  # type: ignore[union-attr]

    release_xmind_inputs = [
        ("kite-capability-output", args.xmind_capability_input, "windows-xmind-capability.png"),
        (
            "kite-advanced-objects-output",
            args.xmind_advanced_input,
            "windows-xmind-advanced-objects.png",
        ),
    ]
    supplied_release_xmind_inputs = [
        (role, path, filename)
        for role, path, filename in release_xmind_inputs
        if path is not None
    ]
    if supplied_release_xmind_inputs:
        if args.skip_xmind:
            raise RuntimeError(
                "release XMind inputs require XMind capture; remove --skip-xmind"
            )
        if not args.xmind_exe.is_file():
            raise FileNotFoundError(args.xmind_exe)
        if args.xmind_close_existing:
            close_acceptance_xmind_windows(args.xmind_exe)
        for role, package_path, filename in supplied_release_xmind_inputs:
            package_path = package_path.resolve()
            if not package_path.is_file():
                raise FileNotFoundError(package_path)
            xmind_input = output_dir / f"xmind-readback-{uuid.uuid4().hex}.xmind"
            shutil.copy2(package_path, xmind_input)
            try:
                xmind = capture_xmind(
                    args.xmind_exe,
                    xmind_input,
                    output_dir / filename,
                    args.xmind_timeout,
                    display_input=package_path,
                    artifact_role=role,
                )
                manifest["captures"].append(xmind)  # type: ignore[union-attr]
            finally:
                xmind_input.unlink(missing_ok=True)
    elif args.xmind_image is not None:
        if not args.xmind_image.is_file():
            raise FileNotFoundError(args.xmind_image)
        output_path = output_dir / "xmind27-readback.png"
        shutil.copy2(args.xmind_image, output_path)
        width, height = Image.open(output_path).size
        validation = validate_capture(output_path, "xmind")
        manifest["captures"].append(  # type: ignore[union-attr]
            {
                "id": output_path.stem,
                "mode": "xmind",
                "role": "xmind-readback",
                "platform": "Windows",
                "artifact_role": None,
                "capture_backend": "PrintWindow",
                "capture_source": "prebuilt",
                "validation": validation,
                "input": str(sample),
                "xmind_version": args.xmind_version or None,
                "window_title": "XMind 27.1 readback",
                "window_class": "Chrome_WidgetWin_1",
                "width": width,
                "height": height,
                "sha256": sha256_file(output_path),
                "path": str(output_path),
            }
        )
    elif not args.skip_xmind:
        if not args.xmind_exe.is_file():
            raise FileNotFoundError(args.xmind_exe)
        if args.xmind_close_existing:
            close_acceptance_xmind_windows(args.xmind_exe)
        # XMind may route a second launch of the same path into an already open
        # tab and show stale content. A unique temporary path forces a fresh
        # read while the manifest still points at the committed fixture.
        xmind_input = output_dir / f"xmind-readback-{uuid.uuid4().hex}.xmind"
        shutil.copy2(sample, xmind_input)
        try:
            xmind = capture_xmind(
                args.xmind_exe,
                xmind_input,
                output_dir / "xmind27-readback.png",
                args.xmind_timeout,
                display_input=sample,
            )
            manifest["captures"].append(xmind)  # type: ignore[union-attr]
        finally:
            try:
                xmind_input.unlink(missing_ok=True)
            except OSError:
                pass

    for capture in manifest["captures"]:  # type: ignore[union-attr]
        for key in ("input", "path"):
            if key in capture:
                capture[key] = portable_path(Path(capture[key]), repo_root)

    manifest_path = output_dir / "manifest.json"
    manifest_path.write_text(
        json.dumps(manifest, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    print(manifest_path)
    for capture in manifest["captures"]:  # type: ignore[union-attr]
        print(f"{capture['path']}\t{capture['sha256']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
