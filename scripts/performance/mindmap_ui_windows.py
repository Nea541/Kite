#!/usr/bin/env python3
"""Drive the Windows GPUI Mindmap perf instrumentation with real UI frames.

The driver launches the feature-gated editor, zooms out to the supported minimum,
pans across the dense synthetic fixture, and records native pan/zoom frames. It
never substitutes Core timings for native UI evidence. After input validation,
a report is always written; any missing sample, visibility tier, or p95 budget
returns a non-zero exit status while retaining the failed scenario fields for CI
artifacts.

Requirements (Windows only):
  py -m pip install psutil pywin32
"""
from __future__ import annotations

import argparse
import json
import math
import os
import platform
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

import psutil
import win32api
import win32con
import win32gui
import win32process

from mindmap_ui_perf_contract import (
    CAPABILITY_FIXTURE_SHA256,
    MIN_PAN_SAMPLES,
    MIN_ZOOM_SAMPLES,
    READY_BUDGET_MS,
    SUPPORTED_MIN_ZOOM,
    VISIBLE_500_P95_BUDGET_MS,
    VISIBLE_2000_P95_BUDGET_MS,
    PerformanceRequirements,
    finalize_case,
    parse_trace,
    sha256_file,
    summarize_trace,
    synthetic_xmind,
    validate_scenario_coverage,
)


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


def wait_for_ready_trace(
    trace_path: Path,
    process: subprocess.Popen[bytes],
    timeout: float = 30.0,
) -> None:
    """Wait until the editor has submitted its first interactive frame."""

    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        ready, _ = parse_trace(trace_path)
        if ready is not None:
            return
        if process.poll() is not None:
            raise RuntimeError(
                f"Kite exited with code {process.returncode} before mindmap_ready"
            )
        time.sleep(0.1)
    raise TimeoutError(f"mindmap_ready was not emitted within {timeout:.0f}s")


def _zoom_progress(trace_path: Path) -> tuple[float | None, int]:
    _, frames = parse_trace(trace_path)
    zoom_values = []
    for event in frames:
        try:
            zoom = float(event.get("zoom"))
        except (TypeError, ValueError):
            continue
        if math.isfinite(zoom) and zoom > 0.0:
            zoom_values.append(zoom)
    return (min(zoom_values) if zoom_values else None), len(zoom_values)


def drive_to_min_zoom(
    hwnd: int,
    center_x: int,
    center_y: int,
    trace_path: Path,
    process: subprocess.Popen[bytes],
    timeout: float = 15.0,
) -> float:
    """Pace zoom input by observed frames so Windows cannot coalesce the burst."""

    focus_editor(hwnd)
    win32api.SetCursorPos((center_x, center_y))
    deadline = time.monotonic() + timeout
    last_zoom, last_count = _zoom_progress(trace_path)
    win32api.keybd_event(win32con.VK_CONTROL, 0, 0, 0)
    try:
        while time.monotonic() < deadline:
            if last_zoom is not None and last_zoom <= SUPPORTED_MIN_ZOOM + 0.001:
                return last_zoom
            if process.poll() is not None:
                raise RuntimeError(
                    f"Kite exited with code {process.returncode} before minimum zoom"
                )
            if win32gui.GetForegroundWindow() != hwnd:
                focus_editor(hwnd)
            win32api.mouse_event(win32con.MOUSEEVENTF_WHEEL, 0, 0, -120, 0)
            step_deadline = min(deadline, time.monotonic() + 0.75)
            while time.monotonic() < step_deadline:
                time.sleep(0.015)
                current_zoom, current_count = _zoom_progress(trace_path)
                if (
                    current_count > last_count
                    and current_zoom is not None
                    and (last_zoom is None or current_zoom < last_zoom - 0.0001)
                ):
                    last_zoom = current_zoom
                    last_count = current_count
                    break
                if process.poll() is not None:
                    raise RuntimeError(
                        f"Kite exited with code {process.returncode} before minimum zoom"
                    )
    finally:
        win32api.keybd_event(win32con.VK_CONTROL, 0, win32con.KEYEVENTF_KEYUP, 0)
    raise TimeoutError(
        f"native renderer did not report zoom <= {SUPPORTED_MIN_ZOOM:.3f} "
        f"within {timeout:.0f}s (last zoom {last_zoom!r})"
    )


