#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PERF_DIR="$ROOT/scripts/performance"
APP_EXE="${KITE_MINDMAP_ACCEPTANCE_APP:-$ROOT/apps/macos/build/Kite.app/Contents/MacOS/KiteMindmapDev}"
FIXTURE="${KITE_MINDMAP_PERF_FIXTURE:-$ROOT/tests/fixtures/mindmap/kite-rust-gpui-capability.xmind}"
SYNTHETIC_NODES="${KITE_MINDMAP_PERF_SYNTHETIC_NODES:-5000}"
SKIP_FIXTURE="${KITE_MINDMAP_PERF_SKIP_FIXTURE:-0}"
SKIP_SYNTHETIC="${KITE_MINDMAP_PERF_SKIP_SYNTHETIC:-0}"
ALLOW_PARTIAL="${KITE_MINDMAP_PERF_ALLOW_PARTIAL:-0}"
INPUT_DRIVER_MODE="${KITE_MINDMAP_PERF_DRIVER:-auto}"
INPUT_FRAMES="${KITE_MINDMAP_PERF_INPUT_FRAMES:-400}"
OUT="${KITE_MINDMAP_PERF_OUT:-$ROOT/target/mindmap-performance/macos}"
SYNTHETIC="$OUT/synthetic-$SYNTHETIC_NODES.xmind"
INPUT_DRIVER="$OUT/mindmap-macos-input-driver"
PID=""
CASE_SPECS=()

cleanup() {
    if [[ -n "$PID" ]] && kill -0 "$PID" 2>/dev/null; then
        kill "$PID" 2>/dev/null || true
        wait "$PID" 2>/dev/null || true
    fi
}
trap cleanup EXIT INT TERM

find_app_pid() {
    local candidate command_line
    while IFS= read -r candidate; do
        [[ -n "$candidate" ]] || continue
        command_line="$(ps -p "$candidate" -o command= 2>/dev/null || true)"
        if [[ "$command_line" == "$APP_EXE" ]]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done < <(pgrep -f "$APP_EXE" 2>/dev/null || true)
    return 1
}

launch_acceptance_app() {
    local log="$1" fixture="$2" ready_file="$3" ready_screenshot="$4"
    local bundle="" existing="" candidate="" deadline
    if [[ "$APP_EXE" == *"/Contents/MacOS/"* ]]; then
        bundle="${APP_EXE%%/Contents/MacOS/*}"
    fi
    existing="$(find_app_pid || true)"
    if [[ -n "$existing" ]]; then
        echo "quit the existing Kite Mindmap process before performance capture: $existing" >&2
        return 1
    fi
    if [[ -n "$bundle" && "$bundle" == *.app ]]; then
        open -n --fresh -a "$bundle" \
            --env KITE_MINDMAP_ACCEPTANCE=editor \
            --env KITE_MINDMAP_ACCEPTANCE_PATH="$fixture" \
            --env KITE_MINDMAP_ACCEPTANCE_READY_FILE="$ready_file" \
            --env KITE_MINDMAP_ACCEPTANCE_SCREENSHOT="$ready_screenshot" \
            --env KITE_MINDMAP_PERF_TRACE=1 \
            --env KITE_MINDMAP_PERF_EXPAND_AFTER_READY=1 \
            -o "$log" --stderr "$log"
        deadline=$((SECONDS + 20))
        while (( SECONDS < deadline )); do
            candidate="$(find_app_pid || true)"
            if [[ -n "$candidate" ]]; then
                PID="$candidate"
                return 0
            fi
            sleep 0.2
        done
        echo "timed out launching the Kite Mindmap app bundle" >&2
        return 1
    fi
    KITE_MINDMAP_ACCEPTANCE=editor \
    KITE_MINDMAP_ACCEPTANCE_PATH="$fixture" \
    KITE_MINDMAP_ACCEPTANCE_READY_FILE="$ready_file" \
    KITE_MINDMAP_ACCEPTANCE_SCREENSHOT="$ready_screenshot" \
    KITE_MINDMAP_PERF_TRACE=1 \
    KITE_MINDMAP_PERF_EXPAND_AFTER_READY=1 \
        "$APP_EXE" >"$log" 2>&1 &
    PID=$!
}

