#!/usr/bin/env python3
"""Repeatable physical-Windows acceptance for Mindmap keyboard routing (#296).

The driver sends Win32 messages to the real GPUI HWND and uses UI Automation
for accessible input controls. The acceptance build writes an opt-in JSONL
trace from the actual Mindmap window; the driver cross-checks that trace with
window geometry, screenshots, and native file-dialog observations.

This script is intentionally fail-closed. It never substitutes Rust Core or
model tests for native UI evidence.

Requirements (Windows only):
  py -m pip install pillow psutil pywin32 pywinauto

Run on a physical interactive Windows desktop with a release or test build:
  cargo build --locked --features windows-ui,mindmap-acceptance
  py scripts/acceptance/mindmap_windows_keyboard.py `
    --kite-exe target/debug/kite-explorer.exe `
    --physical-attestation "I confirm this is physical hardware, not a VM or hosted runner."
"""
from __future__ import annotations

import argparse
import ctypes
import hashlib
import json
import os
import re
import subprocess
import sys
import time
import uuid
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Iterable

from PIL import Image, ImageStat

SCHEMA_VERSION = 1
ISSUE_ID = 296
PHYSICAL_ATTESTATION = "I confirm this is physical hardware, not a VM or hosted runner."
WM_GPUI_KEYDOWN = 0x0400 + 8
WM_KEYUP = 0x0101
WM_CHAR = 0x0102
WM_IME_STARTCOMPOSITION = 0x010D
WM_IME_COMPOSITION = 0x010F
GCS_COMPSTR = 0x0008
GCS_CURSORPOS = 0x0080
GCS_RESULTSTR = 0x0800
SCS_SETSTR = 1
NI_COMPOSITIONSTR = 0x0015
CPS_COMPLETE = 1
WM_CLOSE = 0x0010
WM_LBUTTONDOWN = 0x0201
WM_LBUTTONUP = 0x0202
MK_LBUTTON = 0x0001
MIN_WINDOW_WIDTH = 800
MIN_WINDOW_HEIGHT = 550
DEFAULT_FIXTURE = Path("tests/fixtures/mindmap/xmind-zen-multisheet.xmind")
IME_PROBE_TEXT = "你好"


def utc_now() -> str:
    return datetime.now(timezone.utc).isoformat()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def command_output(args: list[str], *, check: bool = False) -> str:
    result = subprocess.run(args, text=True, capture_output=True, check=False)
    if check and result.returncode != 0:
        raise RuntimeError((result.stderr or result.stdout).strip())
    return result.stdout.strip()


def git_snapshot(repo: Path) -> dict[str, Any]:
    commit = command_output(["git", "-C", str(repo), "rev-parse", "HEAD"])
    branch = command_output(["git", "-C", str(repo), "rev-parse", "--abbrev-ref", "HEAD"])
    status = command_output(["git", "-C", str(repo), "status", "--porcelain=v1"])
    return {
        "commit": commit or None,
        "branch": branch or None,
        "clean": not bool(status),
        "dirty_paths": [line[3:] for line in status.splitlines() if len(line) >= 4],
    }


def portable_path(path: Path, repo: Path) -> str:
    resolved = path.resolve()
    try:
        return resolved.relative_to(repo.resolve()).as_posix()
    except ValueError:
        return str(resolved)


@dataclass(frozen=True)
class WindowInfo:
    hwnd: int
    pid: int
    title: str
    class_name: str
    rect: tuple[int, int, int, int]


@dataclass
class TraceCursor:
    path: Path
    events: list[dict[str, Any]] = field(default_factory=list)
    next_index: int = 0
    parsed_bytes: int = 0

    def _load(self) -> None:
        if not self.path.exists():
            return
        data = self.path.read_bytes()
        if len(data) <= self.parsed_bytes:
            if len(data) < self.parsed_bytes:
                self.parsed_bytes = 0
                self.events.clear()
                self.next_index = 0
            return
        chunk = data[self.parsed_bytes :]
        if not chunk.endswith(b"\n"):
            split = chunk.rfind(b"\n")
            if split < 0:
                return
            chunk = chunk[: split + 1]
        self.parsed_bytes += len(chunk)
        for raw_line in chunk.splitlines():
            if not raw_line.strip():
                continue
            try:
                value = json.loads(raw_line.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError) as error:
                raise RuntimeError(f"invalid acceptance trace line: {error}") from error
            if not isinstance(value, dict):
                raise RuntimeError("acceptance trace line is not a JSON object")
            self.events.append(value)

    def pending(self) -> list[dict[str, Any]]:
        self._load()
        return self.events[self.next_index :]

    def drain(self) -> list[dict[str, Any]]:
        events = self.pending()
        self.next_index = len(self.events)
        return events

    def wait_for(
        self,
        predicate: Callable[[dict[str, Any]], bool],
        *,
        timeout: float = 10.0,
        description: str = "trace event",
    ) -> dict[str, Any]:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            pending = self.pending()
            for index, event in enumerate(pending):
                if predicate(event):
                    self.next_index += index + 1
                    return event
            if pending:
                self.next_index += len(pending)
            time.sleep(0.05)
        recent = [event.get("kind") for event in self.events[-8:]]
        raise TimeoutError(f"timed out waiting for {description}; recent events={recent}")


def trace_kind(event: dict[str, Any]) -> str | None:
    value = event.get("kind")
    return value if isinstance(value, str) else None


def edit_is(event: dict[str, Any], prefix: str) -> bool:
    edit = event.get("details", {}).get("edit")
    return isinstance(edit, str) and edit.startswith(prefix)


def dialog_is(event: dict[str, Any], dialog: str) -> bool:
    return (
        trace_kind(event) == "dialog_requested"
        and event.get("details", {}).get("dialog") == dialog
    )


def input_event_is(
    event: dict[str, Any], input_name: str, event_kind: str | None = None
) -> bool:
    details = event.get("details", {})
    return (
        trace_kind(event) == "input_event"
        and details.get("input") == input_name
        and (event_kind is None or details.get("event") == event_kind)
    )


def event_primary_id(event: dict[str, Any]) -> str | None:
    value = event.get("primary_id")
    return value if isinstance(value, str) else None


def event_inspector_visible(event: dict[str, Any]) -> bool | None:
    value = event.get("inspector_visible")
    return value if isinstance(value, bool) else None


