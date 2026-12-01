#!/usr/bin/env python3
"""Focused tests for native Mindmap performance acceptance gates."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts" / "performance"))

from mindmap_ui_perf_contract import (  # noqa: E402
    MIN_PAN_SAMPLES,
    MIN_ZOOM_SAMPLES,
    PerformanceRequirements,
    summarize_trace,
    synthetic_xmind,
    validate_case,
    validate_scenario_coverage,
)


def passing_case(
    *,
    required_visible_nodes: int = 500,
    rendered_nodes_peak: int = 500,
    pan_samples: int = MIN_PAN_SAMPLES,
    zoom_samples: int = MIN_ZOOM_SAMPLES,
    pan_p95_ms: float = 10.0,
    zoom_p95_ms: float = 10.0,
    total_nodes: int = 5_000,
) -> dict:
    return {
        "ready": {
            "open_to_interactive_ms": 250.0,
            "total_nodes": total_nodes,
        },
        "ready_sample_count": 1,
        "frame_count": pan_samples + zoom_samples,
        "pan_sample_count": pan_samples,
        "zoom_sample_count": zoom_samples,
        "pan_p95_ms": pan_p95_ms,
        "zoom_p95_ms": zoom_p95_ms,
        "rendered_nodes_peak": rendered_nodes_peak,
        "rendered_edges_peak": rendered_nodes_peak - 1,
    }


class PerformanceContractTests(unittest.TestCase):
    def test_zero_ready_and_frame_samples_fail(self) -> None:
        result = passing_case()
        result.update(
            {
                "ready": None,
                "ready_sample_count": 0,
                "frame_count": 0,
                "pan_sample_count": 0,
                "zoom_sample_count": 0,
                "pan_p95_ms": None,
                "zoom_p95_ms": None,
            }
        )
        errors = validate_case(result, PerformanceRequirements(500))
        self.assertIn("no mindmap_ready sample", errors)
        self.assertIn("no mindmap_frame samples", errors)

    def test_one_pan_sample_cannot_pass(self) -> None:
        errors = validate_case(
            passing_case(pan_samples=1),
            PerformanceRequirements(500),
        )
        self.assertTrue(any("pan samples 1" in error for error in errors))

    def test_one_zoom_sample_cannot_pass(self) -> None:
        errors = validate_case(
            passing_case(zoom_samples=1),
            PerformanceRequirements(500),
        )
        self.assertTrue(any("zoom samples 1" in error for error in errors))

    def test_500_visible_scenario_requires_actual_500_nodes(self) -> None:
        errors = validate_case(
            passing_case(rendered_nodes_peak=499),
            PerformanceRequirements(500),
        )
        self.assertIn("rendered_nodes_peak 499 < required 500", errors)

    def test_2000_visible_scenario_uses_33ms_budget(self) -> None:
        result = passing_case(
            required_visible_nodes=2_000,
            rendered_nodes_peak=2_000,
            pan_p95_ms=33.1,
            zoom_p95_ms=32.9,
        )
        errors = validate_case(result, PerformanceRequirements(2_000))
        self.assertTrue(any("pan p95 33.100ms exceeds 33.0ms" in error for error in errors))
        self.assertFalse(any("zoom p95" in error for error in errors))

    def test_500_visible_scenario_uses_16_7ms_budget(self) -> None:
        errors = validate_case(
            passing_case(pan_p95_ms=16.71),
            PerformanceRequirements(500),
        )
        self.assertTrue(any("pan p95 16.710ms exceeds 16.7ms" in error for error in errors))

    def test_exact_thresholds_and_enough_samples_pass(self) -> None:
        errors = validate_case(
            passing_case(pan_p95_ms=16.7, zoom_p95_ms=16.7),
            PerformanceRequirements(500),
        )
        self.assertEqual(errors, [])

    def test_scenario_coverage_requires_both_visibility_tiers(self) -> None:
        only_500 = [{"required_visible_nodes": 500, "status": "passed"}]
        self.assertIn(
            "missing a passing 2,000-visible-node scenario",
            validate_scenario_coverage(only_500),
        )
        both = [
            *only_500,
            {"required_visible_nodes": 2_000, "status": "passed"},
        ]
        self.assertEqual(validate_scenario_coverage(both), [])

    def test_trace_summary_requires_real_pan_and_zoom_events(self) -> None:
        events = [
            {"event": "mindmap_ready", "open_to_interactive_ms": 100, "total_nodes": 5000},
            {
                "event": "mindmap_frame",
                "interaction": "pan",
                "total_ms": 8.0,
                "rendered_nodes": 500,
                "rendered_edges": 499,
            },
            {
                "event": "mindmap_frame",
                "interaction": "zoom",
                "total_ms": 9.0,
                "rendered_nodes": 2_000,
                "rendered_edges": 1_999,
            },
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "trace.log"
            path.write_text(
                "noise\n" + "\n".join(json.dumps(event) for event in events) + "\n",
                encoding="utf-8",
            )
            summary = summarize_trace(path)
        self.assertEqual(summary["ready_sample_count"], 1)
        self.assertEqual(summary["frame_count"], 2)
        self.assertEqual(summary["pan_sample_count"], 1)
        self.assertEqual(summary["zoom_sample_count"], 1)
        self.assertEqual(summary["rendered_nodes_peak"], 2_000)

    def test_synthetic_fixture_is_dense_and_preserves_exact_count(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "synthetic.xmind"
            synthetic_xmind(path, 5_000)
            with zipfile.ZipFile(path) as archive:
                content = json.loads(archive.read("content.json"))
        root = content[0]["rootTopic"]
        self.assertEqual(len(root["children"]["attached"]), 100)

        def count(topic: dict) -> int:
            attached = topic.get("children", {}).get("attached", [])
            return 1 + sum(count(child) for child in attached)

        def depth(topic: dict) -> int:
            attached = topic.get("children", {}).get("attached", [])
            return 1 + max((depth(child) for child in attached), default=0)

        self.assertEqual(count(root), 5_000)
        self.assertGreaterEqual(depth(root), 40)


if __name__ == "__main__":
    unittest.main(verbosity=2)
