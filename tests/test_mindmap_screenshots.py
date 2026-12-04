#!/usr/bin/env python3
from __future__ import annotations

import hashlib
from dataclasses import replace
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import types
import unittest
import zipfile
from unittest import mock
from pathlib import Path

from PIL import Image, ImageDraw

REPO_ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = REPO_ROOT / "scripts/acceptance/mindmap_screenshots.py"
SPEC = importlib.util.spec_from_file_location("mindmap_screenshots", MODULE_PATH)
assert SPEC and SPEC.loader
SHOTS = importlib.util.module_from_spec(SPEC)
sys.modules["mindmap_screenshots"] = SHOTS
SPEC.loader.exec_module(SHOTS)

GATE_PATH = REPO_ROOT / "scripts/acceptance/mindmap_release_gate.py"
GATE_SPEC = importlib.util.spec_from_file_location("mindmap_release_gate_contract", GATE_PATH)
assert GATE_SPEC and GATE_SPEC.loader
GATE = importlib.util.module_from_spec(GATE_SPEC)
sys.modules["mindmap_release_gate_contract"] = GATE
GATE_SPEC.loader.exec_module(GATE)


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def make_rich_png(path: Path, *, palette: int = 0) -> None:
    image = Image.new("RGB", (1000, 700), (246, 246, 246))
    draw = ImageDraw.Draw(image)
    for index in range(12):
        x = 320 + (index % 4) * 155
        y = 120 + (index // 4) * 150
        draw.rectangle(
            (x, y, x + 125, y + 95),
            fill=((index * 31 + palette) % 230, (index * 47) % 230, 150),
            outline=(20, 20, 20),
            width=3,
        )
        draw.text((x + 12, y + 20), f"node {index} title", fill=(10, 10, 10))
        draw.line((x, y + 50, x + 100, y + 70), fill=(0, 80, 180), width=4)
    path.parent.mkdir(parents=True, exist_ok=True)
    image.save(path)


def make_blank_png(path: Path) -> None:
    Image.new("RGB", (1000, 700), (246, 246, 246)).save(path)


def make_weak_png(path: Path) -> None:
    image = Image.new("RGB", (1000, 700), (246, 246, 246))
    draw = ImageDraw.Draw(image)
    draw.line((500, 350, 540, 350), fill=(220, 220, 220), width=1)
    image.save(path)


def fake_ocr(text: str) -> dict:
    return {
        "status": "passed",
        "passed": True,
        "engine": "fake-ocr 1.0",
        "language": "eng",
        "error": None,
        "text_sha256": hashlib.sha256(text.encode("utf-8")).hexdigest(),
        "matched_terms": [],
        "missing_terms": [],
        "_text": text,
    }


class ScreenshotEvidenceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory(dir=REPO_ROOT)
        self.root = Path(self.temp.name)
        self.artifacts = self.root / "artifacts"
        self.artifacts.mkdir()
        self.fixture = self.root / "fixture.txt"
        self.fixture.write_text("fixture", encoding="utf-8")
        self.installer = self.root / "Xmind-for-Windows-x64bit-27.01.05089-202611160719.exe"
        self.installer.write_bytes(b"xmind installer")
        self.installer_hash = sha(self.installer)
        self.expectation = SHOTS.CaptureExpectation(
            id="test-capture",
            role="kite-ui",
            mode="preview",
            fixture=self.fixture,
            window_title_terms=("Mindmap",),
            input_name_in_title=True,
            xmind_input_stem_in_title=False,
            expected_titles=("Fixture Title",),
            issue_markers=("Issue Marker",),
            minimum_width=800,
            minimum_height=500,
            required_for_acceptance=True,
        )

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_diagnostic_bounds_do_not_weaken_acceptance_bounds(self) -> None:
        diagnostic = SHOTS.effective_capture_expectation(
            replace(self.expectation, minimum_width=1200, minimum_height=700),
            "diagnostic",
        )
        acceptance = SHOTS.effective_capture_expectation(
            replace(self.expectation, minimum_width=1200, minimum_height=700),
            "acceptance",
        )
        self.assertEqual(
            (diagnostic.minimum_width, diagnostic.minimum_height), (900, 600)
        )
        self.assertEqual(
            (acceptance.minimum_width, acceptance.minimum_height), (1200, 700)
        )

    def test_capture_validation_error_includes_actionable_details(self) -> None:
        message = str(
            SHOTS.CaptureValidationError(
                "capture did not reach the expected evidence state",
                {
                    "structure": {"failures": ["dimensions below minimum"]},
                    "pixels": {"failures": ["blank capture"]},
                    "evidence": {"failures": ["title mismatch"]},
                    "ocr": {"status": "unavailable", "missing_terms": ["Marker"]},
                },
            )
        )
        self.assertIn("dimensions below minimum", message)
        self.assertIn("blank capture", message)
        self.assertIn("title mismatch", message)
        self.assertIn("\"ocr_status\": \"unavailable\"", message)

    def test_window_wait_timeout_reports_mode_lifecycle_and_title(self) -> None:
        message = SHOTS.describe_window_wait_failure(
            "preview",
            self.fixture,
            None,
            [
                SHOTS.WindowInfo(
                    hwnd=7,
                    pid=123,
                    title="Kite",
                    class_name="Zed::Window",
                    rect=(0, 0, 100, 100),
                )
            ],
        )
        self.assertIn("mode='preview'", message)
        self.assertIn("input='fixture.txt'", message)
        self.assertIn("process=running", message)
        self.assertIn("title='Kite'", message)

    def validation_for(
        self,
        path: Path,
        *,
        title: str = "Mindmap - fixture.txt",
        ocr_text: str = "Fixture Title\nIssue Marker",
        live: bool = True,
    ) -> dict:
        validation = SHOTS.validate_capture_artifact(
            path,
            self.expectation,
            actual_window_title=title,
            window_class="TestWindow",
            dpi=144,
            source_fixture_path=self.fixture,
            source_fixture_sha256=sha(self.fixture),
            ocr_observation=fake_ocr(ocr_text),
            require_ocr=True,
            live_process=live,
            title_required_fragment="fixture.txt",
        )
        return SHOTS.attach_ocr_sidecar(
            validation, path.parent, path.stem
        )

    def record(self, path: Path, capture_id: str = "test-capture") -> dict:
        validation = self.validation_for(path)
        with Image.open(path) as image:
            width, height = image.size
        return {
            "id": capture_id,
            "mode": "preview",
            "role": "kite-ui",
            "platform": "Windows",
            "artifact_role": None,
            "capture_class": "physical",
            "validation_class": "acceptance",
            "path": f"{capture_id}.png",
            "input": "fixture.txt",
            "source_fixture_sha256": sha(self.fixture),
            "fixture_sha256": sha(self.expectation.fixture),
            "sha256": sha(path),
            "width": width,
            "height": height,
            "validation": validation,
        }

    def manifest(
        self,
        captures: list[dict],
        expectations: list[SHOTS.CaptureExpectation] | None = None,
    ) -> dict:
        expectations = expectations or [self.expectation]
        self.xmind_hash = hashlib.sha256(b"xmind executable").hexdigest()
        return {
            "schema_version": 2,
            "capture_class": "physical",
            "validation_class": "acceptance",
            "git": {
                "commit": "a" * 40,
                "branch": "test",
                "working_tree_dirty": False,
                "dirty_paths": [],
            },
            "cargo": {
                "features": ["windows-ui", "mindmap-acceptance"],
                "binary": {"sha256": "b" * 64},
            },
            "environment": {"system_dpi": 144, "system_scale": 1.5},
            "xmind": {
                "sha256": self.xmind_hash,
                "installer": {
                    "filename": self.installer.name,
                    "sha256": self.installer_hash,
                    "version": "27.1.5089.202611160719",
                    "normalized_version": "27.01.05089",
                    "build": "202611160719",
                    "required_sha256": SHOTS.REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256,
                    "sha256_matches_required": True,
                    "version_matches_required": True,
                    "build_matches_required": True,
                    "matches_required": True,
                },
                "declared_version": "27.01.05089",
                "declared_build": "202611160719",
                "detected_version": "27.1.5089.202611160719",
                "detected_normalized_version": "27.01.05089",
                "detected_build": "202611160719",
                "version": "27.1.5089.202611160719",
                "normalized_version": "27.01.05089",
                "build": "202611160719",
                "required_version": SHOTS.REQUIRED_XMIND_VERSION,
                "required_build": SHOTS.REQUIRED_XMIND_WINDOWS_BUILD,
                "detected_version_matches_required": True,
                "detected_build_matches_required": True,
                "version_matches_required": True,
                "declaration_matches_detection": True,
                "installer_pin_status": "pinned",
                "overlay_attestation": SHOTS.XMIND_OVERLAY_ATTESTATION,
                "quick_start_overlay_dismissed": True,
                "capture_session_restored": True,
                "version_source": "detected",
            },
            "fixtures": [
                {
                    "capture_id": expectation.id,
                    "path": SHOTS.portable_path(expectation.fixture, self.root),
                    "sha256": sha(expectation.fixture),
                }
                for expectation in expectations
            ],
            "physical_attestation": SHOTS.PHYSICAL_ATTESTATION,
            "skips": [],
            "captures": captures,
            "limitations": [],
        }

    def evaluate(
        self,
        manifest: dict,
        *,
        require_acceptance: bool = True,
        extra_expectations: list[SHOTS.CaptureExpectation] | None = None,
        pin_self: bool = True,
    ) -> dict:
        expectations = [self.expectation, *(extra_expectations or [])]
        pin = self.installer_hash if pin_self else None
        with mock.patch.object(
            SHOTS, "REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256", pin
        ):
            return SHOTS.evaluate_manifest(
                manifest,
                self.artifacts,
                {row.id: row for row in expectations},
                repo_root=self.root,
                require_acceptance=require_acceptance,
            )

    def test_blank_and_weak_screenshots_fail(self) -> None:
        blank = self.artifacts / "blank.png"
        weak = self.artifacts / "weak.png"
        rich = self.artifacts / "rich.png"
        make_blank_png(blank)
        make_weak_png(weak)
        make_rich_png(rich)
        self.assertFalse(SHOTS.analyze_pixels(blank)["passed"])
        self.assertFalse(SHOTS.analyze_pixels(weak)["passed"])
        self.assertTrue(SHOTS.analyze_pixels(rich)["passed"])

    def test_command_output_uses_locale_independent_utf8_decoding(self) -> None:
        completed = mock.Mock(returncode=0, stdout="Kite 中文", stderr="")
        with mock.patch.object(SHOTS.subprocess, "run", return_value=completed) as run:
            self.assertEqual(SHOTS.command_output(["tool"]), "Kite 中文")
        self.assertEqual(run.call_args.kwargs["encoding"], "utf-8")
        self.assertEqual(run.call_args.kwargs["errors"], "replace")

    def test_run_ocr_uses_locale_independent_utf8_decoding(self) -> None:
        source = self.artifacts / "ocr-source.png"
        make_rich_png(source)
        completed = mock.Mock(
            returncode=0,
            stdout="markdown-normal.md\nImport Corpus\nUnsupportedElement\n",
            stderr="",
        )
        with mock.patch.object(
            SHOTS, "resolve_ocr_command", return_value="tesseract"
        ), mock.patch.object(
            SHOTS, "tesseract_version", return_value="5.4.0"
        ), mock.patch.object(
            SHOTS.subprocess, "run", return_value=completed
        ) as run:
            observation = SHOTS.run_ocr(source, "tesseract", "eng")
        self.assertEqual(observation["status"], "passed")
        self.assertIn("Import Corpus", observation["_text"])
        self.assertTrue(run.call_args_list)
        self.assertTrue(
            any(
                call.args[0][call.args[0].index("--psm") + 1] == "6"
                for call in run.call_args_list
            )
        )
        for call in run.call_args_list:
            self.assertEqual(call.kwargs["encoding"], "utf-8")
            self.assertEqual(call.kwargs["errors"], "replace")

    def test_xmind_view_preparation_centers_and_zooms_out(self) -> None:
        events: list[tuple[int, int, int]] = []
        fake_user32 = types.SimpleNamespace(
            ShowWindow=lambda hwnd, command: None,
            SetForegroundWindow=lambda hwnd: 1,
            GetForegroundWindow=lambda: 42,
            keybd_event=lambda vk, scan, flags, extra: events.append((vk, flags, extra)),
        )
        with mock.patch.object(
            SHOTS, "bring_window_to_foreground"
        ), mock.patch.object(
            SHOTS.ctypes,
            "windll",
            types.SimpleNamespace(user32=fake_user32),
        ), mock.patch.object(SHOTS.time, "sleep"):
            result = SHOTS.prepare_xmind_view_for_capture(42)
        self.assertEqual(result, "center-root-zoom-out-2")
        self.assertEqual(
            [event[0] for event in events],
            [
                0x11,
                0x52,
                0x52,
                0x11,
                0x11,
                0xBD,
                0xBD,
                0x11,
                0x11,
                0xBD,
                0xBD,
                0x11,
            ],
        )

    def test_ocr_term_matching_accepts_deterministic_near_spellings(self) -> None:
        expected = "Structure & Marker Target"
        for observed in (
            "Structure Se Marker targ.",
            "Structure & MarkerTarg=",
        ):
            with self.subTest(observed=observed):
                result = SHOTS.match_terms(observed, (expected,))
                self.assertTrue(result["passed"])
                self.assertEqual(result["matched_terms"], [expected])
                self.assertEqual(result["fuzzy_matched_terms"], [expected])

    def test_ocr_term_matching_does_not_fuzzy_match_short_or_unrelated_text(self) -> None:
        short = SHOTS.match_terms("targ", ("Target",))
        unrelated = SHOTS.match_terms("Structure Marker Unrelated", (
            "Structure & Marker Target",
        ))
        self.assertFalse(short["passed"])
        self.assertFalse(unrelated["passed"])

    def test_rich_capture_with_ocr_and_title_is_acceptance_valid(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        report = self.evaluate(manifest)
        self.assertTrue(report["accepted"], report["failures"])
        self.assertTrue(manifest["captures"][0]["validation"]["ocr"]["passed"])

    def test_missing_ocr_blocks_acceptance(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        validation = SHOTS.validate_capture_artifact(
            path,
            self.expectation,
            actual_window_title="Mindmap - fixture.txt",
            window_class="TestWindow",
            dpi=96,
            source_fixture_path=self.fixture,
            source_fixture_sha256=sha(self.fixture),
            ocr_observation={
                "status": "unavailable",
                "passed": False,
                "engine": None,
                "error": "not installed",
                "matched_terms": [],
                "missing_terms": [],
                "_text": "",
            },
            require_ocr=True,
            live_process=True,
            title_required_fragment="fixture.txt",
        )
        self.assertTrue(validation["passed"])
        self.assertFalse(validation["acceptance_passed"])

    def test_wrong_ocr_marker_blocks_acceptance(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        validation = SHOTS.validate_capture_artifact(
            path,
            self.expectation,
            actual_window_title="Mindmap - fixture.txt",
            window_class="TestWindow",
            dpi=96,
            source_fixture_path=self.fixture,
            source_fixture_sha256=sha(self.fixture),
            ocr_observation=fake_ocr("Fixture Title but no required marker"),
            require_ocr=True,
            live_process=True,
            title_required_fragment="fixture.txt",
        )
        self.assertFalse(validation["acceptance_passed"])
        self.assertIn("Issue Marker", validation["ocr"]["missing_terms"])

    def test_duplicate_screenshot_hashes_fail(self) -> None:
        first = self.artifacts / "test-capture.png"
        second = self.artifacts / "second-capture.png"
        make_rich_png(first)
        second.write_bytes(first.read_bytes())
        second_expectation = replace(self.expectation, id="second-capture")
        records = [
            self.record(first),
            self.record(second, "second-capture"),
        ]
        manifest = self.manifest(
            records, expectations=[self.expectation, second_expectation]
        )
        report = self.evaluate(
            manifest, extra_expectations=[second_expectation]
        )
        self.assertFalse(report["accepted"])
        self.assertTrue(any("screenshot reused" in value for value in report["failures"]))

    def test_manifest_hash_tampering_fails(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["captures"][0]["sha256"] = "0" * 64
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("sha256 mismatch" in value for value in report["failures"]))

    def test_ocr_sidecar_tampering_fails(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        sidecar = self.artifacts / manifest["captures"][0]["validation"]["ocr"]["text_path"]
        sidecar.write_text("tampered", encoding="utf-8")
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("OCR evidence hash mismatch" in value for value in report["failures"]))

    def test_skipped_step_cannot_be_accepted(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["skips"] = ["xmind"]
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("were skipped" in value for value in report["failures"]))

    def test_xmind_version_mismatch_cannot_be_accepted(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["xmind"]["detected_version"] = "27.1.5088.202611110744"
        manifest["xmind"]["detected_normalized_version"] = "27.01.05088"
        manifest["xmind"]["detected_build"] = "202611110744"
        manifest["xmind"]["version"] = "27.1.5088.202611110744"
        manifest["xmind"]["build"] = "202611110744"
        manifest["xmind"]["detected_version_matches_required"] = False
        manifest["xmind"]["detected_build_matches_required"] = False
        manifest["xmind"]["version_matches_required"] = False
        manifest["xmind"]["declaration_matches_detection"] = False
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("27.01.05089" in value for value in report["failures"]))

    def test_manifest_threshold_tampering_is_ignored(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        record = manifest["captures"][0]
        record["validation"]["pixels"]["thresholds"] = {
            "minimum_foreground_ratio": 1.0,
            "minimum_edge_ratio": 1.0,
            "minimum_luminance_stddev": 1000.0,
            "minimum_quantized_colors": 100000,
        }
        record["validation"]["pixels"]["passed"] = False
        record["validation"]["acceptance_passed"] = False
        report = self.evaluate(manifest)
        self.assertTrue(report["accepted"], report["failures"])

    def test_weak_image_cannot_self_report_acceptance(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_weak_png(path)
        manifest = self.manifest([self.record(path)])
        record = manifest["captures"][0]
        record["validation"]["pixels"]["passed"] = True
        record["validation"]["acceptance_passed"] = True
        record["validation"]["pixels"]["thresholds"] = {
            "minimum_foreground_ratio": 0.0,
            "minimum_edge_ratio": 0.0,
            "minimum_luminance_stddev": 0.0,
            "minimum_quantized_colors": 0,
        }
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("pixels:" in value for value in report["failures"]))

    def test_empty_self_reported_ocr_terms_are_ignored(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        record = manifest["captures"][0]
        ocr = record["validation"]["ocr"]
        sidecar = self.artifacts / ocr["text_path"]
        sidecar.write_text("unrelated text", encoding="utf-8")
        ocr["required_terms"] = []
        ocr["matched_terms"] = []
        ocr["missing_terms"] = []
        ocr["text_sha256"] = sha(sidecar)
        ocr["passed"] = True
        record["validation"]["acceptance_passed"] = True
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("OCR evidence lacks" in value for value in report["failures"]))

    def test_absolute_capture_path_is_rejected(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["captures"][0]["path"] = str(path.resolve())
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("absolute path" in value for value in report["failures"]))

    def test_parent_relative_capture_path_is_rejected(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["captures"][0]["path"] = "../escaped.png"
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("must not contain '..'" in value for value in report["failures"]))

    def test_absolute_ocr_text_path_is_rejected(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        ocr = manifest["captures"][0]["validation"]["ocr"]
        ocr["text_path"] = str((self.artifacts / ocr["text_path"]).resolve())
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("absolute path" in value for value in report["failures"]))

    def test_parent_relative_ocr_text_path_is_rejected(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["captures"][0]["validation"]["ocr"]["text_path"] = (
            "../ocr/test-capture.txt"
        )
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("must not contain '..'" in value for value in report["failures"]))

    def test_dirty_tree_cannot_be_accepted(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["git"]["working_tree_dirty"] = True
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(
            any("working_tree_dirty=false" in value for value in report["failures"])
        )

    def test_missing_detected_xmind_version_cannot_be_accepted(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["xmind"]["detected_version"] = None
        manifest["xmind"]["detected_normalized_version"] = None
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(
            any("detected XMind version" in value for value in report["failures"])
        )

    def test_wrong_detected_xmind_build_cannot_be_accepted(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["xmind"]["detected_build"] = "202611110744"
        manifest["xmind"]["detected_build_matches_required"] = False
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(
            any("detected XMind build" in value for value in report["failures"])
        )

    def test_unknown_capture_id_is_rejected(self) -> None:
        path = self.artifacts / "unknown-capture.png"
        make_rich_png(path)
        record = self.record(path, "unknown-capture")
        manifest = self.manifest([record])
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("unknown capture id" in value for value in report["failures"]))

    def test_record_cannot_override_expectation_fields(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        record = manifest["captures"][0]
        record["role"] = "xmind-readback"
        record["mode"] = "editor"
        record["artifact_role"] = "kite-capability-output"
        record["fixture_sha256"] = "0" * 64
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        joined = "\n".join(report["failures"])
        self.assertIn("role must be", joined)
        self.assertIn("mode must be", joined)
        self.assertIn("artifact_role must be", joined)
        self.assertIn("fixture SHA-256 does not match expectation", joined)

    def test_unpinned_xmind_installer_cannot_claim_full_acceptance(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        report = self.evaluate(manifest, pin_self=False)
        self.assertFalse(report["accepted"])
        self.assertTrue(
            any("installer SHA-256 differs" in value for value in report["failures"])
        )

    def test_replace_with_backup_failure_preserves_existing_evidence(self) -> None:
        output = self.root / "evidence"
        output.mkdir()
        sentinel = output / "old.txt"
        sentinel.write_text("old evidence", encoding="utf-8")
        staging = self.root / ".evidence.staging-test"
        staging.mkdir()
        (staging / "manifest.json").write_text("{}", encoding="utf-8")
        rejected = SHOTS.finalize_capture_directory(
            staging,
            output,
            acceptance_passed=False,
            diagnostic_completed=False,
            timestamp="20261202T000000Z",
        )
        self.assertEqual(sentinel.read_text(encoding="utf-8"), "old evidence")
        self.assertTrue(rejected.is_dir())
        self.assertTrue((rejected / "manifest.json").is_file())
        self.assertFalse(staging.exists())


    def test_interrupted_publish_backup_can_be_recovered(self) -> None:
        output = self.root / "evidence"
        backup = self.root / "evidence.backup-crash"
        backup.mkdir()
        sentinel = backup / "manifest.json"
        sentinel.write_text("{\"recovered\": true}", encoding="utf-8")
        recovered = SHOTS.recover_interrupted_publish(output)
        self.assertEqual(recovered, output.resolve())
        self.assertTrue((output / "manifest.json").is_file())
        self.assertFalse(backup.exists())

    def test_xmind_identity_pins_windows_build_and_executable_hash(self) -> None:
        with mock.patch.object(
            SHOTS,
            "windows_file_version",
            return_value="27.1.5089.202611160719",
        ), mock.patch.object(
            SHOTS,
            "sha256_file",
            return_value=SHOTS.REQUIRED_XMIND_WINDOWS_SHA256,
        ):
            identity = SHOTS.xmind_identity(
                self.fixture,
                declared_version="27.01.05089",
                declared_build="202611160719",
            )
        self.assertEqual(identity["required_build"], "202611160719")
        self.assertEqual(identity["build"], "202611160719")
        self.assertTrue(identity["version_matches_required"])
        self.assertEqual(identity["executable_pin_status"], "pinned")
        self.assertTrue(identity["pinned_sha256_matches"])

    def test_capture_expectations_use_windows_build_0719(self) -> None:
        expectations = SHOTS.load_expectations(
            REPO_ROOT / SHOTS.EXPECTATIONS_PATH,
            REPO_ROOT,
        )
        self.assertIn("windows-conversion-preview", expectations)

    def test_declared_xmind_version_cannot_replace_missing_detection(self) -> None:
        with mock.patch.object(SHOTS, "windows_file_version", return_value=None):
            identity = SHOTS.xmind_identity(
                self.fixture,
                declared_version="27.01.05089",
                declared_build="202611160719",
            )
        self.assertIsNone(identity["detected_version"])
        self.assertIsNone(identity["version"])
        self.assertIsNone(identity["build"])
        self.assertFalse(identity["version_matches_required"])
        self.assertFalse(identity["declaration_matches_detection"])

    def test_diagnostic_run_is_never_reported_as_passed(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["capture_class"] = "ci"
        manifest["validation_class"] = "diagnostic"
        report = self.evaluate(manifest, require_acceptance=False)
        self.assertFalse(report["passed"])
        self.assertFalse(report["accepted"])
        self.assertEqual(report["status"], "diagnostic")

    def test_non_physical_capture_cannot_be_accepted(self) -> None:
        path = self.artifacts / "test-capture.png"
        make_rich_png(path)
        manifest = self.manifest([self.record(path)])
        manifest["capture_class"] = "ci"
        report = self.evaluate(manifest)
        self.assertFalse(report["accepted"])
        self.assertTrue(any("capture_class=physical" in value for value in report["failures"]))

    def test_stale_xmind_close_is_limited_to_acceptance_temp_name(self) -> None:
        matching = SHOTS.WindowInfo(
            1, 10, "xmind-readback-" + "a" * 32 + ".xmind", "Chrome_WidgetWin_1", (0, 0, 10, 10)
        )
        unrelated = SHOTS.WindowInfo(
            2, 10, "kite-mindmap-format-v1.xmind", "Chrome_WidgetWin_1", (0, 0, 10, 10)
        )
        other_process = SHOTS.WindowInfo(
            3, 11, "xmind-readback-" + "b" * 32 + ".xmind", "Chrome_WidgetWin_1", (0, 0, 10, 10)
        )
        posted: list[int] = []
        fake_win32gui = types.SimpleNamespace(
            PostMessage=lambda hwnd, _message, _wparam, _lparam: posted.append(hwnd)
        )
        with mock.patch.dict(sys.modules, {"win32gui": fake_win32gui}):
            with mock.patch.object(
                SHOTS, "enumerate_windows", return_value=[matching, unrelated, other_process]
            ), mock.patch.object(
                SHOTS,
                "process_image",
                side_effect=lambda pid: str(Path("C:/Xmind.exe").resolve()).lower() if pid == 10 else "C:/other.exe",
            ):
                closed = SHOTS.close_stale_acceptance_xmind_windows(Path("C:/Xmind.exe"))
        self.assertEqual(closed, 1)
        self.assertEqual(posted, [1])


    def test_xmind_05088_is_not_normalized_to_05089(self) -> None:
        self.assertEqual(
            SHOTS.normalize_xmind_release("27.1.5088.202611110744"),
            "27.01.05088",
        )
        self.assertEqual(
            SHOTS.normalize_xmind_release("27.01.05089"),
            SHOTS.REQUIRED_XMIND_VERSION,
        )
        self.assertNotEqual(
            SHOTS.normalize_xmind_release("27.1.5088.202611110744"),
            SHOTS.REQUIRED_XMIND_VERSION,
        )


    def test_existing_single_xmind_window_tab_is_a_valid_readback_target(self) -> None:
        existing = SHOTS.WindowInfo(
            17,
            99,
            "xmind-readback-" + "a" * 32 + ".xmind - XMind",
            "Chrome_WidgetWin_1",
            (0, 0, 1600, 900),
        )
        unrelated = SHOTS.WindowInfo(
            18,
            100,
            "Original Document - XMind",
            "Chrome_WidgetWin_1",
            (0, 0, 1600, 900),
        )
        with mock.patch.object(
            SHOTS, "xmind_windows_for_executable", return_value=[unrelated, existing]
        ):
            window = SHOTS.wait_for_xmind_readback_window(
                Path("C:/Xmind.exe"),
                "xmind-readback-" + "a" * 32,
                timeout_seconds=1.0,
            )
        self.assertEqual(window.hwnd, 17)
        self.assertEqual(
            SHOTS.xmind_capture_session_mode(window, {17}),
            "existing-window-tab",
        )
        self.assertEqual(
            SHOTS.xmind_capture_session_mode(window, set()),
            "new-window",
        )

    def test_xmind_tab_restoration_requires_original_title_and_no_temp_stem(self) -> None:
        restored = SHOTS.WindowInfo(
            17, 99, "Original Document - XMind", "Chrome_WidgetWin_1", (0, 0, 10, 10)
        )
        still_temp = SHOTS.WindowInfo(
            17,
            99,
            "xmind-readback-" + "a" * 32 + ".xmind - XMind",
            "Chrome_WidgetWin_1",
            (0, 0, 10, 10),
        )
        wrong_document = SHOTS.WindowInfo(
            17, 99, "Different Document - XMind", "Chrome_WidgetWin_1", (0, 0, 10, 10)
        )
        self.assertTrue(
            SHOTS.xmind_window_restored(
                restored,
                original_title="Original Document - XMind",
                package_stem="xmind-readback-" + "a" * 32,
            )
        )
        self.assertFalse(
            SHOTS.xmind_window_restored(
                still_temp,
                original_title="Original Document - XMind",
                package_stem="xmind-readback-" + "a" * 32,
            )
        )
        self.assertFalse(
            SHOTS.xmind_window_restored(
                wrong_document,
                original_title="Original Document - XMind",
                package_stem="xmind-readback-" + "a" * 32,
            )
        )

    def test_xmind_overlay_detection_is_fail_closed(self) -> None:
        blocked = SHOTS.xmind_overlay_observation(
            "Welcome to XMind\nQuick Start",
            SHOTS.XMIND_OVERLAY_ATTESTATION,
        )
        self.assertFalse(blocked["passed"])
        self.assertIn("quick start", blocked["found_terms"])
        self.assertIn("welcome to xmind", blocked["found_terms"])
        missing_attestation = SHOTS.xmind_overlay_observation("Rust GPUI", "")
        self.assertFalse(missing_attestation["passed"])
        accepted = SHOTS.xmind_overlay_observation(
            "Rust GPUI\nOUTLINE",
            SHOTS.XMIND_OVERLAY_ATTESTATION,
        )
        self.assertTrue(accepted["passed"])

    def test_xmind_installer_identity_binds_build_hash_and_version(self) -> None:
        with mock.patch.object(
            SHOTS,
            "windows_file_version",
            return_value="27.1.5089.202611160719",
        ), mock.patch.object(
            SHOTS,
            "REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256",
            self.installer_hash,
        ):
            identity = SHOTS.xmind_installer_identity(self.installer)
        self.assertTrue(identity["matches_required"])
        self.assertEqual(identity["normalized_version"], "27.01.05089")
        self.assertEqual(identity["build"], "202611160719")
        with mock.patch.object(
            SHOTS,
            "windows_file_version",
            return_value="27.1.5089.2026111606400",
        ), mock.patch.object(
            SHOTS,
            "REQUIRED_XMIND_WINDOWS_INSTALLER_SHA256",
            self.installer_hash,
        ):
            wrong = SHOTS.xmind_installer_identity(self.installer)
        self.assertFalse(wrong["matches_required"])

    def test_xmind_user_data_dir_is_optional_and_passed_as_one_argv_item(self) -> None:
        xmind_exe = self.root / "Xmind.exe"
        package = self.root / "readback.xmind"
        profile = self.root / "XMind Profile"
        package.write_bytes(b"package")
        profile.mkdir()

        self.assertEqual(
            SHOTS.xmind_launch_arguments(xmind_exe, package),
            [str(xmind_exe), str(package)],
        )
        self.assertEqual(
            SHOTS.xmind_launch_arguments(
                xmind_exe,
                package,
                xmind_user_data_dir=profile,
            ),
            [
                str(xmind_exe),
                f"--user-data-dir={profile.resolve()}",
                str(package),
            ],
        )

    def test_capture_xmind_uses_user_data_dir_profile_switch(self) -> None:
        profile = self.root / "XMind Profile"
        profile.mkdir()
        package = self.root / ("xmind-readback-" + "a" * 32 + ".xmind")
        package.write_bytes(b"package")
        process = mock.Mock()
        with mock.patch.object(
            SHOTS, "wait_for_no_xmind_processes"
        ), mock.patch.object(
            SHOTS, "xmind_windows_for_executable", return_value=[]
        ), mock.patch.object(
            SHOTS, "current_executable_pids", return_value=set()
        ), mock.patch.object(
            SHOTS.subprocess, "Popen", return_value=process
        ) as popen, mock.patch.object(
            SHOTS,
            "wait_for_xmind_readback_window",
            side_effect=RuntimeError("test stop"),
        ), mock.patch.object(
            SHOTS, "stop_xmind_processes"
        ):
            with self.assertRaisesRegex(RuntimeError, "test stop"):
                SHOTS.capture_xmind(
                    self.root / "Xmind.exe",
                    self.expectation,
                    package,
                    package,
                    self.root / "capture.png",
                    repo_root=self.root,
                    xmind_info={"sha256": "a" * 64},
                    xmind_user_data_dir=profile,
                    capture_class="physical",
                    validation_class="acceptance",
                    ocr_command="",
                    ocr_language="eng",
                    overlay_attestation=SHOTS.XMIND_OVERLAY_ATTESTATION,
                    timeout_seconds=1.0,
                )
        self.assertEqual(
            popen.call_args.args[0],
            [
                str(self.root / "Xmind.exe"),
                f"--user-data-dir={profile.resolve()}",
                str(package),
            ],
        )

    def test_xmind_capture_refuses_preexisting_processes(self) -> None:
        with mock.patch.object(
            SHOTS,
            "active_xmind_processes",
            return_value=[
                {
                    "pid": 39396,
                    "executable": r"D:\tools\XMind\XMind.exe",
                    "command_line": [r"D:\tools\XMind\XMind.exe"],
                }
            ],
        ):
            with self.assertRaisesRegex(RuntimeError, "pre-existing XMind"):
                SHOTS.wait_for_no_xmind_processes(timeout_seconds=0)

    def test_xmind_process_must_be_portable_and_use_requested_profile(self) -> None:
        xmind = self.root / "Xmind.exe"
        xmind.write_bytes(b"portable xmind")
        profile = self.root / "XMind Profile"
        profile.mkdir()
        profile_arg = f"--user-data-dir={profile.resolve()}"
        with mock.patch.object(
            SHOTS,
            "process_executable_and_command_line",
            return_value=(str(xmind), [str(xmind), profile_arg]),
        ):
            verification = SHOTS.verify_xmind_process(
                123,
                xmind,
                profile,
                repo_root=self.root,
            )
        self.assertEqual(verification["executable"], xmind.name)
        self.assertTrue(verification["user_data_dir_verified"])
        self.assertEqual(verification["executable_sha256"], sha(xmind))

        with mock.patch.object(
            SHOTS,
            "process_executable_and_command_line",
            return_value=(r"D:\tools\XMind\XMind.exe", [r"D:\tools\XMind\XMind.exe"]),
        ):
            with self.assertRaisesRegex(RuntimeError, "expected portable"):
                SHOTS.verify_xmind_process(
                    123,
                    xmind,
                    profile,
                    repo_root=self.root,
                )

        with mock.patch.object(
            SHOTS,
            "process_executable_and_command_line",
            return_value=(str(xmind), [str(xmind)]),
        ):
            with self.assertRaisesRegex(RuntimeError, "user-data-dir"):
                SHOTS.verify_xmind_process(
                    123,
                    xmind,
                    profile,
                    repo_root=self.root,
                )

    def test_xmind_profile_session_reset_preserves_first_run_flags(self) -> None:
        profile = self.root / "XMind Profile"
        state_path = (
            profile / "Electron v3" / "vana" / "state" / "editors.json"
        )
        state_path.parent.mkdir(parents=True)
        state_path.write_text(
            json.dumps(
                {
                    "hasShownTutorial": True,
                    "hasShownOnboarding": True,
                    "recentlyOpenedItems": [{"source": "old"}],
                    "docBrowsingInfos": [{"docURL": "old"}],
                    "lastViewStatuses": [{"id": "old"}],
                }
            ),
            encoding="utf-8",
        )
        workbooks = profile / "Electron v3" / "vana" / "workbooks"
        workbooks.mkdir()
        (workbooks / "stale-cache").write_text("stale", encoding="utf-8")
        self.assertTrue(SHOTS.prepare_xmind_profile_session(profile))
        state = json.loads(state_path.read_text(encoding="utf-8"))
        self.assertTrue(state["hasShownTutorial"])
        self.assertTrue(state["hasShownOnboarding"])
        self.assertEqual(state["recentlyOpenedItems"], [])
        self.assertEqual(state["docBrowsingInfos"], [])
        self.assertEqual(state["lastViewStatuses"], [])
        self.assertFalse(workbooks.exists())
        self.assertEqual(
            len(list(workbooks.parent.glob("workbooks.reset-*"))),
            1,
        )

    def test_cli_accepts_optional_xmind_user_data_dir(self) -> None:
        with mock.patch.object(sys, "argv", [str(MODULE_PATH)]):
            args = SHOTS.parse_args()
        self.assertIsNone(args.xmind_user_data_dir)
        self.assertEqual(args.xmind_timeout, 90.0)
        profile = self.root / "XMind Profile"
        profile.mkdir()
        with mock.patch.object(
            sys,
            "argv",
            [str(MODULE_PATH), "--xmind-user-data-dir", str(profile)],
        ):
            self.assertEqual(SHOTS.parse_args().xmind_user_data_dir, profile)

    def test_base_manifest_records_xmind_user_data_dir_provenance(self) -> None:
        profile = self.root / "XMind Profile"
        profile.mkdir()
        xmind_exe = self.root / "Xmind.exe"
        xmind_exe.write_bytes(b"xmind")
        kite_exe = self.root / "kite-explorer.exe"
        kite_exe.write_bytes(b"kite")
        manifest = SHOTS.make_base_manifest(
            repo_root=self.root,
            git={},
            environment={},
            xmind_info={
                "path": str(xmind_exe),
                "sha256": sha(xmind_exe),
                "version": SHOTS.REQUIRED_XMIND_VERSION,
                "build": SHOTS.REQUIRED_XMIND_BUILD,
                "version_matches_required": True,
                "declaration_matches_detection": True,
                "installer": {"matches_required": True},
            },
            xmind_user_data_dir=profile,
            expectations={"test-capture": self.expectation},
            expectations_path=self.fixture,
            kite_exe=kite_exe,
            cargo_features=("windows-ui",),
            capture_class="physical",
            validation_class="acceptance",
            physical_attestation=SHOTS.PHYSICAL_ATTESTATION,
            skips=[],
        )
        self.assertEqual(
            manifest["xmind"]["launch"],
            {
                "package_argument": "positional",
                "user_data_dir": SHOTS.portable_path(profile, self.root),
                "user_data_dir_switch": "--user-data-dir",
            },
        )

    @unittest.skipUnless(
        os.name == "nt",
        "mindmap_screenshots.py captures native Windows HWNDs only",
    )
    def test_cli_failed_manifest_matches_schema_and_fails_closed(self) -> None:
        with tempfile.TemporaryDirectory(prefix="kite-cli-schema-") as temporary:
            output = Path(temporary) / "evidence"
            result = subprocess.run(
                [
                    sys.executable,
                    str(MODULE_PATH),
                    "--repo-root",
                    str(REPO_ROOT),
                    "--output-dir",
                    str(output),
                    "--skip-kite",
                    "--skip-xmind",
                ],
                text=True,
                capture_output=True,
                check=False,
            )
            rejected = sorted(Path(temporary).glob("evidence.rejected-*"))
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertEqual(len(rejected), 1, result.stderr)
            manifest = json.loads(
                (rejected[0] / "manifest.json").read_text(encoding="utf-8")
            )
            self.assertFalse(manifest["acceptance_validated"])
            self.assertFalse(manifest["validation"]["passed"])
            self.assertEqual(manifest["captures"], [])
            failures = GATE.validate_schema_file(
                manifest,
                REPO_ROOT / "docs/acceptance/mindmap/screenshot-manifest.schema.json",
            )
            self.assertEqual(failures, [])

    def test_repository_expectations_cover_required_capture_ids(self) -> None:
        expectations = SHOTS.load_expectations(
            REPO_ROOT / SHOTS.EXPECTATIONS_PATH, REPO_ROOT
        )
        required = {
            key for key, value in expectations.items() if value.required_for_acceptance
        }
        self.assertEqual(
            required,
            {
                "windows-conversion-preview",
                "windows-text-preview",
                "windows-mindmap-editor",
                "windows-capability-editor",
                "windows-advanced-objects-editor",
                "windows-xmind-capability",
                "windows-xmind-advanced-objects",
            },
        )

    def test_windows_xmind_capability_expectation_matches_fixture_root_markers(
        self,
    ) -> None:
        expectations = SHOTS.load_expectations(
            REPO_ROOT / SHOTS.EXPECTATIONS_PATH, REPO_ROOT
        )
        expectation = expectations["windows-xmind-capability"]
        self.assertEqual(
            expectation.required_ocr_terms,
            ("Kite",),
        )
        with zipfile.ZipFile(expectation.fixture) as archive:
            content = json.loads(archive.read("content.json"))
        titles: list[str] = []

        def visit(topic: dict) -> None:
            titles.append(str(topic.get("title", "")))
            for children in topic.get("children", {}).values():
                for child in children:
                    visit(child)

        for sheet in content:
            visit(sheet.get("rootTopic", {}))
        self.assertTrue(any("Kite" in title for title in titles))


if __name__ == "__main__":
    unittest.main()
