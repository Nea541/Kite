#!/usr/bin/env python3
"""Drive the Windows GPUI Mindmap perf instrumentation with real UI frames.

This script launches the feature-gated editor, drags the canvas, sends Ctrl+wheel
zoom events, and parses the JSON trace emitted by `KITE_MINDMAP_PERF_TRACE=1`.
It never substitutes Core timings for native UI evidence.

Requirements (Windows only):
  py -m pip install psutil pywin32
"""
from __future__ import annotations

import argparse
import ctypes
import hashlib
import json
import os
import platform
import subprocess
import sys
import tempfile
import time
import zipfile
from datetime import datetime, timezone
from pathlib import Path

import psutil
import win32api
import win32con
import win32gui
import win32process


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def synthetic_xmind(path: Path, node_count: int) -> None:
    children = [
        {"id": f"perf-{index:05}", "title": f"Performance topic {index:05}"}
        for index in range(1, node_count)
    ]
    content = [
        {
            "id": "perf-sheet",
            "class": "sheet",
            "title": "5000 node performance fixture",
            "rootTopic": {
                "id": "perf-root",
                "title": "Performance root",
                "structureClass": "org.xmind.ui.logic.right",
                "children": {"attached": children},
            },
            "topicPositioning": "fixed",
        }
    ]
    metadata = {
        "creator": {"name": "Kite Mindmap perf harness", "version": "1"},
        "activeSheetId": "perf-sheet",
    }
    manifest = {"file-entries": {"content.json": {}, "metadata.json": {}}}
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("content.json", json.dumps(content, ensure_ascii=False))
        archive.writestr("metadata.json", json.dumps(metadata, ensure_ascii=False))
        archive.writestr("manifest.json", json.dumps(manifest, ensure_ascii=False))


def wait_for_editor(pid: int, timeout: float = 30.0) -> int:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        found: list[int] = []

        def visit(hwnd: int, _: object) -> bool:
            if not win32gui.IsWindowVisible(hwnd):
                return True
            title = win32gui.GetWindowText(hwnd)
            _, owner_pid = win32process.GetWindowThreadProcessId(hwnd)
            if owner_pid == pid and "Mindmap" in title:
                found.append(hwnd)
                return False
            return True

        win32gui.EnumWindows(visit, None)
        if found:
            return found[0]
        time.sleep(0.1)
    raise TimeoutError(f"Mindmap editor window for pid {pid} did not appear")


def canvas_point(hwnd: int) -> tuple[int, int]:
    left, top, right, bottom = win32gui.GetClientRect(hwnd)
    x = int((right - left) * 0.55)
    y = int((bottom - top) * 0.55)
    screen_x, screen_y = win32gui.ClientToScreen(hwnd, (x, y))
    return screen_x, screen_y