def focus_editor(hwnd: int) -> None:
    win32gui.ShowWindow(hwnd, win32con.SW_MAXIMIZE)
    win32gui.BringWindowToTop(hwnd)
    # pywin32 may report None even when SetForegroundWindow succeeds, so the
    # authoritative check is the foreground HWND after the call.
    try:
        win32gui.SetForegroundWindow(hwnd)
    except Exception:
        pass
    if win32gui.GetForegroundWindow() != hwnd:
        # Windows can reject SetForegroundWindow when the automation process is
        # not already foreground. Temporarily attach to the foreground input
        # queue so the native acceptance window can be raised deterministically.
        foreground = win32gui.GetForegroundWindow()
        foreground_thread, _ = win32process.GetWindowThreadProcessId(foreground)
        current_thread = win32api.GetCurrentThreadId()
        attached = False
        try:
            if foreground and foreground_thread != current_thread:
                attached = bool(
                    win32process.AttachThreadInput(
                        current_thread, foreground_thread, True
                    )
                )
            win32gui.BringWindowToTop(hwnd)
            try:
                win32gui.SetForegroundWindow(hwnd)
            except Exception:
                pass
        finally:
            if attached:
                win32process.AttachThreadInput(
                    current_thread, foreground_thread, False
                )
    time.sleep(0.25)
    if win32gui.GetForegroundWindow() != hwnd:
        raise RuntimeError(
            "could not verify the Mindmap editor as the foreground window; "
            "inactive-window frame throttling would invalidate performance evidence"
        )


def canvas_point(hwnd: int, *, x_ratio: float = 0.55, y_ratio: float = 0.55) -> tuple[int, int]:
    left, top, right, bottom = win32gui.GetClientRect(hwnd)
    x = int((right - left) * x_ratio)
    y = int((bottom - top) * y_ratio)
    screen_x, screen_y = win32gui.ClientToScreen(hwnd, (x, y))
    return screen_x, screen_y