def event_topic_count(event: dict[str, Any]) -> int | None:
    value = event.get("topic_count")
    return value if isinstance(value, int) and value >= 0 else None


def event_preorder(event: dict[str, Any]) -> list[str]:
    value = event.get("preorder")
    if not isinstance(value, list):
        return []
    return [item for item in value if isinstance(item, str)]


def validate_png(path: Path) -> dict[str, Any]:
    with Image.open(path) as image:
        rgb = image.convert("RGB")
        width, height = rgb.size
        luminance = rgb.convert("L")
        stats = ImageStat.Stat(luminance)
        colors = rgb.getcolors(maxcolors=1_000_000) or []
        stddev = float(stats.stddev[0]) if stats.stddev else 0.0
        failures = []
        if width < MIN_WINDOW_WIDTH or height < MIN_WINDOW_HEIGHT:
            failures.append(f"dimensions {width}x{height} below {MIN_WINDOW_WIDTH}x{MIN_WINDOW_HEIGHT}")
        if stddev < 4.0:
            failures.append(f"luminance stddev {stddev:.2f} < 4.0")
        if len(colors) < 16:
            failures.append(f"quantized colors {len(colors)} < 16")
        return {
            "width": width,
            "height": height,
            "luminance_stddev": round(stddev, 4),
            "quantized_colors": len(colors),
            "failures": failures,
        }


def machine_snapshot() -> dict[str, Any]:
    script = (
        "$cs=Get-CimInstance Win32_ComputerSystem;"
        "$bios=Get-CimInstance Win32_BIOS;"
        "[pscustomobject]@{"
        "Manufacturer=$cs.Manufacturer;Model=$cs.Model;"
        "LogicalProcessors=$cs.NumberOfLogicalProcessors;"
        "TotalPhysicalMemory=$cs.TotalPhysicalMemory;"
        "BIOSSerialNumber=$bios.SerialNumber;HypervisorPresent=$cs.HypervisorPresent"
        "}|ConvertTo-Json -Compress"
    )
    try:
        value = json.loads(
            command_output(["powershell", "-NoProfile", "-Command", script], check=True)
        )
    except Exception as error:
        return {"available": False, "error": str(error)}
    serial = value.get("BIOSSerialNumber")
    if isinstance(serial, str) and serial:
        value["bios_serial_sha256"] = hashlib.sha256(serial.encode("utf-8")).hexdigest()
    value.pop("BIOSSerialNumber", None)
    value["available"] = True
    return value


def virtual_markers(machine: dict[str, Any]) -> list[str]:
    haystack = " ".join(
        str(machine.get(key, "")) for key in ("Manufacturer", "Model")
    ).lower()
    markers = [
        marker
        for marker in (
            "virtual",
            "vmware",
            "virtualbox",
            "parallels",
            "qemu",
            "kvm",
            "hyper-v",
            "utm",
        )
        if marker in haystack
    ]
    return markers