def drive_pan_and_zoom(hwnd: int, frames: int) -> None:
    win32gui.SetForegroundWindow(hwnd)
    time.sleep(0.3)
    center_x, center_y = canvas_point(hwnd)

    # Several real drag gestures. Each move invalidates and renders the GPUI
    # window; the app records prep + paint time per interaction frame.
    win32api.SetCursorPos((center_x, center_y))
    steps = max(40, frames // 2)
    win32api.mouse_event(win32con.MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0)
    for index in range(steps):
        offset = int(160 * ((index / max(1, steps - 1)) * 2 - 1))
        win32api.SetCursorPos((center_x + offset, center_y + offset // 3))
        time.sleep(0.012)
    win32api.mouse_event(win32con.MOUSEEVENTF_LEFTUP, 0, 0, 0, 0)

    win32api.keybd_event(win32con.VK_CONTROL, 0, 0, 0)
    try:
        for index in range(frames):
            delta = 120 if (index // 8) % 2 == 0 else -120
            win32api.mouse_event(win32con.MOUSEEVENTF_WHEEL, 0, 0, delta, 0)
            time.sleep(0.015)
    finally:
        win32api.keybd_event(win32con.VK_CONTROL, 0, win32con.KEYEVENTF_KEYUP, 0)


def parse_trace(path: Path) -> tuple[dict | None, list[dict]]:
    ready: dict | None = None
    frames: list[dict] = []
    if not path.is_file():
        return ready, frames
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if event.get("event") == "mindmap_ready":
            ready = event
        elif event.get("event") == "mindmap_frame":
            frames.append(event)
    return ready, frames


def p95(values: list[float]) -> float | None:
    if not values:
        return None
    values = sorted(values)
    return values[max(0, (len(values) * 95 + 99) // 100 - 1)]


def run_case(kite_exe: Path, xmind: Path, output_dir: Path, label: str, frames: int) -> dict:
    trace_path = output_dir / f"{label}.stderr.log"
    env = os.environ.copy()
    env["KITE_MINDMAP_ACCEPTANCE"] = "editor"
    env["KITE_MINDMAP_ACCEPTANCE_PATH"] = str(xmind)
    env["KITE_MINDMAP_PERF_TRACE"] = "1"
    with trace_path.open("wb") as stderr:
        process = subprocess.Popen(
            [str(kite_exe)],
            cwd=str(output_dir),
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=stderr,
        )
    rss_samples: list[int] = []
    try:
        hwnd = wait_for_editor(process.pid)
        time.sleep(1.0)
        rss_samples.append(psutil.Process(process.pid).memory_info().rss)
        drive_pan_and_zoom(hwnd, frames)
        time.sleep(1.0)
        rss_samples.append(psutil.Process(process.pid).memory_info().rss)
    finally:
        if process.poll() is None:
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

    ready, frame_events = parse_trace(trace_path)
    pan = [float(event["total_ms"]) for event in frame_events if event.get("interaction") == "pan"]
    zoom = [float(event["total_ms"]) for event in frame_events if event.get("interaction") == "zoom"]
    rendered_node_peaks = [int(event.get("rendered_nodes", 0)) for event in frame_events]
    rendered_edge_peaks = [int(event.get("rendered_edges", 0)) for event in frame_events]
    result = {
        "label": label,
        "xmind": str(xmind),
        "sha256": sha256_file(xmind),
        "trace": str(trace_path),
        "ready": ready,
        "frame_count": len(frame_events),
        "pan_p95_ms": p95(pan),
        "zoom_p95_ms": p95(zoom),
        "rendered_nodes_peak": max(rendered_node_peaks, default=0),
        "rendered_edges_peak": max(rendered_edge_peaks, default=0),
        "rss_start_bytes": rss_samples[0] if rss_samples else None,
        "rss_end_bytes": rss_samples[-1] if rss_samples else None,
        "rss_growth_bytes": (
            rss_samples[-1] - rss_samples[0] if len(rss_samples) >= 2 else None
        ),
    }
    if result["ready"] is None:
        raise RuntimeError(f"{label}: no mindmap_ready trace was emitted")
    if result["ready"]["open_to_interactive_ms"] > 2000.0:
        raise RuntimeError(
            f"{label}: open-to-interactive {result['ready']['open_to_interactive_ms']:.1f}ms > 2000ms"
        )
    if result["frame_count"] == 0:
        raise RuntimeError(f"{label}: no pan/zoom UI frame samples were emitted")
    if not rendered_node_peaks or max(rendered_node_peaks) == 0:
        raise RuntimeError(f"{label}: canvas remained blank during recorded frames")
    return result


def main() -> int:
    parser = argparse.ArgumentParser()
    repo_default = Path(__file__).resolve().parents[2]
    parser.add_argument("--repo-root", type=Path, default=repo_default)
    parser.add_argument(
        "--kite-exe",
        type=Path,
        default=repo_default / "target" / "debug" / "kite-explorer.exe",
    )
    parser.add_argument("--output-dir", type=Path, default=repo_default / "target" / "mindmap-perf")
    parser.add_argument("--frames", type=int, default=120)
    parser.add_argument("--synthetic-nodes", type=int, default=5000)
    parser.add_argument("--skip-fixture", action="store_true")
    parser.add_argument("--skip-synthetic", action="store_true")
    args = parser.parse_args()

    repo_root = args.repo_root.resolve()
    kite_exe = args.kite_exe.resolve()
    output_dir = args.output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    if not kite_exe.is_file():
        raise FileNotFoundError(f"missing Kite executable: {kite_exe}")

    fixture = repo_root / "tests/fixtures/mindmap/kite-rust-gpui-capability.xmind"
    cases: list[tuple[str, Path]] = []
    if not args.skip_fixture:
        if not fixture.is_file():
            raise FileNotFoundError(fixture)
        cases.append(("capability-3019", fixture))
    synthetic = output_dir / f"synthetic-{args.synthetic_nodes}.xmind"
    if not args.skip_synthetic:
        synthetic_xmind(synthetic, args.synthetic_nodes)
        cases.append((f"synthetic-{args.synthetic_nodes}", synthetic))

    results = [
        run_case(kite_exe, path, output_dir, label, max(30, args.frames))
        for label, path in cases
    ]
    report = {
        "schema_version": 1,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "platform": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "kite_exe": str(kite_exe),
        "kite_sha256": sha256_file(kite_exe),
        "budgets": {
            "open_to_interactive_ms": 2000.0,
            "pan_zoom_500_visible_p95_ms": 16.7,
            "pan_zoom_2000_visible_p95_ms": 33.0,
        },
        "cases": results,
        "notes": [
            "Frame time is measured from UI invalidation through GPUI's post-render frame callback.",
            "The model benchmark separately verifies 500/2000 visible-node culling budgets because fit-to-screen may not expose those counts on every display.",
            "Physical Windows and physical macOS baselines must be recorded by running this script on the target machine.",
        ],
    }
    report_path = output_dir / "mindmap-ui-windows.json"
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(report_path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