def drive_pan_and_zoom(
    hwnd: int,
    frames: int,
    trace_path: Path,
    process: subprocess.Popen[bytes],
) -> None:
    """Generate enough independent pan and zoom samples for the hard gates."""

    focus_editor(hwnd)
    center_x, center_y = canvas_point(hwnd)

    # Reach the editor's minimum zoom so the dense fixture has the opportunity
    # to expose thousands of rendered nodes instead of only the root columns.
    # Wait for each zoom frame before sending the next wheel event. A fixed-rate
    # burst can be coalesced by Windows while the first dense layout is slow,
    # leaving the driver with too few trace samples.
    drive_to_min_zoom(hwnd, center_x, center_y, trace_path, process)

    # Start in blank canvas space. Starting over a topic is consumed by the
    # topic's own click handler and does not enter canvas-pan mode. Alternate
    # horizontal and vertical passes so the viewport reaches both wide and tall
    # regions of the synthetic layout; each pass is independently measurable.
    pan_steps = max(MIN_PAN_SAMPLES + 4, frames // 8)
    directions = ((1, 0), (0, 1), (-1, 0), (0, -1))
    for drag_index in range(12):
        direction_x, direction_y = directions[drag_index % len(directions)]
        start_x_ratio = 0.24 if direction_x > 0 else 0.76 if direction_x < 0 else 0.52
        start_y_ratio = 0.22 if direction_y > 0 else 0.78 if direction_y < 0 else 0.56
        pan_x, pan_y = canvas_point(hwnd, x_ratio=start_x_ratio, y_ratio=start_y_ratio)
        win32api.SetCursorPos((pan_x, pan_y))
        time.sleep(0.05)
        win32api.mouse_event(win32con.MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0)
        time.sleep(0.08)
        for _ in range(pan_steps):
            # Relative MOVE events are delivered as native mouse-move input on
            # GPUI/Windows; SetCursorPos movement alone does not produce them.
            win32api.mouse_event(
                win32con.MOUSEEVENTF_MOVE,
                direction_x * 22,
                direction_y * 22,
                0,
                0,
            )
            time.sleep(0.015)
        win32api.mouse_event(win32con.MOUSEEVENTF_LEFTUP, 0, 0, 0, 0)
        time.sleep(0.18)

    # Separate zoom-in/out samples make sure the p95 gate covers both directions
    # and cannot pass from pan evidence alone.
    zoom_cycles = max(MIN_ZOOM_SAMPLES + 8, frames // 5)
    win32api.SetCursorPos((center_x, center_y))
    win32api.keybd_event(win32con.VK_CONTROL, 0, 0, 0)
    try:
        for index in range(zoom_cycles):
            delta = 120 if (index // 6) % 2 == 0 else -120
            win32api.mouse_event(win32con.MOUSEEVENTF_WHEEL, 0, 0, delta, 0)
            time.sleep(0.018)
    finally:
        win32api.keybd_event(win32con.VK_CONTROL, 0, win32con.KEYEVENTF_KEYUP, 0)


def _terminate(process: subprocess.Popen[bytes]) -> None:
    if process.poll() is not None:
        return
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


def run_case(
    kite_exe: Path,
    xmind: Path,
    output_dir: Path,
    label: str,
    frames: int,
    requirements: PerformanceRequirements,
) -> dict:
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
        wait_for_ready_trace(trace_path, process)
        time.sleep(0.25)
        rss_samples.append(psutil.Process(process.pid).memory_info().rss)
        drive_pan_and_zoom(hwnd, frames, trace_path, process)
        time.sleep(1.0)
        rss_samples.append(psutil.Process(process.pid).memory_info().rss)
    finally:
        _terminate(process)

    result = {
        "label": label,
        "xmind": str(xmind),
        "sha256": sha256_file(xmind),
        "trace": str(trace_path),
        **summarize_trace(
            trace_path,
            required_visible_nodes=requirements.required_visible_nodes,
        ),
        "window_foreground_verified": True,
        "rss_start_bytes": rss_samples[0] if rss_samples else None,
        "rss_end_bytes": rss_samples[-1] if rss_samples else None,
        "rss_growth_bytes": (
            rss_samples[-1] - rss_samples[0] if len(rss_samples) >= 2 else None
        ),
    }
    return finalize_case(result, requirements)


def failed_case(
    label: str,
    xmind: Path,
    output_dir: Path,
    error: Exception,
    requirements: PerformanceRequirements,
) -> dict:
    trace_path = output_dir / f"{label}.stderr.log"
    result = {
        "label": label,
        "xmind": str(xmind),
        "sha256": sha256_file(xmind) if xmind.is_file() else None,
        "trace": str(trace_path),
        **summarize_trace(
            trace_path,
            required_visible_nodes=requirements.required_visible_nodes,
        ),
        "window_foreground_verified": False,
        "rss_start_bytes": None,
        "rss_end_bytes": None,
        "rss_growth_bytes": None,
        "driver_error": str(error),
    }
    return finalize_case(result, requirements)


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
    parser.add_argument(
        "--allow-partial",
        action="store_true",
        help="Development-only: write evidence without requiring both 500/2,000 tiers",
    )
    parser.add_argument(
        "--diagnostic",
        action="store_true",
        help="Write non-gating hosted-CI diagnostics; never claims full acceptance",
    )
    args = parser.parse_args()

    repo_root = args.repo_root.resolve()
    kite_exe = args.kite_exe.resolve()
    output_dir = args.output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    if not kite_exe.is_file():
        raise FileNotFoundError(f"missing Kite executable: {kite_exe}")
    if args.frames < 30:
        parser.error("--frames must be at least 30")
    if args.synthetic_nodes < 1:
        parser.error("--synthetic-nodes must be positive")

    fixture = repo_root / "tests/fixtures/mindmap/kite-rust-gpui-capability.xmind"
    case_specs: list[tuple[str, Path, int]] = []
    if not args.skip_fixture:
        if not fixture.is_file():
            raise FileNotFoundError(fixture)
        case_specs.append(("capability-3019", fixture, 500))

    synthetic = output_dir / f"synthetic-{args.synthetic_nodes}.xmind"
    if not args.skip_synthetic:
        synthetic_xmind(synthetic, args.synthetic_nodes)
        synthetic_target = 2000 if args.synthetic_nodes >= 2000 else 500
        case_specs.append((f"synthetic-{args.synthetic_nodes}", synthetic, synthetic_target))

    if not case_specs:
        parser.error("at least one fixture case is required")

    results: list[dict] = []
    for label, path, target_visible in case_specs:
        requirements = PerformanceRequirements(
            required_visible_nodes=target_visible,
            expected_fixture_sha256=(
                CAPABILITY_FIXTURE_SHA256 if label == "capability-3019" else None
            ),
        )
        try:
            results.append(
                run_case(kite_exe, path, output_dir, label, max(30, args.frames), requirements)
            )
        except Exception as error:  # Keep failed evidence in the uploaded artifact.
            results.append(failed_case(label, path, output_dir, error, requirements))

    full_coverage = not validate_scenario_coverage(results)
    coverage_errors = validate_scenario_coverage(results, allow_partial=args.allow_partial)
    case_errors = [
        f"{case['label']}: {error}"
        for case in results
        for error in case.get("errors", [])
    ]
    report_errors = coverage_errors + case_errors
    if args.diagnostic:
        report_status = "diagnostic"
    else:
        report_status = "failed" if report_errors else ("passed" if full_coverage else "partial")
    report = {
        "schema_version": 2,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "status": report_status,
        "full_acceptance": False if args.diagnostic else full_coverage and not report_errors,
        "errors": report_errors,
        "platform": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "kite_exe": str(kite_exe),
        "kite_sha256": sha256_file(kite_exe),
        "budgets": {
            "open_to_interactive_ms": READY_BUDGET_MS,
            "pan_zoom_500_visible_p95_ms": VISIBLE_500_P95_BUDGET_MS,
            "pan_zoom_2000_visible_p95_ms": VISIBLE_2000_P95_BUDGET_MS,
            "min_pan_samples": MIN_PAN_SAMPLES,
            "min_zoom_samples": MIN_ZOOM_SAMPLES,
            "supported_min_zoom": SUPPORTED_MIN_ZOOM,
            "required_scenarios": [
                "500 visible nodes",
                "2,000 visible nodes when the generated fixture has at least 2,000 nodes",
            ],
        },
        "cases": results,
        "notes": [
            "Frame time is measured from UI invalidation through GPUI's post-render frame callback.",
            "A report passes only when both visible-node tiers pass their explicit pan/zoom p95 budgets.",
            "Pan/zoom p95 is evaluated only when the case first reaches its required rendered-node peak.",
            "The driver verifies the editor is foregrounded and that native frame traces report the supported minimum zoom.",
            "The capability fixture SHA-256 is a hard gate; replacing the fixed fixture fails the case.",
            "The synthetic fixture uses long sibling chains so minimum-zoom panning can expose 2,000 rendered nodes.",
            "Physical Windows baselines must be recorded by running this script on the target machine.",
        ],
    }
    report_path = output_dir / "mindmap-ui-windows.json"
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(report_path)
    if args.diagnostic:
        for error in report_errors:
            print(f"diagnostic budget gap: {error}", file=sys.stderr)
        return 0
    if report_errors:
        for error in report_errors:
            print(f"performance gate failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