test -x "$APP_EXE" || { echo "missing app executable: $APP_EXE" >&2; exit 1; }
[[ "$INPUT_DRIVER_MODE" =~ ^(auto|native|manual)$ ]] || {
    echo "KITE_MINDMAP_PERF_DRIVER must be auto, native, or manual" >&2
    exit 2
}
if [[ ! "$INPUT_FRAMES" =~ ^[0-9]+$ ]] || (( INPUT_FRAMES < 30 )); then
    echo "KITE_MINDMAP_PERF_INPUT_FRAMES must be an integer >= 30" >&2
    exit 2
fi
mkdir -p "$OUT"

if [[ "$INPUT_DRIVER_MODE" != "manual" ]]; then
    xcrun swiftc \
        -O \
        -framework AppKit \
        -framework ApplicationServices \
        "$PERF_DIR/macos_mindmap_input_driver.swift" \
        -o "$INPUT_DRIVER"
fi

if [[ "$SKIP_FIXTURE" != "1" ]]; then
    test -f "$FIXTURE" || { echo "missing fixture: $FIXTURE" >&2; exit 1; }
    CASE_SPECS+=("capability-3019|$FIXTURE|500")
fi

if [[ "$SKIP_SYNTHETIC" != "1" ]]; then
    python3 - "$SYNTHETIC" "$SYNTHETIC_NODES" "$PERF_DIR" <<'PY'
import sys
from pathlib import Path

path = Path(sys.argv[1])
node_count = int(sys.argv[2])
sys.path.insert(0, sys.argv[3])
from mindmap_ui_perf_contract import synthetic_xmind

synthetic_xmind(path, node_count)
PY
    if (( SYNTHETIC_NODES >= 2000 )); then
        SYNTHETIC_TARGET=2000
    else
        SYNTHETIC_TARGET=500
    fi
    CASE_SPECS+=("synthetic-$SYNTHETIC_NODES|$SYNTHETIC|$SYNTHETIC_TARGET")
fi

if (( ${#CASE_SPECS[@]} == 0 )); then
    echo "at least one macOS performance fixture is required" >&2
    exit 1
fi

write_manual_driver_report() {
    local report_path="$1"
    local reason="$2"
    python3 - "$report_path" "$reason" <<'PY'
import json
import sys
from pathlib import Path

path = Path(sys.argv[1])
path.write_text(
    json.dumps(
        {
            "schema_version": 1,
            "status": "completed",
            "mode": "manual",
            "reason": sys.argv[2],
            "trace_validation": "deferred-to-mindmap_ui_macos.sh",
        },
        indent=2,
        sort_keys=True,
    )
    + "\n",
    encoding="utf-8",
)
PY
}

manual_drive() {
    local report_path="$1"
    local reason="$2"
    echo "Accessibility input is unavailable or manual mode was requested."
    echo "In the Kite Mindmap window, pan and zoom until the status/trace shows"
    echo "at least 20 pan and 20 zoom samples, then press Return."
    if ! IFS= read -r _; then
        echo "manual fallback requires an interactive terminal" >&2
        return 1
    fi
    write_manual_driver_report "$report_path" "$reason"
}

run_case() {
    local label="$1"
    local fixture="$2"
    local required_visible="$3"
    local log="$OUT/$label.log"
    local ready_file="$OUT/$label.ready.json"
    local driver_report="$OUT/$label.driver.json"
    local ready_screenshot="$OUT/$label-ready.png"
    local screenshot="$OUT/$label.png"
    local window_id=""
    local driver_status=0

    rm -f "$log" "$ready_file" "$driver_report" "$ready_screenshot" "$screenshot"
    launch_acceptance_app "$log" "$fixture" "$ready_file" "$ready_screenshot"

    for _ in $(seq 1 150); do
        [[ -s "$ready_file" ]] && break
        kill -0 "$PID" 2>/dev/null || {
            echo "$label exited before ready" >&2
            cat "$log" >&2
            return 1
        }
        sleep 0.2
    done
    [[ -s "$ready_file" ]] || {
        echo "$label timed out waiting for ready file" >&2
        cat "$log" >&2
        return 1
    }

    window_id="$(python3 - "$ready_file" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as handle:
    payload = json.load(handle)
print(payload.get("windowNumber", 0))
PY
)"

    echo "Kite Mindmap [$label] is ready: required_visible_nodes=$required_visible."
    case "$INPUT_DRIVER_MODE" in
        manual)
            manual_drive "$driver_report" "explicit-manual-mode" || return 1
            ;;
        auto|native)
            local driver_args=(
                --pid "$PID"
                --title "Mindmap"
                --frames "$INPUT_FRAMES"
                --output "$driver_report"
            )
            if [[ "$window_id" =~ ^[0-9]+$ ]] && (( window_id > 0 )); then
                driver_args+=(--window-id "$window_id")
            fi
            set +e
            "$INPUT_DRIVER" "${driver_args[@]}"
            driver_status=$?
            set -e
            if (( driver_status == 3 )); then
                if [[ "$INPUT_DRIVER_MODE" == "auto" && -t 0 ]]; then
                    manual_drive "$driver_report" "accessibility-permission-denied" || return 1
                else
                    echo "grant Accessibility permission to the terminal/agent host," >&2
                    echo "or rerun with KITE_MINDMAP_PERF_DRIVER=manual in a GUI session" >&2
                    return 1
                fi
            elif (( driver_status != 0 )); then
                echo "native macOS input driver failed with status $driver_status" >&2
                return 1
            fi
            ;;
    esac

    sleep 1
    if [[ ! "$window_id" =~ ^[0-9]+$ ]] || (( window_id <= 0 )); then
        echo "$label did not report a native window id for screenshot capture" >&2
        return 1
    fi
    if ! screencapture -x -l "$window_id" "$screenshot"; then
        echo "$label could not capture screenshot $screenshot" >&2
        return 1
    fi
    test -s "$screenshot" || {
        echo "$label screenshot is empty: $screenshot" >&2
        return 1
    }
    cleanup
    PID=""
}

