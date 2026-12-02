#!/usr/bin/env python3
"""Compare two Kite performance JSON reports."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


def load_report(path: Path) -> dict:
    with path.open("r", encoding="utf-8") as handle:
        report = json.load(handle)
    if report.get("schema_version") != 1:
        raise ValueError(f"{path}: unsupported schema version")
    return report


def load_policy(path: Path | None) -> dict:
    if path is None:
        return {
            "ratio_threshold_pct": 20.0,
            "minimum_candidate_samples": 0,
            "absolute_overrides": [],
        }
    with path.open("r", encoding="utf-8") as handle:
        policy = json.load(handle)
    if policy.get("schema_version") != 1:
        raise ValueError(f"{path}: unsupported policy schema version")
    overrides = policy.get("absolute_overrides", [])
    if not isinstance(overrides, list):
        raise ValueError(f"{path}: absolute_overrides must be an array")
    seen: set[tuple[str, str]] = set()
    for item in overrides:
        if not isinstance(item, dict):
            raise ValueError(f"{path}: absolute override must be an object")
        key = (str(item.get("area", "")), str(item.get("scenario", "")))
        if not all(key) or not item.get("reason"):
            raise ValueError(f"{path}: absolute override needs area, scenario, max_p95_ms, and reason")
        if key in seen:
            raise ValueError(f"{path}: duplicate absolute override for {key}")
        seen.add(key)
        if float(item.get("max_p95_ms", 0.0)) <= 0:
            raise ValueError(f"{path}: absolute override max_p95_ms must be positive")
        platforms = item.get("platforms")
        if platforms is not None and (
            not isinstance(platforms, list)
            or not platforms
            or any(value not in {"windows", "macos"} for value in platforms)
        ):
            raise ValueError(f"{path}: platforms must be a non-empty windows/macos array")
    return policy


def scenario_map(report: dict) -> dict[tuple[str, str], dict]:
    return {
        (result["area"], result["scenario"]): result
        for result in report.get("results", [])
        if result.get("status") == "measured" and result.get("summary")
    }


def change_percent(baseline: float, candidate: float) -> float | None:
    if baseline <= 0:
        return None
    return (candidate - baseline) / baseline * 100.0


def format_change(value: float | None) -> str:
    if value is None:
        return "-"
    return f"{value:+.1f}%"


def classify(value: float | None, threshold: float) -> str:
    if value is None:
        return "not_comparable"
    if value > threshold:
        return "above_threshold"
    if value < -threshold:
        return "below_threshold"
    return "stable"


def escape_cell(value: str) -> str:
    return value.replace("|", "\\|")


def build_rows(
    baseline: dict,
    candidate: dict,
    threshold: float,
    use_baseline_noise: bool,
    absolute_overrides: list[dict],
    minimum_candidate_samples: int,
) -> list[dict]:
    baseline_results = scenario_map(baseline)
    candidate_results = scenario_map(candidate)
    absolute_map = {
        (item["area"], item["scenario"]): item for item in absolute_overrides
    }
    rows = []
    for key in sorted(set(baseline_results) & set(candidate_results)):
        before = baseline_results[key]
        after = candidate_results[key]
        before_summary = before["summary"]
        after_summary = after["summary"]
        scenario_threshold = threshold
        if use_baseline_noise and before.get("noise"):
            scenario_threshold = max(
                scenario_threshold,
                float(
                    before["noise"].get(
                        "recommended_comparison_threshold_pct",
                        scenario_threshold,
                    )
                ),
            )
        p95_change = change_percent(
            float(before_summary.get("p95_ms", 0.0)),
            float(after_summary.get("p95_ms", 0.0)),
        )
        p50_change = change_percent(
            float(before_summary.get("p50_ms", 0.0)),
            float(after_summary.get("p50_ms", 0.0)),
        )
        candidate_n = int(after_summary.get("sample_count", 0))
        override = absolute_map.get(key)
        absolute_budget = float(override["max_p95_ms"]) if override else None
        if candidate_n < minimum_candidate_samples:
            classification = "insufficient_samples"
        elif override:
            classification = (
                "above_absolute_threshold"
                if float(after_summary.get("p95_ms", 0.0)) > absolute_budget
                else "within_absolute_budget"
            )
        else:
            classification = classify(p95_change, scenario_threshold)
        rows.append(
            {
                "area": key[0],
                "scenario": key[1],
                "boundary": before.get("boundary", ""),
                "baseline_p50": float(before_summary.get("p50_ms", 0.0)),
                "candidate_p50": float(after_summary.get("p50_ms", 0.0)),
                "p50_change": p50_change,
                "baseline_p95": float(before_summary.get("p95_ms", 0.0)),
                "candidate_p95": float(after_summary.get("p95_ms", 0.0)),
                "p95_change": p95_change,
                "comparison_threshold_pct": None if override else scenario_threshold,
                "absolute_budget_ms": absolute_budget,
                "classification": classification,
                "absolute_reason": override.get("reason") if override else None,
                "baseline_n": int(before_summary.get("sample_count", 0)),
                "candidate_n": candidate_n,
            }
        )
    rows.sort(
        key=lambda row: (
            row["p95_change"] is None,
            -(row["p95_change"] or 0.0),
            row["area"],
            row["scenario"],
        )
    )
    return rows


def render_markdown(
    baseline: dict,
    candidate: dict,
    rows: list[dict],
    threshold: float,
    use_baseline_noise: bool,
) -> str:
    lines = [
        "# Kite performance comparison",
        "",
        f"- Baseline: `{baseline.get('kite_version')}` / `{baseline.get('git_commit')}` / `{baseline.get('profile')}`",
        f"- Candidate: `{candidate.get('kite_version')}` / `{candidate.get('git_commit')}` / `{candidate.get('profile')}`",
        f"- Global threshold: `{threshold:.1f}%` on p95",
        f"- Scenario noise thresholds: `{'enabled' if use_baseline_noise else 'disabled'}`",
        "",
    ]
    if baseline.get("profile") != candidate.get("profile"):
        lines.append(
            "- Warning: profiles differ. Treat cross-profile deltas as directional only."
        )
        lines.append("")
    if baseline.get("host", {}).get("os") != candidate.get("host", {}).get("os"):
        lines.append(
            "- Warning: operating systems differ. Compare platform-specific thresholds separately."
        )
        lines.append("")

    lines.extend(
        [
            "| Area | Scenario | Boundary | Baseline p95 ms | Candidate p95 ms | p95 delta | Threshold / absolute budget | p50 delta | n | Result |",
            "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
        ]
    )
    for row in rows:
        lines.append(
            "| {area} | {scenario} | {boundary} | {baseline_p95:.3f} | {candidate_p95:.3f} | {p95} | {threshold} | {p50} | {n}/{m} | {result} |".format(
                area=escape_cell(row["area"]),
                scenario=escape_cell(row["scenario"]),
                boundary=escape_cell(row["boundary"]),
                baseline_p95=row["baseline_p95"],
                candidate_p95=row["candidate_p95"],
                p95=format_change(row["p95_change"]),
                threshold=(
                    f"{row['absolute_budget_ms']:.1f} ms absolute"
                    if row["absolute_budget_ms"] is not None
                    else f"{row['comparison_threshold_pct']:.1f}%"
                ),
                p50=format_change(row["p50_change"]),
                n=row["baseline_n"],
                m=row["candidate_n"],
                result=row["classification"],
            )
        )
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--threshold", type=float)
    parser.add_argument("--policy", type=Path)
    parser.add_argument("--markdown", type=Path)
    parser.add_argument("--use-baseline-noise", action="store_true")
    parser.add_argument("--fail-on-regression", action="store_true")
    args = parser.parse_args()

    baseline = load_report(args.baseline)
    candidate = load_report(args.candidate)
    policy = load_policy(args.policy)
    host_os = candidate.get("host", {}).get("os")
    active_overrides = [
        item
        for item in policy.get("absolute_overrides", [])
        if not item.get("platforms") or host_os in item["platforms"]
    ]
    threshold = (
        args.threshold
        if args.threshold is not None
        else float(policy.get("ratio_threshold_pct", 20.0))
    )
    minimum_candidate_samples = int(policy.get("minimum_candidate_samples", 0))
    if threshold < 0:
        raise SystemExit("--threshold must be zero or greater")

    rows = build_rows(
        baseline,
        candidate,
        threshold,
        args.use_baseline_noise,
        active_overrides,
        minimum_candidate_samples,
    )
    if not rows:
        raise SystemExit(
            "no comparable measured scenarios between baseline and candidate; "
            "performance readiness cannot be inferred from an empty comparison"
        )
    markdown = render_markdown(
        baseline,
        candidate,
        rows,
        threshold,
        args.use_baseline_noise,
    )
    if args.markdown:
        args.markdown.parent.mkdir(parents=True, exist_ok=True)
        args.markdown.write_text(markdown, encoding="utf-8")
    else:
        sys.stdout.write(markdown)

    failing = [
        row
        for row in rows
        if row["classification"]
        in {"above_threshold", "above_absolute_threshold", "insufficient_samples"}
    ]
    matched_overrides = {
        (row["area"], row["scenario"])
        for row in rows
        if row["absolute_budget_ms"] is not None
    }
    expected_overrides = {
        (item["area"], item["scenario"])
        for item in active_overrides
    }
    missing_overrides = sorted(expected_overrides - matched_overrides)
    print(
        f"Compared {len(rows)} scenarios: {len(failing)} failed ratio/absolute/sample gates, "
        f"{sum(row['classification'] == 'below_threshold' for row in rows)} improved, "
        f"{sum(row['classification'] == 'within_absolute_budget' for row in rows)} within absolute budgets.",
        file=sys.stderr,
    )
    if missing_overrides:
        for area, scenario in missing_overrides:
            print(
                f"::error::performance policy override was not exercised: {area} / {scenario}",
                file=sys.stderr,
            )
        return 1
    if failing:
        severity = "error" if args.fail_on_regression else "warning"
        for row in failing:
            detail = (
                f"absolute budget {row['absolute_budget_ms']:.1f} ms"
                if row["absolute_budget_ms"] is not None
                else f"ratio gate {row['comparison_threshold_pct']:.1f}%"
            )
            print(
                f"::{severity}::{row['area']} / {row['scenario']} failed {detail}; "
                f"candidate p95={row['candidate_p95']:.3f} ms, n={row['candidate_n']}",
                file=sys.stderr,
            )
        if args.fail_on_regression:
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
