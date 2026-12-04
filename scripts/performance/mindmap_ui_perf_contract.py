#!/usr/bin/env python3
"""Shared hard gates for native Mindmap UI performance evidence."""

from __future__ import annotations

import hashlib
import json
import math
import zipfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Iterable, Mapping

READY_BUDGET_MS = 2_000.0
VISIBLE_500_P95_BUDGET_MS = 16.7
VISIBLE_2000_P95_BUDGET_MS = 33.0
MIN_PAN_SAMPLES = 20
MIN_ZOOM_SAMPLES = 20
SUPPORTED_MIN_ZOOM = 0.05
REQUIRED_VISIBLE_TIERS = (500, 2_000)
CAPABILITY_FIXTURE_SHA256 = "46030710c6396bd99a322c67c1f048d1820dde2abdf751bfc9c4678ed1a93a8e"
SYNTHETIC_5000_CONTENT_SHA256 = "d07e9fc7ea1f4ce18d1228ff67401cf93c94c984ab102cd99cc0fd57c42828c7"


@dataclass(frozen=True)
class PerformanceRequirements:
    required_visible_nodes: int
    min_pan_samples: int = MIN_PAN_SAMPLES
    min_zoom_samples: int = MIN_ZOOM_SAMPLES
    ready_budget_ms: float = READY_BUDGET_MS
    p95_budget_ms: float | None = None
    expected_fixture_sha256: str | None = None

    def __post_init__(self) -> None:
        if self.required_visible_nodes <= 0:
            raise ValueError("required_visible_nodes must be positive")
        if self.min_pan_samples <= 0:
            raise ValueError("min_pan_samples must be positive")
        if self.min_zoom_samples <= 0:
            raise ValueError("min_zoom_samples must be positive")
        if not math.isfinite(self.ready_budget_ms) or self.ready_budget_ms <= 0:
            raise ValueError("ready_budget_ms must be a positive finite number")
        budget = self.p95_budget_ms
        if budget is None:
            object.__setattr__(
                self,
                "p95_budget_ms",
                p95_budget_for_visible_nodes(self.required_visible_nodes),
            )
        elif not math.isfinite(budget) or budget <= 0:
            raise ValueError("p95_budget_ms must be a positive finite number")
        expected = self.expected_fixture_sha256
        if expected is not None:
            normalized = expected.strip().lower()
            if len(normalized) != 64 or any(
                character not in "0123456789abcdef" for character in normalized
            ):
                raise ValueError("expected_fixture_sha256 must be a SHA-256 hex digest")
            object.__setattr__(self, "expected_fixture_sha256", normalized)


def p95_budget_for_visible_nodes(visible_nodes: int) -> float:
    if visible_nodes >= 2_000:
        return VISIBLE_2000_P95_BUDGET_MS
    if visible_nodes >= 500:
        return VISIBLE_500_P95_BUDGET_MS
    raise ValueError("native acceptance scenarios must require at least 500 visible nodes")


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def synthetic_xmind(path: Path, node_count: int) -> None:
    """Create a deterministic dense tree suitable for native culling tests.

    A flat 5,000-child tree only occupies two layout columns and cannot expose
    the multi-thousand-node viewport budget at the editor's minimum zoom. Long
    sibling chains produce a dense grid of columns and leaf rows, allowing the
    driver to pan into a viewport containing 500 or 2,000 rendered nodes.
    """

    if node_count < 1:
        raise ValueError("node_count must be positive")
    remaining = node_count - 1
    chain_count = min(500, max(1, remaining))
    base_length, extra = divmod(remaining, chain_count)
    chains: list[dict[str, Any]] = []
    next_id = 1
    for chain_index in range(chain_count):
        length = base_length + (1 if chain_index < extra else 0)
        if length == 0:
            continue
        head: dict[str, Any] = {
            "id": f"perf-{next_id:05}",
            "class": "topic",
            "title": f"Performance {chain_index:03}/{0:02}",
        }
        next_id += 1
        cursor = head
        for depth in range(1, length):
            child = {
                "id": f"perf-{next_id:05}",
                "class": "topic",
                "title": f"Performance {chain_index:03}/{depth:02}",
            }
            next_id += 1
            cursor["children"] = {"attached": [child]}
            cursor = child
        chains.append(head)

    content = [
        {
            "id": "perf-sheet",
            "class": "sheet",
            "title": f"{node_count} node native performance fixture",
            "rootTopic": {
                "id": "perf-root",
                "class": "topic",
                "title": "Performance root",
                "structureClass": "org.xmind.ui.logic.right",
                "children": {"attached": chains},
            },
            "topicPositioning": "fixed",
        }
    ]
    metadata = {
        "creator": {"name": "Kite Mindmap perf harness", "version": "2"},
        "activeSheetId": "perf-sheet",
    }
    manifest = {"file-entries": {"content.json": {}, "metadata.json": {}}}
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("content.json", json.dumps(content, ensure_ascii=False))
        archive.writestr("metadata.json", json.dumps(metadata, ensure_ascii=False))
        archive.writestr("manifest.json", json.dumps(manifest, ensure_ascii=False))