for index in "${!CASE_SPECS[@]}"; do
    IFS='|' read -r LABEL CASE_FIXTURE REQUIRED_VISIBLE <<< "${CASE_SPECS[$index]}"
    if ! run_case "$LABEL" "$CASE_FIXTURE" "$REQUIRED_VISIBLE"; then
        echo "$LABEL did not produce a ready editor; retaining failure evidence." >&2
        cleanup
        PID=""
    fi
done

python3 - "$OUT" "$PERF_DIR" "$ALLOW_PARTIAL" "$APP_EXE" "${CASE_SPECS[@]}" <<'PY'
import hashlib
import json
import platform
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

out = Path(sys.argv[1])
perf_dir = Path(sys.argv[2])
allow_partial = sys.argv[3] == "1"
app_exe = Path(sys.argv[4])
specs = sys.argv[5:]
sys.path.insert(0, str(perf_dir))

from mindmap_ui_perf_contract import (
    MIN_PAN_SAMPLES,
    MIN_ZOOM_SAMPLES,
    READY_BUDGET_MS,
    VISIBLE_500_P95_BUDGET_MS,
    VISIBLE_2000_P95_BUDGET_MS,
    PerformanceRequirements,
    finalize_case,
    summarize_trace,
    validate_scenario_coverage,
)

