#!/usr/bin/env python3
"""Compare Kite runtime matrix reports against the 100x p95 targets."""

from __future__ import annotations

import argparse
import json
import sys
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class MatrixItem:
    capability: str
    scenario: str


MATRIX = (
    MatrixItem("Column navigation", "load_directory_50000_name_sort"),
    MatrixItem("Column navigation", "load_directory_10000_name_sort"),
    MatrixItem("Tabs and session restore", "save_session_20_tabs"),
    MatrixItem("Tabs and session restore", "load_session_20_tabs"),
    MatrixItem("Column search", "search_directory_100000"),
    MatrixItem("Global name search", "global_name_search_100000"),
    MatrixItem("Global content search", "warm_content_query"),
    MatrixItem("Global content search", "cold_content_index_build"),
    MatrixItem("Preview and editor", "text_open_8mib"),
    MatrixItem("Preview and editor", "text_open_1mib"),
    MatrixItem("File operations", "copy_small_file_tree"),
    MatrixItem("File operations", "create_100_files"),
    MatrixItem("Archive operations", "compress_large_file_zip"),
    MatrixItem("Archive operations", "compress_zip"),
    MatrixItem("VCS and context menus", "git_clean_status"),
    MatrixItem("VCS and context menus", "git_dirty_status_100_files"),
    MatrixItem("Sidebar and devices", "volume_enumeration"),
    MatrixItem("Update path", "sha256_verify_large_file"),
)


def load_results(path: Path) -> dict[tuple[str, str], dict]:
    with path.open(encoding="utf-8") as handle:
        report = json.load(handle)
    return {
        (result["area"], result["scenario"]): result
        for result in report.get("results", ())
        if result.get("status") == "measured"
    }


def p95(result: dict) -> float | None:
    value = result.get("summary", {}).get("p95_ms")
    return float(value) if isinstance(value, (int, float)) else None


def markdown_table(rows: list[str]) -> str:
    header = (
        "| Capability | Scenario | Baseline p95 | Candidate p95 | "
        "100x target | Speedup | Result |\n"
        "| --- | --- | ---: | ---: | ---: | ---: | --- |\n"
    )
    return header + "\n".join(rows) + "\n"


def compare(baseline_path: Path, candidate_path: Path) -> tuple[str, bool]:
    baseline = load_results(baseline_path)
    candidate = load_results(candidate_path)
    rows: list[str] = []
    failures = 0
    compared = 0
    passed_comparisons = 0
    unresolved: list[str] = []

    for item in MATRIX:
        key = (item.capability, item.scenario)
        before = p95(baseline.get(key, {}))
        after = p95(candidate.get(key, {}))
        if before is None or after is None:
            state = "not measured"
            if item.capability not in unresolved:
                unresolved.append(item.capability)
            before_text = "-" if before is None else f"{before:.3f} ms"
            after_text = "-" if after is None else f"{after:.3f} ms"
            target_text = "-" if before is None else f"{before / 100:.3f} ms"
            rows.append(
                f"| {item.capability} | `{item.scenario}` | {before_text} | "
                f"{after_text} | {target_text} | - | {state} |"
            )
            continue

        target = before / 100.0
        speedup = before / after if after > 0 else float("inf")
        passed = after <= target
        compared += 1
        if passed:
            passed_comparisons += 1
        if not passed:
            failures += 1
        result = "pass" if passed else "miss"
        if before < 0.5:
            result += " (amortize)"
        rows.append(
            f"| {item.capability} | `{item.scenario}` | {before:.3f} ms | "
            f"{after:.3f} ms | {target:.4f} ms | {speedup:.2f}x | {result} |"
        )

    summary = (
        f"## Summary\n\n"
        f"- Passing comparisons: {passed_comparisons}/{compared}\n"
        f"- Missing comparisons: {len(MATRIX) - compared}\n"
        f"- Misses: {failures}\n"
        f"- Capabilities with missing evidence: {', '.join(unresolved) if unresolved else 'none'}\n"
        "- A baseline p95 below 0.5 ms must be replaced by a repeated batch before it can prove a 100x change.\n"
    )
    body = "# Kite runtime matrix 100x comparison\n\n" + summary + "\n" + markdown_table(rows)
    return body, failures == 0 and not unresolved


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--markdown", type=Path)
    args = parser.parse_args()

    body, ok = compare(args.baseline, args.candidate)
    if args.markdown:
        args.markdown.parent.mkdir(parents=True, exist_ok=True)
        args.markdown.write_text(body, encoding="utf-8")
    else:
        sys.stdout.write(body)
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
