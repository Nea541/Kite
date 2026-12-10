#!/usr/bin/env python3
"""Measure the macOS AppKit window-creation floor for Kite startup targets.

This intentionally does not launch Kite or read a directory. It establishes the
process-entry cost of importing AppKit, creating NSApplication and ordering a
window before any product content can be rendered.
"""

from __future__ import annotations

import argparse
import json
import math
import platform
import subprocess
import tempfile
from pathlib import Path

SWIFT_SOURCE = r'''
import AppKit
import Foundation

let started = ProcessInfo.processInfo.systemUptime
let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let window = NSWindow(
    contentRect: NSRect(x: 0, y: 0, width: 1240, height: 800),
    styleMask: [.borderless],
    backing: .buffered,
    defer: false
)
window.orderFrontRegardless()
let elapsed = (ProcessInfo.processInfo.systemUptime - started) * 1_000
print(String(format: "%.3f", elapsed))
fflush(stdout)
'''.lstrip()


def percentile(values: list[float], fraction: float) -> float:
    ordered = sorted(values)
    position = (len(ordered) - 1) * fraction
    lower = math.floor(position)
    upper = math.ceil(position)
    if lower == upper:
        return ordered[lower]
    weight = position - lower
    return ordered[lower] * (1 - weight) + ordered[upper] * weight


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--samples", type=int, default=40)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be greater than zero")
    return args


def main() -> int:
    if platform.system() != "Darwin":
        raise SystemExit("startup floor measurement supports macOS only")
    args = parse_args()
    with tempfile.TemporaryDirectory(prefix="kite-startup-floor-") as directory:
        root = Path(directory)
        source = root / "floor.swift"
        executable = root / "floor"
        source.write_text(SWIFT_SOURCE, encoding="utf-8")
        subprocess.run(
            [
                "xcrun",
                "swiftc",
                "-O",
                "-target",
                f"{platform.machine()}-apple-macos13.0",
                "-framework",
                "AppKit",
                str(source),
                "-o",
                str(executable),
            ],
            check=True,
        )
        samples = [
            float(
                subprocess.run(
                    [str(executable)],
                    check=True,
                    capture_output=True,
                    text=True,
                ).stdout.strip()
            )
            for _ in range(args.samples)
        ]

    report = {
        "platform": "macos",
        "sample_count": len(samples),
        "p50_ms": percentile(samples, 0.50),
        "p95_ms": percentile(samples, 0.95),
        "max_ms": max(samples),
        "min_ms": min(samples),
        "boundary": (
            "Process entry through AppKit NSApplication creation and first "
            "window ordering; excludes directory loading, SwiftUI content and "
            "compositor presentation."
        ),
    }
    encoded = json.dumps(report, ensure_ascii=False, indent=2) + "\n"
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(encoded, encoding="utf-8")
    print(encoded, end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
