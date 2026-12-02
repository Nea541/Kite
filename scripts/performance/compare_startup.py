#!/usr/bin/env python3
"""Compare Kite startup reports with explicit ratio and absolute budgets."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any


def load_report(path: Path) -> dict[str, Any]:
    with path.open("r", encoding="utf-8") as handle:
        report = json.load(handle)
    if report.get("schema_version") != 1:
        raise ValueError(f"{path}: unsupported schema version")
    if report.get("profile") != "startup":
        raise ValueError(f"{path}: expected startup profile")
    if not isinstance(report.get("summary"), dict):
        raise ValueError(f"{path}: missing summary")
    return report


def metric(report: dict[str, Any], name: str) -> dict[str, Any]:
    value = report["summary"].get(name)
    if not isinstance(value, dict):
        raise ValueError(f"missing startup metric {name}")
    return value


def change_percent(baseline: float, candidate: float) -> float | None:
    if baseline <= 0:
        return None
    return (candidate - baseline) / baseline * 100.0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--threshold", type=float, default=25.0)
    parser.add_argument("--max-launch-p95-ms", type=float, default=15_000.0)
    parser.add_argument("--max-entry-p95-ms", type=float, default=12_000.0)
    parser.add_argument("--minimum-samples", type=int, default=3)
    parser.add_argument("--fail-on-regression", action="store_true")
    parser.add_argument("--markdown", type=Path)
    args = parser.parse_args()
    if args.threshold < 0:
        raise SystemExit("--threshold must be zero or greater")
    if args.minimum_samples < 1:
        raise SystemExit("--minimum-samples must be greater than zero")

    baseline = load_report(args.baseline)
    candidate = load_report(args.candidate)
    if baseline.get("platform") != candidate.get("platform"):
        raise SystemExit(
            f"platform mismatch: baseline={baseline.get('platform')} candidate={candidate.get('platform')}"
        )
    if baseline.get("target_event") != candidate.get("target_event"):
        raise SystemExit(
            f"target event mismatch: baseline={baseline.get('target_event')} candidate={candidate.get('target_event')}"
        )

    failures: list[str] = []
    rows: list[dict[str, Any]] = []
    for name, absolute_limit in (
        ("launch_to_first_content", args.max_launch_p95_ms),
        ("entry_to_first_content", args.max_entry_p95_ms),
    ):
        before = metric(baseline, name)
        after = metric(candidate, name)
        before_p95 = float(before.get("p95_ms", 0.0))
        after_p95 = float(after.get("p95_ms", 0.0))
        sample_count = int(after.get("sample_count", 0))
        delta = change_percent(before_p95, after_p95)
        ratio_failed = delta is None or delta > args.threshold
        absolute_failed = after_p95 > absolute_limit
        sample_failed = sample_count < args.minimum_samples
        result = "pass"
        if ratio_failed or absolute_failed or sample_failed:
            result = "fail"
            if ratio_failed:
                failures.append(
                    f"{name}: p95 regression {delta if delta is not None else 'not-comparable'}% exceeds {args.threshold:.1f}%"
                )
            if absolute_failed:
                failures.append(
                    f"{name}: p95 {after_p95:.3f} ms exceeds absolute budget {absolute_limit:.3f} ms"
                )
            if sample_failed:
                failures.append(
                    f"{name}: {sample_count} samples is below required {args.minimum_samples}"
                )
        rows.append(
            {
                "metric": name,
                "baseline_p95": before_p95,
                "candidate_p95": after_p95,
                "delta": delta,
                "threshold": args.threshold,
                "absolute_budget": absolute_limit,
                "samples": sample_count,
                "result": result,
            }
        )

    markdown = [
        "# Kite startup performance gate",
        "",
        f"- Baseline: `{args.baseline.as_posix()}`",
        f"- Candidate: `{args.candidate.as_posix()}`",
        f"- Ratio threshold: `{args.threshold:.1f}%`",
        f"- Minimum samples: `{args.minimum_samples}`",
        "",
        "| Metric | Baseline p95 ms | Candidate p95 ms | Delta | Ratio gate | Absolute budget ms | n | Result |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    ]
    for row in rows:
        delta = "-" if row["delta"] is None else f"{row['delta']:+.1f}%"
        markdown.append(
            f"| {row['metric']} | {row['baseline_p95']:.3f} | {row['candidate_p95']:.3f} | "
            f"{delta} | {row['threshold']:.1f}% | {row['absolute_budget']:.3f} | "
            f"{row['samples']} | {row['result']} |"
        )
    text = "\n".join(markdown) + "\n"
    if args.markdown:
        args.markdown.parent.mkdir(parents=True, exist_ok=True)
        args.markdown.write_text(text, encoding="utf-8")
    else:
        sys.stdout.write(text)
    if failures:
        severity = "error" if args.fail_on_regression else "warning"
        for failure in failures:
            print(f"::{severity}::{failure}", file=sys.stderr)
        if args.fail_on_regression:
            return 1
    print("Startup performance audit passed." if not args.fail_on_regression else "Startup performance gate passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