cases = []
for spec in specs:
    label, fixture, required_visible = spec.split("|", 2)
    fixture_path = Path(fixture)
    trace = out / f"{label}.log"
    driver_path = out / f"{label}.driver.json"
    ready_screenshot = out / f"{label}-ready.png"
    screenshot = out / f"{label}.png"
    driver = None
    if driver_path.is_file():
        try:
            driver = json.loads(driver_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as error:
            driver = {"status": "invalid", "error": str(error)}
    result = {
        "label": label,
        "xmind": str(fixture_path),
        "sha256": hashlib.sha256(fixture_path.read_bytes()).hexdigest(),
        "trace": str(trace),
        "input_driver": driver,
        "ready_screenshot": str(ready_screenshot),
        "ready_screenshot_sha256": (
            hashlib.sha256(ready_screenshot.read_bytes()).hexdigest()
            if ready_screenshot.is_file()
            else None
        ),
        "screenshot": str(screenshot),
        "screenshot_sha256": (
            hashlib.sha256(screenshot.read_bytes()).hexdigest()
            if screenshot.is_file()
            else None
        ),
        **summarize_trace(trace),
        "rss_start_bytes": None,
        "rss_end_bytes": None,
        "rss_growth_bytes": None,
    }
    cases.append(
        finalize_case(
            result,
            PerformanceRequirements(required_visible_nodes=int(required_visible)),
        )
    )

full_coverage = not validate_scenario_coverage(cases)
coverage_errors = validate_scenario_coverage(cases, allow_partial=allow_partial)
case_errors = [
    f"{case['label']}: {error}"
    for case in cases
    for error in case.get("errors", [])
]
for case in cases:
    for field in ("ready_screenshot", "screenshot"):
        path = Path(case[field])
        if not path.is_file() or path.stat().st_size == 0:
            case_errors.append(f"{case['label']}: missing {field}: {path}")
errors = coverage_errors + case_errors
report_status = "failed" if errors else ("passed" if full_coverage else "partial")
primary = cases[0]
repo_root = perf_dir.parents[1]


def git_output(*arguments: str) -> str | None:
    try:
        return subprocess.run(
            ["git", "-C", str(repo_root), *arguments],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return None


tested_commit = git_output("rev-parse", "HEAD")
git_branch = git_output("rev-parse", "--abbrev-ref", "HEAD")
git_status = git_output("status", "--porcelain", "--untracked-files=no")
report = {
    "schema_version": 2,
    "generated_at": datetime.now(timezone.utc).isoformat(),
    "status": report_status,
    "full_acceptance": full_coverage and not errors,
    "errors": errors,
    "fixture": primary["xmind"],
    "fixture_sha256": primary["sha256"],
    "tested_commit": tested_commit,
    "git_branch": git_branch,
    "git_dirty": bool(git_status),
    "app_executable": str(app_exe),
    "app_sha256": hashlib.sha256(app_exe.read_bytes()).hexdigest() if app_exe.is_file() else None,
    "ready": primary["ready"],
    "ready_sample_count": primary["ready_sample_count"],
    "frame_count": primary["frame_count"],
    "pan_sample_count": primary["pan_sample_count"],
    "zoom_sample_count": primary["zoom_sample_count"],
    "pan_p95_ms": primary["pan_p95_ms"],
    "zoom_p95_ms": primary["zoom_p95_ms"],
    "rendered_nodes_peak": primary["rendered_nodes_peak"],
    "rendered_edges_peak": primary["rendered_edges_peak"],
    "budgets": {
        "open_to_interactive_ms": READY_BUDGET_MS,
        "pan_zoom_500_visible_p95_ms": VISIBLE_500_P95_BUDGET_MS,
        "pan_zoom_2000_visible_p95_ms": VISIBLE_2000_P95_BUDGET_MS,
        "min_pan_samples": MIN_PAN_SAMPLES,
        "min_zoom_samples": MIN_ZOOM_SAMPLES,
        "required_scenarios": ["500 visible nodes", "2,000 visible nodes"],
    },
    "platform": {
        "system": platform.system(),
        "release": platform.release(),
        "machine": platform.machine(),
        "python": platform.python_version(),
    },
    "cases": cases,
    "notes": [
        "Frame timing comes from the macOS Canvas draw callback, not Rust Core layout timing.",
        "Native input is posted as CoreGraphics mouse drags and Command-minus/equal key events; manual input is used only when Accessibility permission is unavailable or explicitly requested.",
        "A report passes only when both visible-node tiers have enough native pan/zoom samples and meet their p95 budgets.",
        "The synthetic fixture uses long sibling chains so minimum-zoom panning can expose 2,000 rendered nodes.",
    ],
}
report_path = out / "mindmap-ui-macos.json"
report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
print(report_path)
if errors:
    for error in errors:
        print(f"performance gate failed: {error}", file=sys.stderr)
    raise SystemExit(1)
PY
