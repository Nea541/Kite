#!/usr/bin/env python3
from __future__ import annotations

import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts/acceptance/mindmap_windows_keyboard.py"
SPEC = importlib.util.spec_from_file_location("mindmap_windows_keyboard", MODULE_PATH)
assert SPEC and SPEC.loader
KEYBOARD = importlib.util.module_from_spec(SPEC)
sys.modules["mindmap_windows_keyboard"] = KEYBOARD
SPEC.loader.exec_module(KEYBOARD)


class TraceCursorTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory(dir=ROOT)
        self.path = Path(self.temp.name) / "trace.jsonl"

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_wait_for_consumes_events_in_order(self) -> None:
        self.path.write_text(
            "\n".join(
                json.dumps(event)
                for event in [
                    {"kind": "canvas_focus", "primary_id": "root", "topic_count": 20},
                    {"kind": "navigation", "primary_id": "child", "details": {"direction": "right"}},
                ]
            )
            + "\n",
            encoding="utf-8",
        )
        cursor = KEYBOARD.TraceCursor(self.path)
        first = cursor.wait_for(lambda event: event["kind"] == "canvas_focus")
        second = cursor.wait_for(lambda event: event["kind"] == "navigation")
        self.assertEqual(KEYBOARD.event_primary_id(first), "root")
        self.assertEqual(KEYBOARD.event_primary_id(second), "child")

    def test_partial_trailing_line_is_not_parsed_until_complete(self) -> None:
        first = json.dumps({"kind": "canvas_focus", "primary_id": "root"})
        second = json.dumps({"kind": "input_event", "details": {"input": "inline"}})
        self.path.write_text(first + "\n" + second[:20], encoding="utf-8")
        cursor = KEYBOARD.TraceCursor(self.path)
        self.assertEqual(cursor.wait_for(lambda event: event["kind"] == "canvas_focus")["primary_id"], "root")
        with self.path.open("a", encoding="utf-8") as handle:
            handle.write(second[20:] + "\n")
        event = cursor.wait_for(lambda event: event["kind"] == "input_event")
        self.assertEqual(event["details"]["input"], "inline")

    def test_malformed_complete_line_fails_closed(self) -> None:
        self.path.write_text("{not-json}\n", encoding="utf-8")
        cursor = KEYBOARD.TraceCursor(self.path)
        with self.assertRaisesRegex(RuntimeError, "invalid acceptance trace line"):
            cursor.pending()