class Win32Backend:
    def __init__(self) -> None:
        import psutil
        import win32api
        import win32con
        import win32gui
        import win32process
        import win32ui

        self.psutil = psutil
        self.win32api = win32api
        self.win32con = win32con
        self.win32gui = win32gui
        self.win32process = win32process
        self.win32ui = win32ui

    def enumerate_windows(self) -> list[WindowInfo]:
        rows: list[WindowInfo] = []

        def visit(hwnd: int, _: object) -> bool:
            if not self.win32gui.IsWindowVisible(hwnd):
                return True
            title = self.win32gui.GetWindowText(hwnd)
            if not title:
                return True
            _, pid = self.win32process.GetWindowThreadProcessId(hwnd)
            rows.append(
                WindowInfo(
                    hwnd=hwnd,
                    pid=pid,
                    title=title,
                    class_name=self.win32gui.GetClassName(hwnd),
                    rect=tuple(self.win32gui.GetWindowRect(hwnd)),
                )
            )
            return True

        self.win32gui.EnumWindows(visit, None)
        return rows

    def wait_for_kite(self, pid: int, title_fragment: str, timeout: float = 30.0) -> WindowInfo:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            candidates = [
                window
                for window in self.enumerate_windows()
                if window.pid == pid and title_fragment in window.title
            ]
            if candidates:
                return max(
                    candidates,
                    key=lambda window: (window.rect[2] - window.rect[0])
                    * (window.rect[3] - window.rect[1]),
                )
            time.sleep(0.1)
        raise TimeoutError(f"Kite Mindmap window for pid {pid} did not appear")

    def window_geometry(self, hwnd: int) -> dict[str, Any]:
        rect = tuple(self.win32gui.GetWindowRect(hwnd))
        client = tuple(self.win32gui.GetClientRect(hwnd))
        dpi = int(ctypes.windll.user32.GetDpiForWindow(hwnd))
        return {
            "title": self.win32gui.GetWindowText(hwnd),
            "class": self.win32gui.GetClassName(hwnd),
            "rect": list(rect),
            "client_rect": list(client),
            "dpi": dpi,
            "scale": round(dpi / 96.0, 4),
        }

    def foreground_hwnd(self) -> int:
        return int(self.win32gui.GetForegroundWindow())

    def ensure_foreground(self, hwnd: int, timeout: float = 3.0) -> None:
        self.win32gui.ShowWindow(hwnd, self.win32con.SW_MAXIMIZE)
        self.win32gui.BringWindowToTop(hwnd)
        user32 = ctypes.windll.user32
        kernel32 = ctypes.windll.kernel32
        current_thread = int(kernel32.GetCurrentThreadId())
        target_thread = int(self.win32process.GetWindowThreadProcessId(hwnd)[0])
        foreground_thread = int(
            self.win32process.GetWindowThreadProcessId(self.foreground_hwnd())[0]
        )
        attached: list[int] = []
        for thread_id in dict.fromkeys((target_thread, foreground_thread)):
            if not thread_id or thread_id == current_thread:
                continue
            try:
                if user32.AttachThreadInput(current_thread, thread_id, True):
                    attached.append(thread_id)
            except Exception:
                pass
        deadline = time.monotonic() + timeout
        attempt = 0
        try:
            while time.monotonic() < deadline:
                if attempt == 1:
                    # Release the Windows foreground lock without sending text
                    # to another application.
                    self.win32api.keybd_event(self.win32con.VK_MENU, 0, 0, 0)
                    self.win32api.keybd_event(
                        self.win32con.VK_MENU, 0, self.win32con.KEYEVENTF_KEYUP, 0
                    )
                elif attempt == 2:
                    try:
                        self.win32gui.SwitchToThisWindow(hwnd, True)
                    except Exception:
                        pass
                elif attempt >= 3:
                    try:
                        self.win32gui.PostMessage(
                            hwnd, 0x00A1, 2, 0  # WM_NCLBUTTONDOWN / HTCAPTION
                        )
                        self.win32gui.PostMessage(
                            hwnd, 0x00A2, 0, 0  # WM_NCLBUTTONUP
                        )
                    except Exception:
                        pass
                try:
                    self.win32gui.SetForegroundWindow(hwnd)
                    self.win32gui.SetActiveWindow(hwnd)
                except Exception:
                    pass
                time.sleep(0.05)
                if self.foreground_hwnd() == hwnd:
                    return
                attempt += 1
        finally:
            for thread_id in attached:
                try:
                    user32.AttachThreadInput(current_thread, thread_id, False)
                except Exception:
                    pass

    def restore_foreground(self, hwnd: int) -> None:
        if hwnd and self.win32gui.IsWindow(hwnd):
            try:
                self.win32gui.SetForegroundWindow(hwnd)
            except Exception:
                pass

    @staticmethod
    def _lparam_for_key(vk: int, scan: int, *, extended: bool = False, up: bool = False) -> int:
        value = 1 | (scan << 16)
        if extended:
            value |= 1 << 24
        if up:
            value |= (1 << 30) | (1 << 31)
        return value

    def post_key(self, hwnd: int, key: str) -> None:
        key = key.lower()
        vk = {
            "tab": 0x09,
            "enter": 0x0D,
            "escape": 0x1B,
            "space": 0x20,
            "left": 0x25,
            "up": 0x26,
            "right": 0x27,
            "down": 0x28,
            "delete": 0x2E,
            "f2": 0x71,
            "f": 0x46,
            "n": 0x4E,
            "o": 0x4F,
            "s": 0x53,
        }.get(key)
        if vk is None:
            raise ValueError(f"unsupported key {key!r}")
        scan = int(self.win32api.MapVirtualKey(vk, 0))
        extended = vk in {0x25, 0x26, 0x27, 0x28, 0x2E}
        down = self._lparam_for_key(vk, scan, extended=extended)
        up = self._lparam_for_key(vk, scan, extended=extended, up=True)
        user32 = ctypes.windll.user32
        if not user32.PostMessageW(hwnd, WM_GPUI_KEYDOWN, vk, ctypes.c_ssize_t(down)):
            raise RuntimeError(f"PostMessage WM_GPUI_KEYDOWN failed for {key}")
        user32.PostMessageW(hwnd, WM_KEYUP, vk, ctypes.c_ssize_t(up))

    def _key_event(self, vk: int, flags: int = 0) -> None:
        self.win32api.keybd_event(vk, 0, flags, 0)

    def send_alt_key(self, hwnd: int, key: str) -> None:
        """Send a real Alt+Arrow chord through the system input queue.

        GPUI reads modifiers from the target thread's GetKeyState. Mixing a
        physical Alt keydown with a posted custom keydown can race and deliver
        plain Up/Down. Keeping the entire chord in the same input queue orders
        Alt before the arrow exactly as a physical keyboard does.
        """
        vk = {"up": 0x26, "down": 0x28}[key]
        self.ensure_foreground(hwnd)
        try:
            self._key_event(0x12)
            time.sleep(0.03)
            self._key_event(vk)
            self._key_event(vk, 0x0002)
        finally:
            time.sleep(0.03)
            self._key_event(0x12, 0x0002)
            time.sleep(0.12)

    def send_ctrl_shortcut(self, hwnd: int, key: str, *, shift: bool = False) -> None:
        """Send a Ctrl chord through one native input queue."""
        vk = {"o": 0x4F, "n": 0x4E, "s": 0x53, "f": 0x46}[key]
        self.ensure_foreground(hwnd)
        try:
            self._key_event(0x11)
            if shift:
                self._key_event(0x10)
            time.sleep(0.03)
            self._key_event(vk)
            self._key_event(vk, 0x0002)
        finally:
            if shift:
                self._key_event(0x10, 0x0002)
            time.sleep(0.03)
            self._key_event(0x11, 0x0002)
            time.sleep(0.12)

    def send_ctrl_alt_shortcut(self, hwnd: int, key: str) -> None:
        """Send a Ctrl+Alt chord through one native input queue."""
        vk = {"f": 0x46}[key]
        self.ensure_foreground(hwnd)
        try:
            self._key_event(0x11)
            self._key_event(0x12)
            time.sleep(0.03)
            self._key_event(vk)
            self._key_event(vk, 0x0002)
        finally:
            self._key_event(0x12, 0x0002)
            time.sleep(0.03)
            self._key_event(0x11, 0x0002)
            time.sleep(0.12)

    def scroll_client(self, hwnd: int, x: int, y: int, delta: int) -> None:
        screen_x, screen_y = self.win32gui.ClientToScreen(hwnd, (int(x), int(y)))
        lparam = ((screen_y & 0xFFFF) << 16) | (screen_x & 0xFFFF)
        user32 = ctypes.windll.user32
        user32.PostMessageW(
            hwnd,
            0x020A,
            ctypes.c_size_t((delta & 0xFFFF) << 16),
            ctypes.c_ssize_t(lparam),
        )
        time.sleep(0.08)

    def send_text(self, hwnd: int, text: str) -> None:
        user32 = ctypes.windll.user32
        encoded = text.encode("utf-16-le")
        for index in range(0, len(encoded), 2):
            code = int.from_bytes(encoded[index : index + 2], "little")
            if not user32.PostMessageW(hwnd, WM_CHAR, code, ctypes.c_ssize_t(1)):
                raise RuntimeError("PostMessage WM_CHAR failed")

    def click_client(self, hwnd: int, x: int, y: int) -> None:
        user32 = ctypes.windll.user32
        lparam = (int(y) << 16) | (int(x) & 0xFFFF)
        user32.PostMessageW(hwnd, WM_LBUTTONDOWN, MK_LBUTTON, ctypes.c_ssize_t(lparam))
        user32.PostMessageW(hwnd, WM_LBUTTONUP, 0, ctypes.c_ssize_t(lparam))
        time.sleep(0.1)

    def simulate_ime_commit(self, hwnd: int, text: str) -> dict[str, Any]:
        """Type the Chinese probe through the real physical Microsoft Pinyin path.

        ImmGetContext is thread-local; a separate acceptance process cannot
        reliably retrieve the target window's HIMC. Use the same physical key
        stream a user would use: type each Pinyin syllable and commit its first
        candidate with Space. The caller still waits for GPUI's inline trace and
        the final Rename commit, so this remains fail-closed.
        """
        if text != IME_PROBE_TEXT:
            raise ValueError(f"unsupported IME probe text: {text!r}")
        parts = (("ni", "你"), ("hao", "好"))
        self.ensure_foreground(hwnd)
        details: dict[str, Any] = {
            "method": "physical-keyboard-microsoft-pinyin",
            "text": text,
            "parts": [],
        }
        for pinyin, expected in parts:
            for char in pinyin:
                vk = ord(char.upper())
                self._key_event(vk)
                self._key_event(vk, 0x0002)
                time.sleep(0.04)
            time.sleep(0.2)
            self._key_event(0x31)  # Digit 1 selects the first candidate.
            self._key_event(0x31, 0x0002)
            time.sleep(0.3)
            details["parts"].append(
                {"pinyin": pinyin, "expected": expected, "selection_key": "1"}
            )
        return details

    def wait_for_dialog(self, existing: set[int], timeout: float = 10.0) -> WindowInfo:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            for window in self.enumerate_windows():
                if window.hwnd not in existing and window.class_name == "#32770":
                    return window
            time.sleep(0.1)
        raise TimeoutError("native file dialog window (#32770) did not appear")

    def close_dialog(self, hwnd: int) -> None:
        """Cancel a common file dialog through targeted native messages."""
        for _ in range(3):
            if not self.win32gui.IsWindow(hwnd):
                return
            # IDCANCEL works for the common open/save dialog even when the
            # foreground-aware WM_CLOSE path is deferred by a modal prompt.
            self.win32gui.SendMessage(hwnd, 0x0111, 2, 0)
            time.sleep(0.15)
            if not self.win32gui.IsWindow(hwnd):
                return
            self.win32gui.PostMessage(hwnd, WM_CLOSE, 0, 0)
            time.sleep(0.35)
        if not self.win32gui.IsWindow(hwnd):
            return
        raise TimeoutError(f"native dialog {hwnd} did not close")

    def stop_process(self, process: subprocess.Popen[bytes]) -> None:
        if process.poll() is not None:
            return
        try:
            root = self.psutil.Process(process.pid)
            processes = [root, *root.children(recursive=True)]
        except Exception:
            processes = []
        for candidate in processes:
            try:
                candidate.terminate()
            except Exception:
                pass
        if processes:
            self.psutil.wait_procs(processes, timeout=5)
        try:
            process.wait(timeout=2)
        except Exception:
            pass


