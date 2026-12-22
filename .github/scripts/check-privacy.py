#!/usr/bin/env python3
from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path

ALLOWED_IMAGES = {
    "assets/agent-icons/claude-code.svg",
    "assets/agent-icons/codex.svg",
    "assets/file-icons/file-archive.svg",
    "assets/file-icons/file-audio.svg",
    "assets/file-icons/file-code.svg",
    "assets/file-icons/file-image.svg",
    "assets/file-icons/file-text.svg",
    "assets/file-icons/file-video.svg",
    "assets/file-icons/file.svg",
    "assets/file-icons/folder.svg",
    "assets/icon/kite-icon.svg",
    "assets/kite.icns",
    "assets/kite.ico",
    "assets/kite-icon-master.png",
    "assets/kite-icon-preview.png",
    "prototypes/rust-glass-unified-shell/demo-preview-final.png",
    "prototypes/rust-glass-unified-shell/demo-preview-light-windows.png",
    "prototypes/macos-three-column-ui/preview-agent-inspector.png",
    "prototypes/macos-three-column-ui/preview-agent-window.png",
    "prototypes/macos-three-column-ui/preview-columns.png",
    "prototypes/macos-three-column-ui/preview-command-palette.png",
    "prototypes/macos-three-column-ui/preview-context-agent-nav.png",
    "prototypes/macos-three-column-ui/preview-context-directory.png",
    "prototypes/macos-three-column-ui/preview-context-disk.png",
    "prototypes/macos-three-column-ui/preview-context-file.png",
    "prototypes/macos-three-column-ui/preview-context-modifiers.png",
    "prototypes/macos-three-column-ui/preview-context-multi.png",
    "prototypes/macos-three-column-ui/preview-context-native.png",
    "prototypes/macos-three-column-ui/preview-context-open-in.png",
    "prototypes/macos-three-column-ui/preview-context-open-with.png",
    "prototypes/macos-three-column-ui/preview-context-submenu.png",
    "prototypes/macos-three-column-ui/preview-context-workspace.png",
    "prototypes/macos-three-column-ui/preview-details.png",
    "prototypes/macos-three-column-ui/preview-directory-properties-columns.png",
    "prototypes/macos-three-column-ui/preview-directory-properties-zoom.png",
    "prototypes/macos-three-column-ui/preview-directory-properties.png",
    "prototypes/macos-three-column-ui/preview-document-inspector-collapsed.png",
    "prototypes/macos-three-column-ui/preview-document-split.png",
    "prototypes/macos-three-column-ui/preview-document.png",
    "prototypes/macos-three-column-ui/preview-git.png",
    "prototypes/macos-three-column-ui/preview-grouping.png",
    "prototypes/macos-three-column-ui/preview-icons.png",
    "prototypes/macos-three-column-ui/preview-layout-annotations.png",
    "prototypes/macos-three-column-ui/preview-main-light.png",
    "prototypes/macos-three-column-ui/preview-main.png",
    "prototypes/macos-three-column-ui/preview-mindmap.png",
    "prototypes/macos-three-column-ui/preview-shelf.png",
    "prototypes/macos-three-column-ui/preview-sidebar-collapsed.png",
    "prototypes/macos-three-column-ui/preview-sort-menu.png",
    "prototypes/macos-three-column-ui/preview-tab-curtain.png",
    "prototypes/macos-three-column-ui/preview-v1-archive.png",
    "docs/images/kite-product-preview-sidebar.png",
    "docs/images/git-graph-acceptance-v0.6.97/macos-git-graph-1440x900.png",
    "docs/images/git-graph-acceptance-v0.6.97/macos-git-graph-narrow-900x700.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-empty.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-ready.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-streaming.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-codex-completed.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-completed.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-cancelled.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-error.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-repair.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-permission.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-permission-rejected.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-narrow.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-diagnostics.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-settings.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-popout.png",
    "docs/images/agent-acceptance-v0.6.94/windows-agent-connection-test.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-empty.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-ready.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-streaming.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-permission.png",
    "docs/acceptance/mindmap/v1/windows-conversion-preview.png",
    "docs/acceptance/mindmap/v1/windows-text-preview.png",
    "docs/acceptance/mindmap/v1/windows-mindmap-editor.png",
    "docs/acceptance/mindmap/v1/xmind27-readback.png",
    "docs/acceptance/mindmap/macos/macos-mindmap-editor.png",
    "docs/acceptance/mindmap/macos/macos-conversion-preview.png",
    "docs/acceptance/mindmap/macos/macos-text-preview.png",
    "docs/acceptance/mindmap/physical-mac/macos-mindmap-editor.png",
    "docs/acceptance/mindmap/physical-mac/macos-conversion-preview.png",
    "docs/acceptance/mindmap/physical-mac/macos-text-preview.png",
    "docs/acceptance/mindmap/physical-mac/xmind27-clean-readback.png",
    "docs/acceptance/mindmap/physical-mac/release-gate/xmind27-capability-readback.png",
    "docs/acceptance/mindmap/physical-mac/release-gate/xmind27-advanced-objects-readback.png",
    "docs/acceptance/mindmap/macos-editor-lifecycle/macos-mindmap-editor.png",
    "docs/acceptance/mindmap/macos-editor-lifecycle/macos-mindmap-native-text-overlay.png",
    "docs/acceptance/mindmap/macos-editor-lifecycle/macos-mindmap-content-editor.png",
    "docs/acceptance/mindmap/macos-editor-lifecycle/macos-mindmap-relationships.png",
    "docs/acceptance/mindmap/macos-editor-lifecycle/macos-mindmap-sheets.png",
    "docs/acceptance/mindmap/macos-editor-lifecycle/macos-mindmap-tabs.png",
    "docs/acceptance/mindmap/macos-294-dirty-scene/macos-mindmap-294-zen-sheet0-detached.png",
    "docs/acceptance/mindmap/macos-294-dirty-scene/macos-mindmap-294-zen-sheet0-dirty-detached.png",
    "docs/acceptance/mindmap/macos-294-dirty-scene/macos-mindmap-294-zen-sheet1.png",
    "docs/acceptance/mindmap/physical-mac/issue-295/macos-mindmap-tabs-3.png",
    "docs/acceptance/mindmap/physical-mac/issue-295/macos-mindmap-restore-tabs.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-error.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-repair.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-diagnostics.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-narrow.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-cancelled.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-popout.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-settings.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-connection-test.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-unconfigured.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-codex-completed.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-keyboard-context.png",
    "docs/images/agent-acceptance-v0.6.94/macos-agent-keyboard-permission.png",
    "docs/images/acceptance/workbench-macos-20261201/files.jpg",
    "docs/images/acceptance/workbench-macos-20261201/documents-dirty.jpg",
    "docs/images/acceptance/workbench-macos-20261201/documents-close-dialog.jpg",
    "docs/images/acceptance/workbench-macos-20261201/documents-external-conflict.jpg",
    "docs/images/acceptance/workbench-macos-20261201/git.jpg",
    "docs/images/acceptance/workbench-macos-20261201/git-popout.jpg",
    "docs/images/acceptance/workbench-macos-20261201-r2/documents.jpg",
    "docs/images/acceptance/workbench-macos-20261201-r2/git-popout.jpg",
    "docs/images/acceptance/workbench-macos-20261201-r2/xmind-external.jpg",
    "docs/images/acceptance/workbench-macos-20261202-readonly/read-only.jpg",
    "tests/fixtures/markdown/assets/kite.png",
    "prototypes/rust-glass-unified-shell/demo-preview-final.png",
    "prototypes/rust-glass-unified-shell/demo-preview-light-windows.png",
}
IMAGE_SUFFIXES = {".png", ".jpg", ".jpeg", ".webp", ".bmp"}
ALLOWED_WINDOWS_USERS = {"Example", "Kite", "Public", "runner", "runneradmin", "<name>"}
ALLOWED_UNIX_USERS = {"Example", "example", "<name>", "runner", "Shared"}
WINDOWS_USER = re.compile(r"C:\\Users\\([^\\\s\"'<>]+)")
UNIX_USER = re.compile(r"/Users/([^/\s\"'<>]+)")
PERSONAL_EMAIL = re.compile(
    r"\b[A-Za-z0-9._%+-]+@(?:gmail|qq|163|126|outlook|hotmail)\.[A-Za-z]{2,}\b",
    re.IGNORECASE,
)
ALLOWED_CPU = {"Generic CPU", "Generic Apple Silicon", "Generic x64 CPU"}
ALLOWED_OS = {"unknown", "macOS"}