class EvidenceRuleTests(unittest.TestCase):
    def test_edit_and_input_predicates_require_exact_route(self) -> None:
        self.assertTrue(
            KEYBOARD.edit_is(
                {"kind": "edit_committed", "details": {"edit": "AddChild { title: \"x\" }"}},
                "AddChild",
            )
        )
        self.assertFalse(
            KEYBOARD.edit_is(
                {"kind": "edit_committed", "details": {"edit": "AddSibling { title: \"x\" }"}},
                "AddChild",
            )
        )
        self.assertTrue(
            KEYBOARD.input_event_is(
                {"kind": "input_event", "details": {"input": "date", "event": "change"}},
                "date",
                "change",
            )
        )

    def test_alt_reorder_uses_one_physical_input_queue(self) -> None:
        backend = object.__new__(KEYBOARD.Win32Backend)
        calls: list[tuple[str, tuple[object, ...]]] = []
        backend.ensure_foreground = lambda hwnd: calls.append(("foreground", (hwnd,)))
        backend._key_event = lambda vk, flags=0: calls.append(("key", (vk, flags)))

        with mock.patch.object(KEYBOARD.time, "sleep") as sleep:
            backend.send_alt_key(123, "up")

        self.assertEqual(
            calls,
            [
                ("foreground", (123,)),
                ("key", (0x12, 0)),
                ("key", (0x26, 0)),
                ("key", (0x26, 0x0002)),
                ("key", (0x12, 0x0002)),
            ],
        )
        self.assertEqual(sleep.call_count, 3)

    def test_modified_shortcuts_use_one_physical_input_queue(self) -> None:
        backend = object.__new__(KEYBOARD.Win32Backend)
        calls: list[tuple[str, tuple[object, ...]]] = []
        backend.ensure_foreground = lambda hwnd: calls.append(("foreground", (hwnd,)))
        backend._key_event = lambda vk, flags=0: calls.append(("key", (vk, flags)))

        with mock.patch.object(KEYBOARD.time, "sleep") as sleep:
            backend.send_ctrl_shortcut(123, "n", shift=True)
            backend.send_ctrl_alt_shortcut(123, "f")

        self.assertEqual(
            calls,
            [
                ("foreground", (123,)),
                ("key", (0x11, 0)),
                ("key", (0x10, 0)),
                ("key", (0x4E, 0)),
                ("key", (0x4E, 0x0002)),
                ("key", (0x10, 0x0002)),
                ("key", (0x11, 0x0002)),
                ("foreground", (123,)),
                ("key", (0x11, 0)),
                ("key", (0x12, 0)),
                ("key", (0x46, 0)),
                ("key", (0x46, 0x0002)),
                ("key", (0x12, 0x0002)),
                ("key", (0x11, 0x0002)),
            ],
        )
        self.assertEqual(sleep.call_count, 6)

    def test_ime_probe_uses_physical_pinyin_and_candidate_commits(self) -> None:
        backend = object.__new__(KEYBOARD.Win32Backend)
        calls: list[tuple[str, tuple[object, ...]]] = []
        backend.ensure_foreground = lambda hwnd: calls.append(("foreground", (hwnd,)))
        backend._key_event = lambda vk, flags=0: calls.append(("key", (vk, flags)))

        with mock.patch.object(KEYBOARD.time, "sleep"):
            details = backend.simulate_ime_commit(123, KEYBOARD.IME_PROBE_TEXT)

        down = [args[0] for kind, args in calls if kind == "key" and args[1] == 0]
        self.assertEqual(calls[0], ("foreground", (123,)))
        self.assertEqual([chr(vk).lower() for vk in down if 0x41 <= vk <= 0x5A], list("nihao"))
        self.assertEqual(down.count(0x31), 2)
        self.assertEqual(details["method"], "physical-keyboard-microsoft-pinyin")

    def test_uia_failure_is_best_effort_evidence(self) -> None:
        with mock.patch.object(KEYBOARD, "uia_window_snapshot", side_effect=RuntimeError("uia unavailable")):
            snapshot = KEYBOARD.uia_window_snapshot_best_effort(123)
        self.assertFalse(snapshot["connected"])
        self.assertIn("uia unavailable", snapshot["error"])

    def test_close_dialog_uses_idcancel_native_message(self) -> None:
        backend = object.__new__(KEYBOARD.Win32Backend)
        backend.win32gui = mock.Mock()
        backend.win32gui.IsWindow.side_effect = [True, False]

        with mock.patch.object(KEYBOARD.time, "sleep"):
            backend.close_dialog(123)

        backend.win32gui.SendMessage.assert_called_once_with(123, 0x0111, 2, 0)
        backend.win32gui.PostMessage.assert_not_called()

    def test_inspector_visibility_requires_an_explicit_boolean(self) -> None:
        self.assertTrue(KEYBOARD.event_inspector_visible({"inspector_visible": True}))
        self.assertFalse(KEYBOARD.event_inspector_visible({"inspector_visible": False}))
        self.assertIsNone(KEYBOARD.event_inspector_visible({}))
        self.assertIsNone(KEYBOARD.event_inspector_visible({"inspector_visible": "true"}))

    def test_dialog_predicate_distinguishes_open_new_and_save_as(self) -> None:
        self.assertTrue(
            KEYBOARD.dialog_is(
                {"kind": "dialog_requested", "details": {"dialog": "open"}}, "open"
            )
        )
        self.assertFalse(
            KEYBOARD.dialog_is(
                {"kind": "dialog_requested", "details": {"dialog": "new"}}, "save_as"
            )
        )

    def test_virtual_machine_markers_are_rejected(self) -> None:
        self.assertIn(
            "vmware",
            KEYBOARD.virtual_markers({"Manufacturer": "VMware, Inc.", "Model": "VMware20,1"}),
        )
        self.assertEqual(
            KEYBOARD.virtual_markers({"Manufacturer": "Dell Inc.", "Model": "XPS 8960"}),
            [],
        )

    def test_blank_screenshot_fails_nonblank_contract(self) -> None:
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            path = Path(directory) / "blank.png"
            Image.new("RGB", (900, 600), (246, 246, 246)).save(path)
            validation = KEYBOARD.validate_png(path)
            self.assertTrue(validation["failures"])
        self.assertIn("luminance", " ".join(validation["failures"]))

    def test_rich_screenshot_contract_passes_geometry_and_nonblank_checks(self) -> None:
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            path = Path(directory) / "rich.png"
            image = Image.new("RGB", (1000, 700), (246, 246, 246))
            draw = ImageDraw.Draw(image)
            for index in range(20):
                x = 20 + (index % 5) * 170
                y = 30 + (index // 5) * 140
                draw.rectangle((x, y, x + 130, y + 90), fill=(index * 31 % 220, 80, 150), outline=(10, 10, 10))
                draw.text((x + 10, y + 25), f"topic {index}", fill=(5, 5, 5))
            image.save(path)
            validation = KEYBOARD.validate_png(path)
            self.assertEqual(validation["failures"], [])

    def test_evidence_is_not_accepted_when_any_step_fails(self) -> None:
        recorder = KEYBOARD.EvidenceRecorder(ROOT, ROOT / "target" / "unused")
        recorder.step("pass", "ok", passed=True)
        recorder.step("fail", "bad", passed=False)
        evidence = recorder.build("failed")
        self.assertFalse(evidence["acceptance_validated"])
        self.assertIn("fail: failed", evidence["errors"])

    def test_git_snapshot_requires_full_commit_format_at_runtime(self) -> None:
        # The driver checks this constraint explicitly; the pure snapshot helper
        # must preserve the exact value returned by git rather than shortening it.
        with mock.patch.object(KEYBOARD, "command_output") as output:
            output.side_effect = ["a" * 40, "fix/example", ""]
            snapshot = KEYBOARD.git_snapshot(ROOT)
        self.assertEqual(snapshot["commit"], "a" * 40)
        self.assertTrue(snapshot["clean"])


if __name__ == "__main__":
    unittest.main()
