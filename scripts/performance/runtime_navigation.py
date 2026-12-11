#!/usr/bin/env python3
"""Measure macOS click-to-usable-directory latency from live runtime traces."""

from __future__ import annotations

import argparse
import json
import math
import os
import statistics
import subprocess
import tempfile
import time
from pathlib import Path
from typing import Any


def percentile(values: list[float], fraction: float) -> float:
    if not values:
        return 0.0
    ordered = sorted(values)
    position = (len(ordered) - 1) * min(max(fraction, 0.0), 1.0)
    lower = math.floor(position)
    upper = math.ceil(position)
    if lower == upper:
        return ordered[lower]
    weight = position - lower
    return ordered[lower] * (1.0 - weight) + ordered[upper] * weight


def summary(values: list[float]) -> dict[str, Any]:
    ordered = sorted(values)
    return {
        "sample_count": len(values),
        "min_ms": ordered[0],
        "p50_ms": percentile(values, 0.50),
        "p95_ms": percentile(values, 0.95),
        "max_ms": ordered[-1],
        "mean_ms": statistics.fmean(values),
    }


def read_events(path: Path) -> list[dict[str, Any]]:
    events: list[dict[str, Any]] = []
    if not path.exists():
        return events
    for line in path.read_text(encoding="utf-8").splitlines():
        try:
            value = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(value, dict):
            events.append(value)
    return events


def wait_for_event(path: Path, name: str, timeout: float) -> dict[str, Any]:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        for event in read_events(path):
            if event.get("event") == name:
                return event
        time.sleep(0.02)
    raise TimeoutError(f"timed out waiting for {name}")


def compile_clicker(source: Path, output: Path) -> None:
    subprocess.run(
        ["xcrun", "swiftc", "-O", str(source), "-o", str(output)],
        check=True,
        stdout=subprocess.DEVNULL,
    )


def app_executable(app: Path) -> Path:
    if app.suffix == ".app":
        return app / "Contents" / "MacOS" / "Kite"
    return app


def run_once(
    app: Path,
    fixture: Path,
    clicker: Path,
    title_prefix: str,
    relative_x: float,
    relative_y: float,
    element_prefix: str,
    hover_ms: int,
    timeout: float,
) -> dict[str, Any]:
    trace_dir = Path(tempfile.mkdtemp(prefix="kite-runtime-trace-"))
    trace = trace_dir / "trace.jsonl"
    env = os.environ.copy()
    env["KITE_PERF_START_PATH"] = str(fixture)
    env["KITE_PERF_TRACE_PATH"] = str(trace)
    process = subprocess.Popen(
        [str(app_executable(app))],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        cwd=str(app_executable(app).parent),
    )
    try:
        wait_for_event(trace, "macos.first_content", timeout)
        # Let the first-page post-load metadata refresh settle.
        time.sleep(0.35)
        click = subprocess.run(
            [
                str(clicker),
                str(process.pid),
                title_prefix,
                str(relative_x),
                str(relative_y),
                element_prefix,
                str(hover_ms),
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        click_data = json.loads(click.stdout.strip())
        end_event = wait_for_event(trace, "macos.directory_navigation_end", timeout)
        start_event = next(
            event
            for event in read_events(trace)
            if event.get("event") == "macos.directory_navigation_start"
        )
        events = read_events(trace)
        return {
            "click_to_ready_ms": float(
                end_event["timestamp_unix_ms"] - click_data["clicked_at_unix_ms"]
            ),
            "navigation_start_to_ready_ms": float(
                end_event["elapsed_ms"] - start_event["elapsed_ms"]
            ),
            "cache_hit": any(
                event.get("event") == "macos.directory_navigation_cache_hit"
                for event in events
            ),
            "click_matched": bool(click_data.get("matched")),
            "events": events,
        }
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--app", required=True, type=Path)
    parser.add_argument("--fixture", required=True, type=Path)
    parser.add_argument("--element-prefix", default="child，文件夹")
    parser.add_argument("--title-prefix", default="Kite —")
    parser.add_argument("--relative-x", type=float, default=996)
    parser.add_argument("--relative-y", type=float, default=162)
    parser.add_argument("--hover-ms", type=int, default=220)
    parser.add_argument("--samples", type=int, default=5)
    parser.add_argument("--timeout", type=float, default=30)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()

    args.app = args.app.resolve()
    args.fixture = args.fixture.resolve()
    work = Path(tempfile.mkdtemp(prefix="kite-runtime-driver-"))
    clicker = work / "macos-runtime-click"
    compile_clicker(Path(__file__).with_name("macos_runtime_click.swift"), clicker)

    runs = [
        run_once(
            args.app,
            args.fixture,
            clicker,
            args.title_prefix,
            args.relative_x,
            args.relative_y,
            args.element_prefix,
            args.hover_ms,
            args.timeout,
        )
        for _ in range(args.samples)
    ]
    payload = {
        "schema_version": 1,
        "samples": args.samples,
        "hover_ms": args.hover_ms,
        "element_prefix": args.element_prefix,
        "click_to_ready": summary([run["click_to_ready_ms"] for run in runs]),
        "navigation_start_to_ready": summary(
            [run["navigation_start_to_ready_ms"] for run in runs]
        ),
        "cache_hits": sum(1 for run in runs if run["cache_hit"]),
        "click_matches": sum(1 for run in runs if run["click_matched"]),
        "runs": runs,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({key: payload[key] for key in (
        "samples", "hover_ms", "click_to_ready", "navigation_start_to_ready", "cache_hits"
    )}, indent=2))


if __name__ == "__main__":
    main()