def capture_window(backend: Win32Backend, hwnd: int, path: Path) -> dict[str, Any]:
    path.parent.mkdir(parents=True, exist_ok=True)
    left, top, right, bottom = backend.win32gui.GetWindowRect(hwnd)
    width, height = right - left, bottom - top
    if width < MIN_WINDOW_WIDTH or height < MIN_WINDOW_HEIGHT:
        backend.win32gui.ShowWindow(hwnd, backend.win32con.SW_MAXIMIZE)
        time.sleep(0.25)
        left, top, right, bottom = backend.win32gui.GetWindowRect(hwnd)
        width, height = right - left, bottom - top
    if width <= 0 or height <= 0:
        raise RuntimeError(f"invalid window size {width}x{height}")
    window_dc = backend.win32gui.GetWindowDC(hwnd)
    source_dc = backend.win32ui.CreateDCFromHandle(window_dc)
    memory_dc = source_dc.CreateCompatibleDC()
    bitmap = backend.win32ui.CreateBitmap()
    bitmap.CreateCompatibleBitmap(source_dc, width, height)
    memory_dc.SelectObject(bitmap)
    try:
        if not ctypes.windll.user32.PrintWindow(hwnd, memory_dc.GetSafeHdc(), 2):
            raise RuntimeError(f"PrintWindow failed for hwnd={hwnd}")
        bitmap.SaveBitmapFile(memory_dc, str(path))
    finally:
        backend.win32gui.DeleteObject(bitmap.GetHandle())
        memory_dc.DeleteDC()
        source_dc.DeleteDC()
        backend.win32gui.ReleaseDC(hwnd, window_dc)
    validation = validate_png(path)
    return {
        "path": path.name,
        "sha256": sha256_file(path),
        "width": validation["width"],
        "height": validation["height"],
        "luminance_stddev": validation["luminance_stddev"],
        "quantized_colors": validation["quantized_colors"],
        "validation_failures": validation["failures"],
    }


def uia_window_snapshot(hwnd: int) -> dict[str, Any]:
    try:
        from pywinauto import Application
    except Exception as error:
        raise RuntimeError(f"pywinauto UIA is required: {error}") from error
    try:
        import win32process

        _, pid = win32process.GetWindowThreadProcessId(hwnd)
        application = Application(backend="uia").connect(process=pid)
        wrapper = next(
            window for window in application.windows() if window.handle == hwnd
        )
        descendants = wrapper.descendants()
    except Exception as error:
        raise RuntimeError(f"UIA could not inspect hwnd {hwnd}: {error}") from error
    names: list[str] = []
    controls: list[dict[str, Any]] = []
    for control in descendants[:512]:
        try:
            info = control.element_info
            name = str(getattr(info, "name", "") or "")
            control_type = str(getattr(info, "control_type", "") or "")
            rectangle = list(control.rectangle())
        except Exception:
            name, control_type, rectangle = "", "", None
        if name and name not in names:
            names.append(name)
        controls.append(
            {"name": name, "control_type": control_type, "rectangle": rectangle}
        )
    return {
        "connected": True,
        "title": wrapper.window_text(),
        "control_count": len(descendants),
        "names": names[:128],
        "controls": controls[:128],
    }