def tracked_files() -> list[str]:
    output = subprocess.check_output(["git", "ls-files", "-z"])
    return [item for item in output.decode("utf-8").split("\0") if item]


def check_host(data: object, path: str, failures: list[str], seen: set[int]) -> None:
    if id(data) in seen:
        return
    if isinstance(data, dict):
        seen.add(id(data))
        host = data.get("host")
        if isinstance(host, dict):
            cpu = host.get("cpu_model")
            os_version = host.get("os_version")
            if cpu not in ALLOWED_CPU:
                failures.append(f"{path}: personal cpu_model")
            if os_version not in ALLOWED_OS:
                failures.append(f"{path}: personal os_version")
            for key in (
                "logical_cores",
                "memory_bytes",
                "fixture_disk_total_bytes",
                "fixture_disk_available_bytes",
            ):
                if host.get(key) not in (None, 0):
                    failures.append(f"{path}: personal host field {key}")
        for value in data.values():
            check_host(value, path, failures, seen)
    elif isinstance(data, list):
        seen.add(id(data))
        for value in data:
            check_host(value, path, failures, seen)


def main() -> int:
    failures: list[str] = []
    for rel in tracked_files():
        path = Path(rel)
        suffix = path.suffix.lower()
        if suffix in IMAGE_SUFFIXES or suffix == ".svg":
            if rel not in ALLOWED_IMAGES:
                failures.append(f"{rel}: tracked screenshot or unreviewed image")
            continue
        if rel in {"Cargo.lock", ".github/scripts/check-privacy.py"}:
            continue
        try:
            raw = path.read_bytes()
        except OSError as error:
            failures.append(f"{rel}: cannot read: {error}")
            continue
        if b"\0" in raw:
            continue
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError:
            continue
        for line_number, line in enumerate(text.splitlines(), 1):
            for match in WINDOWS_USER.finditer(line):
                if match.group(1) not in ALLOWED_WINDOWS_USERS:
                    failures.append(f"{rel}:{line_number}: personal Windows user path")
            for match in UNIX_USER.finditer(line):
                if match.group(1) not in ALLOWED_UNIX_USERS:
                    failures.append(f"{rel}:{line_number}: personal macOS user path")
            if PERSONAL_EMAIL.search(line):
                failures.append(f"{rel}:{line_number}: personal email address")
        if rel.startswith("docs/performance/") and suffix == ".json":
            try:
                check_host(json.loads(text), rel, failures, set())
            except json.JSONDecodeError as error:
                failures.append(f"{rel}: invalid JSON: {error}")

    if failures:
        print("Privacy check failed:")
        for failure in failures:
            print(f"- {failure}")
        return 1
    print("Privacy check passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
