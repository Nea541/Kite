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
REQUIRED_VISIBLE_TIERS = (500, 2_000)


@dataclass(frozen=True)
class PerformanceRequirements:
    required_visible_nodes: int
    min_pan_samples: int = MIN_PAN_SAMPLES
    min_zoom_samples: int = MIN_ZOOM_SAMPLES
    ready_budget_ms: float = READY_BUDGET_MS
    p95_budget_ms: float | None = None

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
    preferred_chain_count = 250 if node_count >= 5_000 else 500
    chain_count = min(preferred_chain_count, max(1, remaining))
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
    frames: Iterable[Mapping[str, Any]], interaction: str
) -> list[float]:
    values: list[float] = []
    for event in frames:
        if event.get("interaction") != interaction:
            continue
        try:
            value = float(event["total_ms"])
        except (KeyError, TypeError, ValueError):
            continue
        if math.isfinite(value):
            values.append(value)
    return values


def summarize_trace(path: Path) -> dict[str, Any]:
    """Build the stable scenario fields consumed by acceptance reports."""

    ready, frames = parse_trace(path)
    pan = _interaction_values(frames, "pan")
    zoom = _interaction_values(frames, "zoom")
    rendered_nodes = []
    rendered_edges = []
    for event in frames:
        try:
            rendered_nodes.append(int(event.get("rendered_nodes", 0)))
            rendered_edges.append(int(event.get("rendered_edges", 0)))
        except (TypeError, ValueError):
            rendered_nodes.append(0)
            rendered_edges.append(0)
    return {
        "ready": ready,
        "ready_sample_count": 1 if ready is not None else 0,
        "frame_count": len(frames),
        "pan_sample_count": len(pan),
        "zoom_sample_count": len(zoom),
        "pan_p95_ms": p95(pan),
        "zoom_p95_ms": p95(zoom),
        "rendered_nodes_peak": max(rendered_nodes, default=0),
        "rendered_edges_peak": max(rendered_edges, default=0),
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

    if int(result.get("ready_sample_count", 0)) < 1:
        errors.append("no mindmap_ready sample")
    ready = result.get("ready")
    if not isinstance(ready, Mapping):
        errors.append("mindmap_ready payload is missing")
    else:
        open_ms = _number(ready.get("open_to_interactive_ms"))
        total_nodes = _number(ready.get("total_nodes"))
        if open_ms is None or open_ms <= 0:
            errors.append("open_to_interactive_ms must be a positive finite value")
        elif open_ms > requirements.ready_budget_ms:
            errors.append(
                f"open_to_interactive {open_ms:.1f}ms exceeds "
                f"{requirements.ready_budget_ms:.1f}ms"
            )
        if total_nodes is None or total_nodes <= 0:
            errors.append("ready total_nodes must be positive")
        elif total_nodes < required:
            errors.append(
                f"fixture total_nodes {int(total_nodes)} does not support the "
                f"required {required}-visible-node scenario"
            )

    frame_count = int(result.get("frame_count", 0))
    if frame_count <= 0:
        errors.append("no mindmap_frame samples")

    pan_count = int(result.get("pan_sample_count", 0))
    if pan_count < requirements.min_pan_samples:
        errors.append(
            f"pan samples {pan_count} < required {requirements.min_pan_samples}"
        )
    zoom_count = int(result.get("zoom_sample_count", 0))
    if zoom_count < requirements.min_zoom_samples:
        errors.append(
            f"zoom samples {zoom_count} < required {requirements.min_zoom_samples}"
        )

    for interaction in ("pan", "zoom"):
        measured = _number(result.get(f"{interaction}_p95_ms"))
        if measured is None:
            errors.append(f"{interaction} p95 is missing")
        elif measured > budget:
            errors.append(
                f"{interaction} p95 {measured:.3f}ms exceeds {budget:.1f}ms"
            )

    rendered_nodes_peak = int(result.get("rendered_nodes_peak", 0))
    if rendered_nodes_peak < required:
        errors.append(
            f"rendered_nodes_peak {rendered_nodes_peak} < required {required}"
        )
    if int(result.get("rendered_edges_peak", 0)) <= 0:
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