def uia_window_snapshot_best_effort(hwnd: int) -> dict[str, Any]:
    try:
        return uia_window_snapshot(hwnd)
    except Exception as error:
        return {"connected": False, "error": str(error)}


def find_snapshot_control(
    snapshot: dict[str, Any], names: Iterable[str]
) -> dict[str, Any]:
    wanted = tuple(names)
    for control in snapshot.get("controls", []):
        name = str(control.get("name", "") or "")
        if any(candidate == name or candidate in name for candidate in wanted):
            return control
    raise RuntimeError(f"UIA control not found; wanted one of {wanted!r}")


def find_uia_control(hwnd: int, names: Iterable[str]) -> tuple[Any, dict[str, Any]]:
    try:
        from pywinauto import Desktop
    except Exception as error:
        raise RuntimeError(f"pywinauto UIA is required: {error}") from error
    wanted = tuple(names)
    wrapper = Desktop(backend="uia").window(handle=hwnd)
    controls = wrapper.descendants()
    for control in controls:
        try:
            info = control.element_info
            name = str(getattr(info, "name", "") or "")
            control_type = str(getattr(info, "control_type", "") or "")
            if any(candidate == name or candidate in name for candidate in wanted):
                return control, {
                    "name": name,
                    "control_type": control_type,
                    "rectangle": list(control.rectangle()),
                }
        except Exception:
            continue
    raise RuntimeError(f"UIA control not found; wanted one of {wanted!r}")


def uia_focus_and_value(control: Any) -> dict[str, Any]:
    details: dict[str, Any] = {
        "focused": False,
        "value_before": None,
        "value_after": None,
    }
    try:
        details["value_before"] = str(control.iface_value.CurrentValue)
    except Exception:
        try:
            details["value_before"] = control.window_text()
        except Exception:
            pass
    try:
        control.set_focus()
        details["focused"] = True
    except Exception as error:
        details["focus_error"] = str(error)
        try:
            control.click_input()
            details["focused"] = True
            details["focused_via_click"] = True
        except Exception as click_error:
            details["click_error"] = str(click_error)
    try:
        details["value_after"] = str(control.iface_value.CurrentValue)
    except Exception:
        pass
    if not details["focused"]:
        raise RuntimeError(f"could not focus UIA control: {details}")
    return details