def parse_trace(path: Path) -> tuple[dict[str, Any] | None, list[dict[str, Any]]]:
    ready: dict[str, Any] | None = None
    frames: list[dict[str, Any]] = []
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
        if not isinstance(event, dict):
            continue
        if event.get("event") == "mindmap_ready":
            ready = event
        elif event.get("event") == "mindmap_frame":
            frames.append(event)
    return ready, frames


def p95(values: list[float]) -> float | None:
    if not values:
        return None
    ordered = sorted(values)
    return ordered[max(0, (len(ordered) * 95 + 99) // 100 - 1)]


def _interaction_values(
    frames: Iterable[Mapping[str, Any]],
    interaction: str,
    field: str = "total_ms",
) -> list[float]:
    values: list[float] = []
    for event in frames:
        if event.get("interaction") != interaction:
            continue
        value = _event_nonnegative_number(event, field)
        if value is not None:
            values.append(value)
    return values


def _event_total_ms(event: Mapping[str, Any]) -> float | None:
    return _event_nonnegative_number(event, "total_ms")


def _event_nonnegative_number(
    event: Mapping[str, Any], field: str
) -> float | None:
    raw = event.get(field)
    if isinstance(raw, bool):
        return None
    try:
        value = float(raw)
    except (TypeError, ValueError):
        return None
    if not math.isfinite(value) or value < 0.0:
        return None
    return value


def _positive_values(
    frames: Iterable[Mapping[str, Any]], field: str
) -> list[float]:
    values: list[float] = []
    for event in frames:
        value = _event_nonnegative_number(event, field)
        if value is not None and value > 0.0:
            values.append(value)
    return values


def _nonnegative_int(value: Any) -> int | None:
    if isinstance(value, bool):
        return None
    try:
        number = float(value)
    except (TypeError, ValueError):
        return None
    if not math.isfinite(number) or number < 0.0 or not number.is_integer():
        return None
    return int(number)


def summarize_trace(
    path: Path, *, required_visible_nodes: int | None = None
) -> dict[str, Any]:
    """Build the stable scenario fields consumed by acceptance reports.

    When a visibility tier is supplied, hard timing metrics start at the first
    interaction frame that reaches the tier. This prevents lower-zoom warmup
    samples from being attributed to the target-tier budget.
    """

    ready, frames = parse_trace(path)
    pan = _interaction_values(frames, "pan")
    zoom = _interaction_values(frames, "zoom")
    measured_interaction_frames = [
        event
        for event in frames
        if event.get("interaction") in {"pan", "zoom"}
        and _event_total_ms(event) is not None
    ]
    evaluated_interaction_frames = measured_interaction_frames
    if required_visible_nodes is not None:
        if required_visible_nodes <= 0:
            raise ValueError("required_visible_nodes must be positive")
        for index, event in enumerate(measured_interaction_frames):
            rendered = _nonnegative_int(event.get("rendered_nodes")) or 0
            if rendered >= required_visible_nodes:
                evaluated_interaction_frames = measured_interaction_frames[index:]
                break
        else:
            evaluated_interaction_frames = []
    pan_render_cycle = _interaction_values(
        evaluated_interaction_frames, "pan", "render_cycle_ms"
    )
    zoom_render_cycle = _interaction_values(
        evaluated_interaction_frames, "zoom", "render_cycle_ms"
    )
    rendered_nodes = []
    rendered_edges = []
    for event in measured_interaction_frames:
        rendered_nodes.append(_nonnegative_int(event.get("rendered_nodes")) or 0)
        rendered_edges.append(_nonnegative_int(event.get("rendered_edges")) or 0)
    zoom_values = _positive_values(measured_interaction_frames, "zoom")
    canvas_widths = _positive_values(measured_interaction_frames, "canvas_width")
    canvas_heights = _positive_values(measured_interaction_frames, "canvas_height")
    layout_widths = _positive_values(measured_interaction_frames, "layout_width")
    layout_heights = _positive_values(measured_interaction_frames, "layout_height")
    return {
        "ready": ready,
        "ready_sample_count": 1 if ready is not None else 0,
        "frame_count": len(frames),
        "pan_sample_count": len(pan),
        "zoom_sample_count": len(zoom),
        "pan_total_p95_ms": p95(pan),
        "zoom_total_p95_ms": p95(zoom),
        "pan_p95_ms": p95(pan_render_cycle),
        "zoom_p95_ms": p95(zoom_render_cycle),
        "post_peak_pan_sample_count": len(
            _interaction_values(evaluated_interaction_frames, "pan")
        ),
        "post_peak_zoom_sample_count": len(
            _interaction_values(evaluated_interaction_frames, "zoom")
        ),
        "pan_render_build_p95_ms": p95(
            _interaction_values(evaluated_interaction_frames, "pan", "render_build_ms")
        ),
        "zoom_render_build_p95_ms": p95(
            _interaction_values(evaluated_interaction_frames, "zoom", "render_build_ms")
        ),
        "pan_render_cycle_p95_ms": p95(pan_render_cycle),
        "zoom_render_cycle_p95_ms": p95(zoom_render_cycle),
        "rendered_nodes_peak": max(rendered_nodes, default=0),
        "rendered_edges_peak": max(rendered_edges, default=0),
        "zoom_min": min(zoom_values, default=None),
        "zoom_max": max(zoom_values, default=None),
        "canvas_width_peak": max(canvas_widths, default=None),
        "canvas_height_peak": max(canvas_heights, default=None),
        "layout_width_peak": max(layout_widths, default=None),
        "layout_height_peak": max(layout_heights, default=None),
    }


def _number(value: Any) -> float | None:
    if isinstance(value, bool):
        return None
    try:
        number = float(value)
    except (TypeError, ValueError):
        return None
    return number if math.isfinite(number) else None


def validate_case(result: Mapping[str, Any], requirements: PerformanceRequirements) -> list[str]:
    """Return every hard-gate violation without hiding partial evidence."""

    errors: list[str] = []
    required = requirements.required_visible_nodes
    budget = float(requirements.p95_budget_ms)

    driver_error = result.get("driver_error")
    if driver_error:
        errors.append(f"driver error: {driver_error}")

    expected_sha256 = requirements.expected_fixture_sha256
    if expected_sha256 is not None:
        actual_sha256 = result.get("sha256")
        normalized_actual = (
            actual_sha256.strip().lower() if isinstance(actual_sha256, str) else ""
        )
        if normalized_actual != expected_sha256:
            errors.append(
                "fixture sha256 does not match the fixed acceptance fixture "
                f"(expected {expected_sha256}, got {normalized_actual or 'missing'})"
            )

    if (_nonnegative_int(result.get("ready_sample_count")) or 0) < 1:
        errors.append("no mindmap_ready sample")
    ready = result.get("ready")
    if not isinstance(ready, Mapping):
        errors.append("mindmap_ready payload is missing")
        total_nodes: int | None = None
    else:
        open_ms = _number(ready.get("open_to_interactive_ms"))
        total_nodes = _nonnegative_int(ready.get("total_nodes"))
        if open_ms is None or open_ms <= 0:
            errors.append("open_to_interactive_ms must be a positive finite value")
        elif open_ms > requirements.ready_budget_ms:
            errors.append(
                f"open_to_interactive {open_ms:.1f}ms exceeds "
                f"{requirements.ready_budget_ms:.1f}ms"
            )
        if total_nodes is None or total_nodes <= 0:
            errors.append("ready total_nodes must be a positive integer")
        elif total_nodes < required:
            errors.append(
                f"fixture total_nodes {total_nodes} does not support the "
                f"required {required}-visible-node scenario"
            )

    frame_count = _nonnegative_int(result.get("frame_count")) or 0
    if frame_count <= 0:
        errors.append("no mindmap_frame samples")

    pan_count = _nonnegative_int(result.get("pan_sample_count")) or 0
    if pan_count < requirements.min_pan_samples:
        errors.append(
            f"pan samples {pan_count} < required {requirements.min_pan_samples}"
        )
    zoom_count = _nonnegative_int(result.get("zoom_sample_count")) or 0
    if zoom_count < requirements.min_zoom_samples:
        errors.append(
            f"zoom samples {zoom_count} < required {requirements.min_zoom_samples}"
        )
    if frame_count < pan_count + zoom_count:
        errors.append(
            f"frame_count {frame_count} is smaller than pan+zoom samples "
            f"{pan_count + zoom_count}"
        )

    rendered_nodes_peak = _nonnegative_int(result.get("rendered_nodes_peak"))
    p95_evaluated = rendered_nodes_peak is not None and rendered_nodes_peak >= required
    if rendered_nodes_peak is None:
        errors.append("rendered_nodes_peak must be a nonnegative integer")
    elif rendered_nodes_peak < required:
        errors.append(
            f"rendered_nodes_peak {rendered_nodes_peak} < required {required}; "
            "pan/zoom p95 was not evaluated for the target tier"
        )
    elif total_nodes is not None and rendered_nodes_peak > total_nodes:
        errors.append(
            f"rendered_nodes_peak {rendered_nodes_peak} exceeds ready total_nodes "
            f"{total_nodes}"
        )

    if p95_evaluated:
        for interaction in ("pan", "zoom"):
            measured = _number(result.get(f"{interaction}_p95_ms"))
            if measured is None:
                errors.append(f"{interaction} p95 is missing")
            elif measured < 0.0:
                errors.append(f"{interaction} p95 must be nonnegative")
            elif measured > budget:
                errors.append(
                    f"{interaction} p95 {measured:.3f}ms exceeds {budget:.1f}ms"
                )

    rendered_edges_peak = _nonnegative_int(result.get("rendered_edges_peak"))
    if rendered_edges_peak is None or rendered_edges_peak <= 0:
        errors.append("rendered_edges_peak must be positive")
    return errors


def finalize_case(
    result: dict[str, Any], requirements: PerformanceRequirements
) -> dict[str, Any]:
    result["required_visible_nodes"] = requirements.required_visible_nodes
    result["min_pan_samples"] = requirements.min_pan_samples
    result["min_zoom_samples"] = requirements.min_zoom_samples
    result["open_to_interactive_budget_ms"] = requirements.ready_budget_ms
    result["pan_zoom_p95_budget_ms"] = float(requirements.p95_budget_ms)
    result["expected_fixture_sha256"] = requirements.expected_fixture_sha256
    rendered_nodes_peak = _nonnegative_int(result.get("rendered_nodes_peak"))
    result["visibility_tier_reached"] = (
        rendered_nodes_peak is not None
        and rendered_nodes_peak >= requirements.required_visible_nodes
    )
    result["p95_evaluated"] = result["visibility_tier_reached"]
    errors = validate_case(result, requirements)
    result["status"] = "passed" if not errors else "failed"
    result["errors"] = errors
    return result


def validate_scenario_coverage(
    cases: Iterable[Mapping[str, Any]], *, allow_partial: bool = False
) -> list[str]:
    if allow_partial:
        return []
    required = {
        int(case.get("required_visible_nodes", 0))
        for case in cases
        if case.get("status") == "passed"
    }
    errors: list[str] = []
    if 500 not in required:
        errors.append("missing a passing 500-visible-node scenario")
    if not any(value >= 2_000 for value in required):
        errors.append("missing a passing 2,000-visible-node scenario")
    return errors