class EvidenceRecorder:
    def __init__(self, repo: Path, output_dir: Path) -> None:
        self.repo = repo
        self.output_dir = output_dir
        self.steps: list[dict[str, Any]] = []
        self.screenshots: list[dict[str, Any]] = []
        self.dialogs: list[dict[str, Any]] = []
        self.errors: list[str] = []
        self.metadata: dict[str, Any] = {}

    def step(
        self,
        step_id: str,
        description: str,
        *,
        passed: bool,
        details: dict[str, Any] | None = None,
        screenshot: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        row = {
            "id": step_id,
            "description": description,
            "status": "passed" if passed else "failed",
            "details": details or {},
        }
        if screenshot is not None:
            row["screenshot"] = screenshot
            self.screenshots.append(screenshot)
        self.steps.append(row)
        if not passed:
            self.errors.append(f"{step_id}: failed")
        return row

    def fail(self, error: str) -> None:
        self.errors.append(error)

    def shot(self, backend: Win32Backend, hwnd: int, name: str) -> dict[str, Any]:
        record = capture_window(backend, hwnd, self.output_dir / "screenshots" / f"{name}.png")
        record["id"] = name
        return record

    def build(self, status: str) -> dict[str, Any]:
        return {
            "schema_version": SCHEMA_VERSION,
            "kind": "mindmap-windows-keyboard-acceptance",
            "issue": ISSUE_ID,
            "status": status,
            "acceptance_validated": status == "passed" and not self.errors,
            "generated_at": utc_now(),
            **self.metadata,
            "steps": self.steps,
            "screenshots": self.screenshots,
            "native_file_dialogs": self.dialogs,
            "errors": list(dict.fromkeys(self.errors)),
        }


def write_evidence(path: Path, evidence: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + f".tmp-{uuid.uuid4().hex}")
    temporary.write_text(json.dumps(evidence, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    temporary.replace(path)


def run(args: argparse.Namespace) -> int:
    repo = args.repo_root.resolve()
    output_dir = args.output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    kite_exe = args.kite_exe.resolve()
    fixture = args.fixture.resolve()
    recorder = EvidenceRecorder(repo, output_dir)
    backend: Win32Backend | None = None
    process: subprocess.Popen[bytes] | None = None
    previous_foreground = 0

    recorder.metadata.update(
        {
            "repo_root": str(repo),
            "git": git_snapshot(repo),
            "platform": {
                "system": sys.platform,
                "python": sys.version,
                "machine": machine_snapshot(),
            },
            "kite": {
                "path": str(kite_exe),
                "sha256": sha256_file(kite_exe) if kite_exe.is_file() else None,
            },
            "fixture": {
                "path": portable_path(fixture, repo),
                "sha256": sha256_file(fixture) if fixture.is_file() else None,
            },
        }
    )

    try:
        if sys.platform != "win32":
            raise RuntimeError("this acceptance driver requires native Windows")
        if os.environ.get("GITHUB_ACTIONS") == "true" or os.environ.get("CI") == "true":
            raise RuntimeError("hosted CI cannot produce physical Windows keyboard evidence")
        if args.physical_attestation != PHYSICAL_ATTESTATION:
            raise RuntimeError("physical attestation text does not match exactly")
        if not kite_exe.is_file():
            raise FileNotFoundError(f"missing Kite executable: {kite_exe}")
        if not fixture.is_file():
            raise FileNotFoundError(f"missing fixture: {fixture}")
        machine = recorder.metadata["platform"]["machine"]
        markers = virtual_markers(machine)
        if markers:
            raise RuntimeError(f"machine looks virtual ({', '.join(markers)}); physical hardware is required")
        git = recorder.metadata["git"]
        if not git.get("clean"):
            raise RuntimeError("acceptance requires a clean worktree")
        if not re.fullmatch(r"[0-9a-f]{40}", str(git.get("commit") or "")):
            raise RuntimeError("could not resolve a full 40-character Git commit")

        backend = Win32Backend()
        previous_foreground = backend.foreground_hwnd()
        work_dir = output_dir / "work"
        work_dir.mkdir(parents=True, exist_ok=True)
        working_fixture = work_dir / f"keyboard-{uuid.uuid4().hex[:12]}.xmind"
        working_fixture.write_bytes(fixture.read_bytes())
        trace_path = output_dir / "mindmap-keyboard.trace.jsonl"
        if trace_path.exists():
            trace_path.unlink()
        recorder.metadata["working_fixture"] = {
            "path": str(working_fixture),
            "sha256": sha256_file(working_fixture),
        }
        recorder.metadata["trace"] = {
            "path": str(trace_path),
            "sha256": None,
        }

        env = os.environ.copy()
        env["KITE_MINDMAP_ACCEPTANCE"] = "editor"
        env["KITE_MINDMAP_ACCEPTANCE_PATH"] = str(working_fixture)
        env["KITE_MINDMAP_ACCEPTANCE_TRACE"] = str(trace_path)
        process = subprocess.Popen(
            [str(kite_exe)],
            cwd=str(repo),
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        window = backend.wait_for_kite(process.pid, working_fixture.name)
        time.sleep(1.0)
        cursor = TraceCursor(trace_path)
        geometry = backend.window_geometry(window.hwnd)
        recorder.metadata["window"] = geometry
        recorder.metadata["kite"]["pid"] = process.pid

        ready = cursor.wait_for(
            lambda event: trace_kind(event) == "canvas_focus"
            and event_primary_id(event) is not None,
            timeout=30.0,
            description="initial canvas focus trace",
        )
        backend.ensure_foreground(window.hwnd)
        # ensure_foreground maximizes the window, so refresh geometry before any
        # screen-space conversion or click.
        geometry = backend.window_geometry(window.hwnd)
        recorder.metadata["window"] = geometry
        initial_shot = recorder.shot(backend, window.hwnd, "01-initial-canvas")
        recorder.step(
            "initial_canvas_focus",
            "Editor reaches the real GPUI canvas focus path after load",
            passed=(
                ready.get("editing_id") is None
                and not initial_shot["validation_failures"]
            ),
            details={
                "primary_id": event_primary_id(ready),
                "topic_count": event_topic_count(ready),
                "foreground_hwnd": backend.foreground_hwnd(),
                "kite_hwnd": window.hwnd,
            },
            screenshot=initial_shot,
        )

        baseline_count = event_topic_count(ready) or 0
        # Re-establish GPUI canvas focus after the initial screenshot. The
        # no-click load path was already proven above; this keeps the following
        # keyboard chain stable when another desktop app steals OS focus.
        backend.click_client(
            window.hwnd,
            int(geometry["client_rect"][2] * 0.55),
            int(geometry["client_rect"][3] * 0.55),
        )
        cursor.wait_for(
            lambda event: trace_kind(event) == "canvas_focus",
            timeout=5.0,
            description="canvas focus before keyboard chain",
        )
        backend.post_key(window.hwnd, "tab")
        child = cursor.wait_for(
            lambda event: trace_kind(event) == "edit_committed"
            and edit_is(event, "AddChild"),
            timeout=10.0,
            description="Tab AddChild commit",
        )
        child_id = event_primary_id(child)
        backend.post_key(window.hwnd, "enter")
        sibling = cursor.wait_for(
            lambda event: trace_kind(event) == "edit_committed"
            and edit_is(event, "AddSibling"),
            timeout=10.0,
            description="Enter AddSibling commit",
        )
        sibling_id = event_primary_id(sibling)
        chain_ok = (
            child_id is not None
            and sibling_id is not None
            and child_id != sibling_id
            and (event_topic_count(child) or 0) >= baseline_count + 1
            and (event_topic_count(sibling) or 0) >= baseline_count + 2
        )
        backend.post_key(window.hwnd, "up")
        up = cursor.wait_for(
            lambda event: trace_kind(event) == "navigation"
            and event.get("details", {}).get("direction") == "up",
            timeout=5.0,
            description="Up sibling navigation",
        )
        backend.post_key(window.hwnd, "down")
        down = cursor.wait_for(
            lambda event: trace_kind(event) == "navigation"
            and event.get("details", {}).get("direction") == "down",
            timeout=5.0,
            description="Down sibling navigation",
        )
        backend.post_key(window.hwnd, "left")
        left = cursor.wait_for(
            lambda event: trace_kind(event) == "navigation"
            and event.get("details", {}).get("direction") == "left",
            timeout=5.0,
            description="Left parent navigation",
        )
        backend.post_key(window.hwnd, "right")
        right = cursor.wait_for(
            lambda event: trace_kind(event) == "navigation"
            and event.get("details", {}).get("direction") == "right",
            timeout=5.0,
            description="Right child navigation",
        )
        chain_ok = chain_ok and event_primary_id(up) == child_id
        chain_ok = chain_ok and event_primary_id(down) == sibling_id
        chain_ok = chain_ok and event_primary_id(left) is not None
        # Right must enter a child from the parent selection. The newly-added
        # child is not necessarily the fixture's first child, so only require
        # a real navigation event that leaves the parent selection.
        chain_ok = (
            chain_ok
            and event_primary_id(right) is not None
            and event_primary_id(right) != event_primary_id(left)
        )
        chain_shot = recorder.shot(backend, window.hwnd, "02-keyboard-chain")
        recorder.step(
            "keyboard_chain",
            "Tab -> Enter -> Up/Down/Left/Right -> F2 -> Alt+Up/Down routes through GPUI",
            passed=chain_ok and not chain_shot["validation_failures"],
            details={
                "child_id": child_id,
                "sibling_id": sibling_id,
                "up": up.get("details"),
                "down": down.get("details"),
                "left": left.get("details"),
                "right": right.get("details"),
            },
            screenshot=chain_shot,
        )

        backend.post_key(window.hwnd, "down")
        selected_for_reorder = cursor.wait_for(
            lambda event: trace_kind(event) == "navigation"
            and event.get("details", {}).get("direction") == "down",
            timeout=5.0,
            description="select sibling before Alt+Up",
        )
        selected_for_reorder_id = event_primary_id(selected_for_reorder)
        reorder_before = event_preorder(selected_for_reorder)
        backend.send_alt_key(window.hwnd, "up")
        move_up = cursor.wait_for(
            lambda event: trace_kind(event) == "edit_committed"
            and edit_is(event, "MoveUp"),
            timeout=8.0,
            description="Alt+Up reorder",
        )
        backend.send_alt_key(window.hwnd, "down")
        move_down = cursor.wait_for(
            lambda event: trace_kind(event) == "edit_committed"
            and edit_is(event, "MoveDown"),
            timeout=8.0,
            description="Alt+Down reorder",
        )
        reorder_ok = (
            selected_for_reorder_id is not None
            and event_primary_id(move_up) == selected_for_reorder_id
            and event_primary_id(move_down) == selected_for_reorder_id
            and event_preorder(move_up) != reorder_before
            and event_preorder(move_down) != event_preorder(move_up)
        )
        reorder_shot = recorder.shot(backend, window.hwnd, "03-alt-reorder")
        recorder.step(
            "alt_reorder",
            "Alt+Up and Alt+Down reorder the selected topic without losing selection",
            passed=reorder_ok and not reorder_shot["validation_failures"],
            details={
                "selected_id": sibling_id,
                "before": reorder_before,
                "after_up": event_preorder(move_up),
                "after_down": event_preorder(move_down),
            },
            screenshot=reorder_shot,
        )

        backend.ensure_foreground(window.hwnd)
        time.sleep(0.1)
        backend.post_key(window.hwnd, "f2")
        edit_begin = cursor.wait_for(
            lambda event: trace_kind(event) == "inline_edit_begin",
            timeout=8.0,
            description="F2 inline edit begin",
        )
        cursor.wait_for(
            lambda event: input_event_is(event, "inline", "focus"),
            timeout=8.0,
            description="F2 inline edit focus",
        )
        topic_count_before_inline = event_topic_count(edit_begin) or 0
        backend.send_text(window.hwnd, "KITE296")
        inline_change = cursor.wait_for(
            lambda event: input_event_is(event, "inline", "change")
            and "KITE296" in str(event.get("details", {}).get("value", "")),
            timeout=8.0,
            description="inline input text change",
        )
        backend.post_key(window.hwnd, "left")
        backend.post_key(window.hwnd, "right")
        time.sleep(0.25)
        inline_arrow_pending = cursor.pending()
        backend.post_key(window.hwnd, "enter")
        inline_commit = cursor.wait_for(
            lambda event: trace_kind(event) == "edit_committed"
            and edit_is(event, "Rename")
            and "KITE296" in str(event.get("details", {}).get("edit", "")),
            timeout=8.0,
            description="inline edit Enter commit",
        )
        inline_ok = (
            event_primary_id(edit_begin) == selected_for_reorder_id
            and event_topic_count(inline_commit) == topic_count_before_inline
            and not any(trace_kind(event) == "edit_committed" for event in inline_arrow_pending)
        )
        inline_shot = recorder.shot(backend, window.hwnd, "04-inline-edit")
        recorder.step(
            "inline_edit_isolation",
            "F2 inline input owns arrows and Enter commits without creating a sibling",
            passed=inline_ok and not inline_shot["validation_failures"],
            details={
                "editing_id": event_primary_id(edit_begin),
                "topic_count_before": topic_count_before_inline,
                "topic_count_after": event_topic_count(inline_commit),
                "change_value": inline_change.get("details", {}).get("value"),
                "arrow_events": [trace_kind(event) for event in inline_arrow_pending],
            },
            screenshot=inline_shot,
        )

        backend.send_ctrl_shortcut(window.hwnd, "f")
        search_focus = cursor.wait_for(
            lambda event: input_event_is(event, "search", "focus"),
            timeout=8.0,
            description="Ctrl+F search focus",
        )
        search_selection_before = event_primary_id(search_focus)
        backend.send_text(window.hwnd, "KITE296")
        search_change = cursor.wait_for(
            lambda event: input_event_is(event, "search", "change")
            and "KITE296" in str(event.get("details", {}).get("value", "")),
            timeout=8.0,
            description="search input change",
        )
        backend.post_key(window.hwnd, "down")
        backend.post_key(window.hwnd, "up")
        time.sleep(0.25)
        search_arrow_pending = cursor.pending()
        search_ok = (
            event_primary_id(search_change) == search_selection_before
            and not any(trace_kind(event) == "selection_changed" for event in search_arrow_pending)
        )
        search_shot = recorder.shot(backend, window.hwnd, "05-search-isolation")
        recorder.step(
            "search_input_isolation",
            "Search input receives text and arrows without mutating topic selection",
            passed=search_ok and not search_shot["validation_failures"],
            details={
                "selection_before": search_selection_before,
                "search_value": search_change.get("details", {}).get("value"),
                "arrow_events": [trace_kind(event) for event in search_arrow_pending],
            },
            screenshot=search_shot,
        )

        client_width = geometry["client_rect"][2]
        client_height = geometry["client_rect"][3]
        window_width = max(1, geometry["rect"][2] - geometry["rect"][0])
        physical_scale = initial_shot["width"] / window_width
        inspector_visible = event_inspector_visible(ready)
        if inspector_visible is None:
            raise RuntimeError("acceptance trace did not report Inspector visibility")
        if not inspector_visible:
            backend.send_ctrl_alt_shortcut(window.hwnd, "f")
            visibility = cursor.wait_for(
                lambda event: trace_kind(event) == "inspector_visibility"
                and event.get("details", {}).get("visible") is True,
                timeout=5.0,
                description="Inspector visible after Ctrl+Alt+F",
            )
            recorder.metadata["inspector_visibility"] = visibility
        time.sleep(0.2)
        recorder.shot(backend, window.hwnd, "06-inspector-open")

        # Restore canvas focus after the search input, then use the application's
        # real InsertNote shortcut. This avoids guessing the Inspector note
        # input's position from a whole-window PrintWindow bitmap.
        backend.click_client(
            window.hwnd,
            round(client_width * 0.55 * physical_scale),
            round(client_height * 0.55 * physical_scale),
        )
        cursor.wait_for(
            lambda event: trace_kind(event) == "canvas_focus",
            timeout=5.0,
            description="canvas focus before Inspector note shortcut",
        )
        backend.send_ctrl_shortcut(window.hwnd, "n", shift=True)
        note_focus = cursor.wait_for(
            lambda event: input_event_is(event, "note_plain", "focus"),
            timeout=5.0,
            description="Inspector note focus",
        )
        backend.send_text(window.hwnd, "9")
        note_change = cursor.wait_for(
            lambda event: input_event_is(event, "note_plain", "change")
            and "9" in str(event.get("details", {}).get("value", "")),
            timeout=5.0,
            description="Inspector note input change",
        )
        backend.post_key(window.hwnd, "left")
        backend.post_key(window.hwnd, "right")
        time.sleep(0.2)
        note_arrow_pending = cursor.pending()
        uia_after = uia_window_snapshot_best_effort(window.hwnd)
        note_ok = (
            "9" in str(note_change.get("details", {}).get("value", ""))
            and note_change.get("details", {}).get("input") == "note_plain"
            and not any(trace_kind(event) == "selection_changed" for event in note_arrow_pending)
        )
        note_shot = recorder.shot(backend, window.hwnd, "06-inspector-note")
        recorder.step(
            "inspector_input_isolation",
            "Inspector note input receives text/arrows without topic navigation",
            passed=note_ok and not note_shot["validation_failures"],
            details={
                "focus": note_focus,
                "uia_after": uia_after,
                "arrow_events": [trace_kind(event) for event in note_arrow_pending],
            },
            screenshot=note_shot,
        )

        client_width = geometry["client_rect"][2]
        client_height = geometry["client_rect"][3]
        backend.click_client(window.hwnd, int(client_width * 0.55), int(client_height * 0.78))
        cursor.wait_for(
            lambda event: trace_kind(event) == "canvas_focus",
            timeout=8.0,
            description="canvas focus restored after UIA input",
        )
        backend.post_key(window.hwnd, "f2")
        cursor.wait_for(
            lambda event: trace_kind(event) == "inline_edit_begin",
            timeout=8.0,
            description="IME inline edit begin",
        )
        cursor.wait_for(
            lambda event: input_event_is(event, "inline", "focus"),
            timeout=8.0,
            description="IME inline edit focus",
        )
        ime_marker = len(cursor.events)
        ime_details = backend.simulate_ime_commit(window.hwnd, IME_PROBE_TEXT)
        ime_result = cursor.wait_for(
            lambda event: input_event_is(event, "inline")
            and IME_PROBE_TEXT in str(event.get("details", {}).get("value", "")),
            timeout=8.0,
            description="physical Pinyin IME result inline event",
        )
        backend.post_key(window.hwnd, "enter")
        ime_commit = cursor.wait_for(
            lambda event: trace_kind(event) == "edit_committed"
            and edit_is(event, "Rename")
            and IME_PROBE_TEXT in str(event.get("details", {}).get("edit", "")),
            timeout=8.0,
            description="Chinese IME title commit",
        )
        ime_shot = recorder.shot(backend, window.hwnd, "07-chinese-ime")
        recorder.step(
            "chinese_ime",
            "Physical Microsoft Pinyin input reaches the GPUI inline editor and commits Chinese text",
            passed=bool(ime_result) and bool(ime_commit) and not ime_shot["validation_failures"],
            details={
                "input_method": ime_details,
                "result_event": ime_result.get("details"),
                "committed_event": ime_commit.get("details"),
                "marker": ime_marker,
            },
            screenshot=ime_shot,
        )

        for step_id, key, shift, expected_dialog in (
            ("file_open_dialog", "o", False, "open"),
            ("file_new_dialog", "n", False, "new"),
            ("file_save_as_dialog", "s", True, "save_as"),
        ):
            existing = {row.hwnd for row in backend.enumerate_windows()}
            backend.send_ctrl_shortcut(window.hwnd, key, shift=shift)
            request = cursor.wait_for(
                lambda event, expected=expected_dialog: dialog_is(event, expected),
                timeout=8.0,
                description=f"{step_id} trace",
            )
            dialog = backend.wait_for_dialog(existing, timeout=10.0)
            uia = uia_window_snapshot_best_effort(dialog.hwnd)
            details = {
                "request": request.get("details"),
                "window": {
                    "hwnd": dialog.hwnd,
                    "title": dialog.title,
                    "class": dialog.class_name,
                    "rect": list(dialog.rect),
                },
                "uia": uia,
            }
            recorder.dialogs.append(details)
            backend.close_dialog(dialog.hwnd)
            backend.ensure_foreground(window.hwnd)
            focus_restored = backend.foreground_hwnd() == window.hwnd
            details["focus_restored_to_kite"] = focus_restored
            recorder.step(
                step_id,
                f"Ctrl+{'Shift+' if shift else ''}{key.upper()} opens the native {expected_dialog} dialog",
                passed=dialog.class_name == "#32770" and focus_restored,
                details=details,
            )

        final_shot = recorder.shot(backend, window.hwnd, "08-final")
        recorder.step(
            "final_capture",
            "Final native window capture is non-blank and bound to the live HWND",
            passed=not final_shot["validation_failures"],
            details={"foreground_hwnd": backend.foreground_hwnd(), "kite_hwnd": window.hwnd},
            screenshot=final_shot,
        )
        recorder.metadata["trace"]["sha256"] = sha256_file(trace_path)
        recorder.metadata["trace"]["event_count"] = len(cursor.events)
        status = (
            "passed"
            if not recorder.errors
            and all(step["status"] == "passed" for step in recorder.steps)
            else "failed"
        )
    except Exception as error:
        recorder.fail(str(error))
        status = "failed"
    finally:
        if process is not None and backend is not None:
            backend.stop_process(process)
        if backend is not None and previous_foreground:
            backend.restore_foreground(previous_foreground)

    evidence_path = output_dir / "mindmap-windows-keyboard.json"
    evidence = recorder.build(status)
    write_evidence(evidence_path, evidence)
    print(evidence_path)
    if status != "passed":
        for error in evidence["errors"]:
            print(f"keyboard acceptance failed: {error}", file=sys.stderr)
        return 1
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    repo_default = Path(__file__).resolve().parents[2]
    parser.add_argument("--repo-root", type=Path, default=repo_default)
    parser.add_argument(
        "--kite-exe",
        type=Path,
        default=repo_default / "target/debug/kite-explorer.exe",
    )
    parser.add_argument("--fixture", type=Path, default=repo_default / DEFAULT_FIXTURE)
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=repo_default / "target/mindmap-acceptance/windows-keyboard",
    )
    parser.add_argument("--physical-attestation", default="")
    args = parser.parse_args()
    return run(args)


if __name__ == "__main__":
    sys.exit(main())
