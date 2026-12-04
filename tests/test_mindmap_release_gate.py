#!/usr/bin/env python3
from __future__ import annotations

import copy
import hashlib
import importlib.util
import json
import contextlib
import io
import shutil
import struct
import subprocess
import tempfile
import unittest
from unittest import mock
import zipfile
from datetime import datetime, timezone
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = REPO_ROOT / "scripts/acceptance/mindmap_release_gate.py"
SPEC = importlib.util.spec_from_file_location("mindmap_release_gate", MODULE_PATH)
assert SPEC and SPEC.loader
GATE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GATE)


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write_png(path: Path, width: int, height: int) -> None:
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + struct.pack(">I", 13)
        + b"IHDR"
        + struct.pack(">II", width, height)
        + b"\x08\x06\x00\x00\x00"
        + b"\x00\x00\x00\x00"
    )


def write_zip(path: Path) -> None:
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr("content.json", "[]")
        archive.writestr("metadata.json", "{}")
        archive.writestr("manifest.json", "{}")


class ReleaseGateRegressionTests(unittest.TestCase):
    def test_screenshot_captures_omit_null_sessions_and_trim_xmind_session(self) -> None:
        manifest = self.files / "screenshot-manifest.json"
        manifest.write_text(
            json.dumps(
                {
                    "schema_version": 2,
                    "captures": [
                        {
                            "id": "windows-capability-editor",
                            "role": "kite-ui",
                            "artifact_role": "kite-capability-output",
                            "path": self.cap_capture.name,
                            "xmind_session": None,
                        },
                        {
                            "id": "windows-xmind-capability",
                            "role": "xmind-readback",
                            "artifact_role": "kite-capability-output",
                            "path": self.xmind_cap_capture.name,
                            "xmind_session": {
                                "mode": "new-window",
                                "original_window_title": None,
                                "target_window_title": "Kite",
                                "restored": True,
                                "restored_window_title": None,
                                "process": {"pid": 1},
                            },
                        },
                    ],
                }
            ),
            encoding="utf-8",
        )
        output = self.root / "release"
        output.mkdir()
        records = GATE.screenshot_captures(
            screenshots_dir=None,
            screenshots_manifest=manifest,
            output_dir=output,
        )
        self.assertNotIn("xmind_session", records[0])
        self.assertEqual(
            records[1]["xmind_session"],
            {
                "mode": "new-window",
                "original_window_title": None,
                "target_window_title": "Kite",
                "restored": True,
                "restored_window_title": None,
            },
        )

    def test_native_ui_schema_requires_native_ui_kind(self) -> None:
        schema = GATE.read_json(GATE.REPO_ROOT / GATE.NATIVE_UI_SCHEMA)
        self.assertIn("kind", schema["required"])
        self.assertEqual(schema["properties"]["kind"]["const"], "native-ui")

    def test_command_output_decodes_utf8_with_replacement(self) -> None:
        completed = GATE.subprocess.CompletedProcess(
            ["tool"], 0, stdout="Kite ✓\n", stderr=""
        )
        with mock.patch.object(GATE.subprocess, "run", return_value=completed) as run:
            self.assertEqual(GATE.command_output(["tool"]), "Kite ✓")
        self.assertEqual(run.call_args.kwargs["encoding"], "utf-8")
        self.assertEqual(run.call_args.kwargs["errors"], "replace")

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory(dir=REPO_ROOT)
        self.root = Path(self.temp.name)
        self.files = self.root / "evidence"
        self.files.mkdir()

        self.kite = self.files / "kite-explorer.exe"
        self.kite.write_bytes(b"kite executable")
        self.core = self.files / "kite-mindmap-acceptance.exe"
        self.core.write_bytes(b"core executable")
        self.xmind_exe = self.files / "Xmind.exe"
        self.xmind_exe.write_bytes(b"xmind executable")
        self.xmind_pin_patch = mock.patch.object(
            GATE, "XMIND_WINDOWS_SHA256", sha(self.xmind_exe)
        )
        self.xmind_pin_patch.start()
        self.addCleanup(self.xmind_pin_patch.stop)
        schema = (REPO_ROOT / GATE.MANIFEST_SCHEMA).read_text(encoding="utf-8")
        schema = schema.replace(
            "f7ce67bbfbcaf3552197a1a1efd8671b66892b488056bb3e5fe766b3f72926e5",
            sha(self.xmind_exe),
        )
        test_schema = self.root / "release-manifest.schema.json"
        test_schema.write_text(schema, encoding="utf-8")
        schema_patch = mock.patch.object(GATE, "MANIFEST_SCHEMA", test_schema)
        schema_patch.start()
        self.addCleanup(schema_patch.stop)
        self.xmind_installer = self.files / "Xmind-27.01.05089-202611160719.exe"
        self.xmind_installer.write_bytes(b"xmind installer")
        self.fixture_capability = self.files / "capability.xmind"
        self.fixture_advanced = self.files / "advanced.xmind"
        write_zip(self.fixture_capability)
        write_zip(self.fixture_advanced)
        self.output_capability = self.files / "kite-capability-output.xmind"
        self.output_advanced = self.files / "kite-advanced-objects-output.xmind"
        write_zip(self.output_capability)
        write_zip(self.output_advanced)

        self.cap_capture = self.files / "capture-capability.png"
        self.advanced_capture = self.files / "capture-advanced.png"
        self.xmind_cap_capture = self.files / "xmind-capability.png"
        self.xmind_advanced_capture = self.files / "xmind-advanced.png"
        write_png(self.cap_capture, 600, 400)
        write_png(self.advanced_capture, 601, 400)
        write_png(self.xmind_cap_capture, 602, 400)
        write_png(self.xmind_advanced_capture, 603, 400)

        self.native = self.make_native_evidence()
        self.native_path = self.files / "native-ui-evidence.json"
        self.native_path.write_text(json.dumps(self.native), encoding="utf-8")
        self.manifest = self.make_manifest()
        self.manifest_path = self.root / "release-manifest.json"
        self.write_manifest()

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_kite_manifest_version_is_derived_from_cargo_metadata(self) -> None:
        cargo_version = "7.8.9"
        cargo_metadata = mock.Mock(
            stdout=json.dumps(
                {
                    "packages": [
                        {
                            "name": "kite-explorer",
                            "version": cargo_version,
                            "manifest_path": str(
                                (self.root / "Cargo.toml").resolve()
                            ),
                        }
                    ]
                }
            )
        )
        with mock.patch.object(
            GATE.subprocess, "run", return_value=cargo_metadata
        ) as cargo_run, mock.patch.object(
            GATE, "windows_file_version", return_value=f"{cargo_version}.0"
        ):
            self.assertEqual(
                GATE.kite_manifest_version(self.kite, self.root),
                cargo_version,
            )
        self.assertEqual(
            cargo_run.call_args.args[0],
            [
                "cargo",
                "metadata",
                "--format-version",
                "1",
                "--no-deps",
                "--locked",
                "--offline",
            ],
        )
        self.assertEqual(cargo_run.call_args.kwargs["cwd"], self.root)

    def test_kite_manifest_version_rejects_binary_cargo_mismatch(self) -> None:
        cargo_version = "7.8.9"
        cargo_metadata = mock.Mock(
            stdout=json.dumps(
                {
                    "packages": [
                        {
                            "name": "kite-explorer",
                            "version": cargo_version,
                            "manifest_path": str(
                                (self.root / "Cargo.toml").resolve()
                            ),
                        }
                    ]
                }
            )
        )
        with mock.patch.object(
            GATE.subprocess, "run", return_value=cargo_metadata
        ), mock.patch.object(
            GATE, "windows_file_version", return_value="7.8.8"
        ):
            with self.assertRaisesRegex(RuntimeError, "does not match"):
                GATE.kite_manifest_version(self.kite, self.root)

    def make_native_evidence(self) -> dict:
        operations = {
            operation: {
                "status": "passed",
                "capture_ids": ["ui-capability", "ui-advanced"],
                "observed_via": "gpui-interaction",
                "artifact_roles": [
                    "kite-capability-output",
                    "kite-advanced-objects-output",
                ],
                "detail": {"operator_observed": True},
            }
            for operation in GATE.REQUIRED_OPERATIONS
        }
        operations["advanced_objects"] = {
            "status": "passed",
            "capture_ids": ["ui-advanced"],
            "observed_via": "gpui-interaction",
            "artifact_roles": ["kite-advanced-objects-output"],
            "detail": {"rendered": True},
        }
        return {
            "schema_version": 1,
            "kind": "native-ui",
            "evidence_class": "physical-windows",
            "evidence_source": "windows-gpui",
            "status": "passed",
            "captured_at": datetime.now(timezone.utc).isoformat(),
            "operator_attestation": GATE.NATIVE_UI_ATTESTATION,
            "kite_sha256": sha(self.kite),
            "output_roles": [
                "kite-capability-output",
                "kite-advanced-objects-output",
            ],
            "operations": operations,
        }

    def make_manifest(self) -> dict:
        capture_rows = [
            {
                "id": "ui-capability",
                "role": "kite-ui",
                "platform": "Windows",
                "artifact_role": "kite-capability-output",
                "path": str(self.cap_capture),
                "sha256": sha(self.cap_capture),
                "width": 600,
                "height": 400,
                "capture_backend": "PrintWindow",
            },
            {
                "id": "ui-advanced",
                "role": "kite-ui",
                "platform": "Windows",
                "artifact_role": "kite-advanced-objects-output",
                "path": str(self.advanced_capture),
                "sha256": sha(self.advanced_capture),
                "width": 601,
                "height": 400,
                "capture_backend": "PrintWindow",
            },
            {
                "id": "xmind-capability",
                "role": "xmind-readback",
                "platform": "Windows",
                "artifact_role": "kite-capability-output",
                "path": str(self.xmind_cap_capture),
                "sha256": sha(self.xmind_cap_capture),
                "width": 602,
                "height": 400,
                "capture_backend": "PrintWindow",
                "source_artifact_sha256": sha(self.output_capability),
                "xmind_executable_sha256": sha(self.xmind_exe),
                "xmind_installer_sha256": sha(self.xmind_installer),
                "xmind_version": GATE.XMIND_VERSION,
                "xmind_build": GATE.XMIND_WINDOWS_BUILD,
                "capture_class": "physical",
                "validation_class": "acceptance",
                "validation": {
                    "status": "passed",
                    "passed": True,
                    "screenshot_sha256": sha(self.xmind_cap_capture),
                    "window": {
                        "passed": True,
                        "overlays": {
                            "passed": True,
                            "operator_attested": True,
                            "found_terms": [],
                            "attestation": GATE.XMIND_OVERLAY_ATTESTATION,
                        },
                    },
                    "pixels": {"passed": True},
                    "ocr": {"passed": True},
                    "source_binding": {
                        "passed": True,
                        "unchanged": True,
                        "sha256_before": sha(self.output_capability),
                        "sha256_after": sha(self.output_capability),
                    },
                },
                "xmind_session": {
                    "mode": "existing-window-tab",
                    "original_window_title": "Original User Document - XMind",
                    "target_window_title": "xmind-readback-deadbeef.xmind - XMind",
                    "restored": True,
                    "restored_window_title": "Original User Document - XMind",
                },
            },
            {
                "id": "xmind-advanced",
                "role": "xmind-readback",
                "platform": "Windows",
                "artifact_role": "kite-advanced-objects-output",
                "path": str(self.xmind_advanced_capture),
                "sha256": sha(self.xmind_advanced_capture),
                "width": 603,
                "height": 400,
                "capture_backend": "PrintWindow",
                "source_artifact_sha256": sha(self.output_advanced),
                "xmind_executable_sha256": sha(self.xmind_exe),
                "xmind_installer_sha256": sha(self.xmind_installer),
                "xmind_version": GATE.XMIND_VERSION,
                "xmind_build": GATE.XMIND_WINDOWS_BUILD,
                "capture_class": "physical",
                "validation_class": "acceptance",
                "validation": {
                    "status": "passed",
                    "passed": True,
                    "screenshot_sha256": sha(self.xmind_advanced_capture),
                    "window": {
                        "passed": True,
                        "overlays": {
                            "passed": True,
                            "operator_attested": True,
                            "found_terms": [],
                            "attestation": GATE.XMIND_OVERLAY_ATTESTATION,
                        },
                    },
                    "pixels": {"passed": True},
                    "ocr": {"passed": True},
                    "source_binding": {
                        "passed": True,
                        "unchanged": True,
                        "sha256_before": sha(self.output_advanced),
                        "sha256_after": sha(self.output_advanced),
                    },
                },
                "xmind_session": {
                    "mode": "existing-window-tab",
                    "original_window_title": "Original User Document - XMind",
                    "target_window_title": "xmind-readback-deadbeef.xmind - XMind",
                    "restored": True,
                    "restored_window_title": "Original User Document - XMind",
                },
            },
        ]
        baseline = json.loads((REPO_ROOT / GATE.CANONICAL_BASELINE).read_text())
        capability_hash = baseline["capability"]["canonical_sha256"]
        advanced_hash = baseline["advanced_objects"]["canonical_sha256"]
        return {
            "schema_version": 3,
            "evidence_class": "physical-windows",
            "release_gate_eligible": True,
            "generated_at": datetime.now(timezone.utc).isoformat(),
            "git": {
                "commit": "a" * 40,
                "branch": "physical-acceptance",
                "working_tree": False,
            },
            "environment": {
                "os": "Windows",
                "os_version": "Windows 11 Pro",
                "os_build": "26100",
                "architecture": "AMD64",
                "model": "Physical Test Workstation",
                "cpu": "Generic x64 CPU",
                "logical_cores": 8,
                "memory_bytes": 16 * 1024 * 1024 * 1024,
                "hosted_runner": False,
                "virtual_machine": False,
                "physical_attestation": GATE.PHYSICAL_ATTESTATION,
                "bios_serial_sha256": "1" * 64,
            },
            "artifacts": {
                "kite": {
                    "path": str(self.kite),
                    "sha256": sha(self.kite),
                    "build_profile": "release",
                    "version": "0.6.98",
                },
                "core_acceptance": {
                    "path": str(self.core),
                    "sha256": sha(self.core),
                },
                "outputs": [
                    {
                        "role": "kite-capability-output",
                        "path": str(self.output_capability),
                        "sha256": sha(self.output_capability),
                        "fixture_role": "capability",
                        "source_fixture_sha256": sha(self.fixture_capability),
                    },
                    {
                        "role": "kite-advanced-objects-output",
                        "path": str(self.output_advanced),
                        "sha256": sha(self.output_advanced),
                        "fixture_role": "advanced-objects",
                        "source_fixture_sha256": sha(self.fixture_advanced),
                    },
                ],
            },
            "fixtures": [
                {
                    "role": "capability",
                    "path": str(self.fixture_capability),
                    "sha256": sha(self.fixture_capability),
                    "topics": 3019,
                },
                {
                    "role": "advanced-objects",
                    "path": str(self.fixture_advanced),
                    "sha256": sha(self.fixture_advanced),
                    "topics": 42,
                },
            ],
            "core_evidence": {
                "kind": "rust-core",
                "evidence_class": "physical-windows",
                "status": "passed",
                "operations": {
                    **{
                        operation: {
                            "status": "passed",
                            "detail": {"source": "rust-core"},
                        }
                        for operation in GATE.REQUIRED_OPERATIONS
                    },
                    "advanced_objects": {
                        "status": "passed",
                        **{key: 1 for key in GATE.REQUIRED_ADVANCED_OBJECTS},
                    },
                },
                "advanced_objects": {
                    "status": "passed",
                    **{key: 1 for key in GATE.REQUIRED_ADVANCED_OBJECTS},
                },
                "canonical_capability_sha256": capability_hash,
                "canonical_advanced_objects_sha256": advanced_hash,
            },
            "native_ui_evidence": {
                **{
                    key: copy.deepcopy(value)
                    for key, value in self.native.items()
                    if key != "schema_version"
                },
                "kind": "native-ui",
                "recorded_evidence": {
                    "path": str(self.native_path),
                    "sha256": sha(self.native_path),
                },
            },
            "round_trip": {
                "status": "passed",
                "entries_preserved": True,
                "canonical_restored": True,
                "working_copy_sha256": sha(self.output_capability),
            },
            "canonical_parity": {
                "capability_sha256": capability_hash,
                "advanced_objects_sha256": advanced_hash,
                "rust_swift_equal": None,
                "windows_macos_expected_equal": None,
            },
            "captures": capture_rows,
            "xmind": {
                "platform": "windows",
                "evidence_available": True,
                "version": GATE.XMIND_VERSION,
                "build": GATE.XMIND_WINDOWS_BUILD,
                "executable": {
                    "path": str(self.xmind_exe),
                    "sha256": sha(self.xmind_exe),
                },
                "installer": {
                    "filename": self.xmind_installer.name,
                    "sha256": sha(self.xmind_installer),
                    "version": "27.1.5089.202611160719",
                    "normalized_version": GATE.XMIND_VERSION,
                    "build": GATE.XMIND_WINDOWS_BUILD,
                    "matches_required": True,
                },
                "overlay_attestation": GATE.XMIND_OVERLAY_ATTESTATION,
                "quick_start_overlay_dismissed": True,
                "capture_session_restored": True,
                "readbacks": [
                    {
                        "capture_id": "xmind-capability",
                        "artifact_role": "kite-capability-output",
                        "source_artifact_sha256": sha(self.output_capability),
                        "status": "passed",
                        "verified": True,
                    },
                    {
                        "capture_id": "xmind-advanced",
                        "artifact_role": "kite-advanced-objects-output",
                        "source_artifact_sha256": sha(self.output_advanced),
                        "status": "passed",
                        "verified": True,
                    },
                ],
            },
            "missing": [],
            "performance": {
                "capability_core_elapsed_ms": 10,
                "advanced_core_elapsed_ms": 1,
            },
        }

    def write_manifest(self) -> None:
        self.manifest_path.write_text(json.dumps(self.manifest), encoding="utf-8")

    def failures(self) -> list[str]:
        self.write_manifest()
        with mock.patch.object(
            GATE,
            "XMIND_WINDOWS_INSTALLER_SHA256",
            sha(self.xmind_installer),
        ):
            return GATE.validate_manifest(
                self.manifest_path, "physical-windows"
            )["failures"]

    def test_windows_manifest_template_matches_release_schema(self) -> None:
        template = json.loads(
            (
                REPO_ROOT
                / "docs/acceptance/mindmap/windows-physical/manifest.template.json"
            ).read_text(encoding="utf-8")
        )
        self.assertEqual(
            GATE.validate_schema_file(
                template,
                REPO_ROOT / "docs/acceptance/mindmap/release-manifest.schema.json",
            ),
            [],
        )

    def test_valid_manifest_passes(self) -> None:
        self.assertEqual(self.failures(), [])
        loaded = GATE.load_native_ui_evidence(
            self.native_path,
            expected_class="physical-windows",
            expected_source="windows-gpui",
            kite_sha256=sha(self.kite),
            output_roles=[
                "kite-capability-output",
                "kite-advanced-objects-output",
            ],
        )
        self.assertNotIn("schema_version", loaded)
        self.assertIn("recorded_evidence", loaded)

    def test_release_manifest_rejects_unpinned_windows_xmind_hash(self) -> None:
        self.manifest["xmind"]["executable"]["sha256"] = "0" * 64
        failures = self.failures()
        self.assertIn("XMind Windows executable SHA-256 mismatch", failures)

    def test_windows_xmind_identity_uses_windows_build_and_pinned_hash(self) -> None:
        expected_hash = sha(self.xmind_exe)
        installer_identity = {
            "filename": self.xmind_installer.name,
            "sha256": sha(self.xmind_installer),
            "version": "27.1.5089.202611160719",
            "normalized_version": GATE.XMIND_VERSION,
            "build": GATE.XMIND_WINDOWS_BUILD,
            "matches_required": True,
        }
        readbacks = [
            {"artifact_role": role, "status": "passed", "verified": True}
            for role in GATE.OUTPUT_ROLES
        ]
        kwargs = {
            "installer": self.xmind_installer,
            "overlay_attestation": GATE.XMIND_OVERLAY_ATTESTATION,
            "capture_session_restored": True,
            "readbacks": readbacks,
        }
        with mock.patch.object(
            GATE, "XMIND_WINDOWS_SHA256", expected_hash
        ), mock.patch.object(
            GATE, "xmind_installer_identity", return_value=installer_identity
        ):
            evidence = GATE.windows_xmind_evidence(
                self.xmind_exe,
                version=GATE.XMIND_VERSION,
                build=GATE.XMIND_WINDOWS_BUILD,
                **kwargs,
            )
        self.assertEqual(evidence["build"], "202611160719")
        self.assertEqual(evidence["executable"]["sha256"], expected_hash)
        self.assertEqual(GATE.XMIND_MACOS_BUILD, "2026111606400")
        with mock.patch.object(
            GATE, "xmind_installer_identity", return_value=installer_identity
        ), self.assertRaisesRegex(RuntimeError, "version/build"):
            GATE.windows_xmind_evidence(
                self.xmind_exe,
                version=GATE.XMIND_VERSION,
                build=GATE.XMIND_MACOS_BUILD,
                **kwargs,
            )
        with mock.patch.object(
            GATE, "XMIND_WINDOWS_SHA256", "0" * 64
        ), mock.patch.object(
            GATE, "xmind_installer_identity", return_value=installer_identity
        ), self.assertRaisesRegex(RuntimeError, "executable SHA-256 mismatch"):
            GATE.windows_xmind_evidence(
                self.xmind_exe,
                version=GATE.XMIND_VERSION,
                build=GATE.XMIND_WINDOWS_BUILD,
                **kwargs,
            )

    def test_failed_advanced_objects_fails_even_if_marked_eligible(self) -> None:
        self.manifest["core_evidence"]["advanced_objects"]["status"] = "failed"
        self.manifest["core_evidence"]["advanced_objects"]["notes"] = 0
        failures = self.failures()
        self.assertTrue(any("advanced_objects.status" in failure for failure in failures))
        self.assertTrue(any("advanced object notes" in failure for failure in failures))

    def test_missing_artifact_fails(self) -> None:
        self.output_capability.unlink()
        failures = self.failures()
        self.assertTrue(any("artifacts.outputs[0]" in failure for failure in failures))

    def test_reused_screenshot_fails(self) -> None:
        self.manifest["captures"][1]["sha256"] = self.manifest["captures"][0]["sha256"]
        failures = self.failures()
        self.assertTrue(any("capture screenshot reused" in failure for failure in failures))

    def test_macos_environment_uses_release_attestation(self) -> None:
        values = {
            "kern.hv_vmm_present": "0",
            "hw.model": "Mac16,6",
            "machdep.cpu.brand_string": "Apple M4 Max",
            "hw.logicalcpu": "16",
            "hw.memsize": str(128 * 1024 * 1024 * 1024),
        }

        def command(args: list[str], *, check: bool = True) -> str:
            del check
            if args[0] == "sw_vers":
                return "26A434"
            return values[args[-1]]

        with mock.patch.object(GATE.platform, "system", return_value="Darwin"), mock.patch.object(
            GATE.platform, "mac_ver", return_value=("27.0.1", ("", "", ""), "")
        ), mock.patch.object(GATE.platform, "machine", return_value="arm64"), mock.patch.object(
            GATE, "command_output", side_effect=command
        ):
            environment = GATE.macos_environment()
        self.assertEqual(environment["physical_attestation"], GATE.PHYSICAL_ATTESTATION)
        self.assertEqual(environment["hypervisor_marker"], "0")

    def test_manual_xmind_screenshot_cannot_claim_verification(self) -> None:
        capture, readback = GATE.xmind_readback_record(
            output_dir=self.root,
            artifact_role=GATE.OUTPUT_ROLES[0],
            source_artifact_sha256=sha(self.output_capability),
            screenshot=self.xmind_cap_capture,
            index=1,
            capture_backend="screencapture -l",
            platform_name="macOS",
            verified=False,
        )
        self.assertFalse(capture["live_process"])
        self.assertFalse(capture["provenance_verified"])
        self.assertEqual(readback["status"], "blocked")
        self.assertFalse(readback["verified"])

    def test_ocr_terms_reject_first_run_overlay(self) -> None:
        result = GATE.evaluate_ocr_terms(
            "Kite x Rust GPUI\nTopics: 3019\nWelcome to XMind\nSign in",
            GATE.MACOS_XMIND_REQUIRED_TERMS[GATE.OUTPUT_ROLES[0]],
            GATE.MACOS_XMIND_FORBIDDEN_TERMS,
        )
        self.assertFalse(result["passed"])
        self.assertIn("welcome to xmind", result["forbidden_terms_found"])

    def test_ocr_terms_match_word_split_by_vision_line_break(self) -> None:
        result = GATE.evaluate_ocr_terms(
            "attachment\ntest\naccept\nance.",
            ("attachment", "test", "acceptance"),
        )
        self.assertTrue(result["passed"], result)
        self.assertEqual(result["missing_terms"], [])

    def test_macos_window_validation_rejects_wrong_owner(self) -> None:
        window = {
            "window_id": 99,
            "owner_pid": 10,
            "owner_name": "Xmind",
            "title": "kite-capability-output - XMind",
            "layer": 0,
            "onscreen": True,
            "bounds": {"Width": 1400, "Height": 900},
        }
        valid = GATE.validate_macos_window(
            window,
            pid=10,
            image_width=2800,
            image_height=1800,
            expected_title_fragment="kite-capability-output",
        )
        self.assertTrue(valid["passed"], valid["failures"])
        self.assertEqual(valid["dpi"], 144)
        invalid = GATE.validate_macos_window(
            {**window, "owner_pid": 11},
            pid=10,
            image_width=2800,
            image_height=1800,
        )
        self.assertFalse(invalid["passed"])

    def test_macos_window_metadata_waits_for_delayed_window(self) -> None:
        ready_window = {
            "window_id": 99,
            "owner_pid": 10,
            "owner_name": "Kite Mindmap Dev",
            "title": "Mindmap — kite-capability-output.xmind",
            "layer": 0,
            "onscreen": True,
            "bounds": {"Width": 1480, "Height": 896},
        }
        with mock.patch.object(
            GATE,
            "macos_window_info",
            side_effect=[[], [ready_window]],
        ), mock.patch.object(GATE.time, "sleep") as sleep:
            matched = GATE.wait_for_macos_window_metadata(
                pid=10,
                window_number=99,
                expected_title=str(ready_window["title"]),
                timeout_seconds=1,
            )
        self.assertEqual(matched, ready_window)
        sleep.assert_called_once_with(0.2)

    def test_xmind_capture_records_live_bound_ocr_evidence(self) -> None:
        app = self.files / "Xmind.app"
        executable = app / "Contents/MacOS/Xmind"
        executable.parent.mkdir(parents=True)
        executable.write_bytes(b"fake xmind")
        sample = (
            REPO_ROOT
            / "docs/acceptance/mindmap/physical-mac/release-gate"
            / "xmind27-capability-readback.png"
        )
        window = {
            "window_id": 77,
            "owner_pid": 4242,
            "owner_name": "Xmind",
            "title": "kite-capability-output - XMind",
            "layer": 0,
            "onscreen": True,
            "bounds": {"Width": 1480, "Height": 896},
        }

        def run(args: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
            del kwargs
            if args[0] == "open":
                return subprocess.CompletedProcess(args, 0, "", "")
            if args[0] == "/usr/sbin/screencapture":
                shutil.copy2(sample, Path(args[-1]))
                return subprocess.CompletedProcess(args, 0, "", "")
            raise AssertionError(f"unexpected command: {args}")

        with mock.patch.object(GATE.platform, "system", return_value="Darwin"), mock.patch.object(
            GATE, "XMIND_APP_SHA256", sha(executable)
        ), mock.patch.object(
            GATE,
            "macos_processes_for_app",
            side_effect=[[], [4242]],
        ), mock.patch.object(
            GATE, "wait_for_macos_window", return_value=window
        ), mock.patch.object(
            GATE,
            "analyze_macos_screenshot",
            return_value={"passed": True, "failures": []},
        ), mock.patch.object(
            GATE,
            "macos_vision_ocr",
            return_value={
                "passed": True,
                "engine": "apple-vision",
                "text": "Kite x Rust GPUI\nTopics: 3019",
            },
        ), mock.patch.object(
            GATE, "quit_macos_app"
        ), mock.patch.object(
            GATE.time, "sleep"
        ), mock.patch.object(
            GATE.subprocess, "run", side_effect=run
        ):
            capture, readback = GATE.capture_macos_xmind_artifact(
                output_dir=self.root,
                artifact_role=GATE.OUTPUT_ROLES[0],
                output_path=self.output_capability,
                xmind_app=app,
                index=1,
            )
        self.assertTrue(capture["provenance_verified"])
        self.assertTrue(capture["validation"]["ocr"]["passed"])
        self.assertEqual(capture["dpi"], 144)
        self.assertTrue(readback["verified"])
        self.assertEqual(readback["source_artifact_sha256"], sha(self.output_capability))

    def test_wrong_native_evidence_class_fails(self) -> None:
        self.manifest["native_ui_evidence"]["evidence_source"] = "rust-core"
        self.manifest["native_ui_evidence"]["evidence_class"] = "hosted-windows"
        failures = self.failures()
        self.assertTrue(any("native UI evidence class" in failure for failure in failures))
        self.assertTrue(any("platform-native editor" in failure for failure in failures))

    def test_windows_rejects_macos_xmind_artifact_hashes(self) -> None:
        self.manifest["xmind"] = {
            "platform": "macOS",
            "evidence_available": True,
            "version": GATE.XMIND_VERSION,
            "build": GATE.XMIND_MACOS_BUILD,
            "dmg_sha256": GATE.XMIND_DMG_SHA256,
            "app_sha256": GATE.XMIND_APP_SHA256,
            "quick_start_overlay_dismissed": True,
            "readbacks": self.manifest["xmind"]["readbacks"],
        }
        failures = self.failures()
        self.assertTrue(any("XMind evidence platform must be windows" in failure for failure in failures))

    def test_cross_platform_validation_rejects_reused_screenshots(self) -> None:
        mac_kite = self.files / "KiteMindmapDev"
        mac_kite.write_bytes(b"mac kite executable")
        mac_core = self.files / "kite-mindmap-acceptance-macos"
        mac_core.write_bytes(b"mac core executable")
        mac_manifest = copy.deepcopy(self.manifest)
        mac_manifest["evidence_class"] = "physical-macos"
        mac_manifest["environment"] = {
            **mac_manifest["environment"],
            "os": "macOS",
            "os_version": "macOS 27.0.1",
            "os_build": "26A434",
            "model": "MacBookPro18,2",
            "hypervisor_marker": "0",
        }
        mac_manifest["environment"].pop("bios_serial_sha256", None)
        mac_manifest["artifacts"]["kite"] = {
            "path": str(mac_kite),
            "sha256": sha(mac_kite),
            "build_profile": "debug",
            "version": "0.6.98",
        }
        mac_manifest["artifacts"]["core_acceptance"] = {
            "path": str(mac_core),
            "sha256": sha(mac_core),
        }
        mac_manifest["core_evidence"]["evidence_class"] = "physical-macos"
        mac_manifest["native_ui_evidence"]["evidence_class"] = "physical-macos"
        mac_manifest["native_ui_evidence"]["evidence_source"] = "macos-swiftui"
        mac_manifest["native_ui_evidence"]["kite_sha256"] = sha(mac_kite)
        for row in mac_manifest["native_ui_evidence"]["operations"].values():
            row["observed_via"] = "swiftui-interaction"
        output_hashes = {
            output["role"]: output["sha256"]
            for output in mac_manifest["artifacts"]["outputs"]
        }
        for capture in mac_manifest["captures"]:
            capture["platform"] = "macOS"
            capture["capture_backend"] = "screencapture -l"
            capture["live_process"] = True
            capture["provenance_verified"] = True
            capture["window_owner_pid"] = 4242
            capture["window_title"] = "physical acceptance window"
            capture["dpi"] = 144
            capture["scale"] = 2.0
            if capture["role"] == "xmind-readback":
                capture["xmind_executable_sha256"] = GATE.XMIND_APP_SHA256
                capture["xmind_installer_sha256"] = None
                capture["xmind_build"] = GATE.XMIND_MACOS_BUILD
                capture.pop("xmind_session", None)
                output_hash = output_hashes[capture["artifact_role"]]
                capture["validation"] = {
                    "status": "passed",
                    "passed": True,
                    "screenshot_sha256": capture["sha256"],
                    "window": {"passed": True},
                    "pixels": {"passed": True},
                    "ocr": {"passed": True},
                    "source_binding": {
                        "passed": True,
                        "unchanged": True,
                        "sha256_before": output_hash,
                        "sha256_after": output_hash,
                    },
                }
        mac_manifest["canonical_parity"]["rust_swift_equal"] = True
        mac_manifest["xmind"] = {
            "platform": "macOS",
            "evidence_available": True,
            "version": GATE.XMIND_VERSION,
            "build": GATE.XMIND_MACOS_BUILD,
            "dmg_sha256": GATE.XMIND_DMG_SHA256,
            "app_sha256": GATE.XMIND_APP_SHA256,
            "quick_start_overlay_dismissed": True,
            "readbacks": mac_manifest["xmind"]["readbacks"],
        }
        mac_manifest["visual_review"] = {
            "platform": "macOS",
            "status": "passed",
            "attested_at": datetime.now(timezone.utc).isoformat(),
            "attestation": GATE.MACOS_VISUAL_ATTESTATION,
            "capture_ids": [
                readback["capture_id"]
                for readback in mac_manifest["xmind"]["readbacks"]
            ],
        }
        native_file = {
            **{
                key: copy.deepcopy(value)
                for key, value in mac_manifest["native_ui_evidence"].items()
                if key not in ("kind", "recorded_evidence")
            },
            "schema_version": 1,
        }
        mac_native_path = self.files / "native-ui-evidence-macos.json"
        mac_native_path.write_text(json.dumps(native_file), encoding="utf-8")
        mac_manifest["native_ui_evidence"]["recorded_evidence"] = {
            "path": str(mac_native_path),
            "sha256": sha(mac_native_path),
        }
        mac_manifest_path = self.root / "release-manifest-macos.json"
        mac_manifest_path.write_text(json.dumps(mac_manifest), encoding="utf-8")
        self.assertEqual(
            GATE.validate_manifest(mac_manifest_path, "physical-macos")["failures"],
            [],
        )
        mac_manifest["git"]["working_tree"] = True
        mac_manifest_path.write_text(json.dumps(mac_manifest), encoding="utf-8")
        self.assertTrue(
            any(
                "clean working tree" in failure
                for failure in GATE.validate_manifest(
                    mac_manifest_path, "physical-macos"
                )["failures"]
            )
        )
        mac_manifest["git"]["working_tree"] = False
        mac_manifest["visual_review"]["status"] = "blocked"
        mac_manifest_path.write_text(json.dumps(mac_manifest), encoding="utf-8")
        self.assertTrue(
            any(
                "visual review did not pass" in failure
                for failure in GATE.validate_manifest(
                    mac_manifest_path, "physical-macos"
                )["failures"]
            )
        )
        mac_manifest["visual_review"]["status"] = "passed"
        xmind_capture = next(
            capture
            for capture in mac_manifest["captures"]
            if capture["role"] == "xmind-readback"
        )
        xmind_capture.pop("validation")
        mac_manifest_path.write_text(json.dumps(mac_manifest), encoding="utf-8")
        self.assertTrue(
            any(
                "no screenshot validation record" in failure
                for failure in GATE.validate_manifest(
                    mac_manifest_path, "physical-macos"
                )["failures"]
            )
        )
        xmind_capture["validation"] = {
            "status": "passed",
            "passed": True,
            "screenshot_sha256": xmind_capture["sha256"],
            "window": {"passed": True},
            "pixels": {"passed": True},
            "ocr": {"passed": True},
            "source_binding": {
                "passed": True,
                "unchanged": True,
                "sha256_before": xmind_capture["source_artifact_sha256"],
                "sha256_after": xmind_capture["source_artifact_sha256"],
            },
        }
        mac_manifest["release_gate_eligible"] = False
        mac_manifest["missing"] = [GATE.MACOS_VISUAL_REVIEW_MISSING]
        mac_manifest["visual_review"] = {
            "platform": "macOS",
            "status": "blocked",
            "attested_at": None,
            "attestation": "",
            "capture_ids": [],
        }
        mac_manifest_path.write_text(json.dumps(mac_manifest), encoding="utf-8")
        output = io.StringIO()
        with contextlib.redirect_stdout(output), mock.patch.object(
            GATE, "git_info", return_value=mac_manifest["git"]
        ):
            code = GATE.finalize_macos_command(
                GATE.argparse.Namespace(
                    manifest=str(mac_manifest_path),
                    visual_review_attestation=GATE.MACOS_VISUAL_ATTESTATION,
                )
            )
        self.assertEqual(code, 0, output.getvalue())
        finalized = json.loads(mac_manifest_path.read_text(encoding="utf-8"))
        self.assertTrue(finalized["release_gate_eligible"])
        self.assertEqual(finalized["missing"], [])
        self.assertEqual(finalized["visual_review"]["status"], "passed")
        output = io.StringIO()
        with contextlib.redirect_stdout(output), mock.patch.object(
            GATE,
            "XMIND_WINDOWS_INSTALLER_SHA256",
            sha(self.xmind_installer),
        ):
            code = GATE.validate_command(
                GATE.argparse.Namespace(
                    macos_manifest=str(mac_manifest_path),
                    windows_manifest=str(self.manifest_path),
                )
            )
        self.assertEqual(code, 1)
        self.assertIn("reused across physical macOS and Windows", output.getvalue())

    def test_fake_ui_evidence_from_core_channel_fails(self) -> None:
        for row in self.manifest["native_ui_evidence"]["operations"].values():
            row["observed_via"] = "core-evaluation"
        failures = self.failures()
        self.assertTrue(any("expected constant" in failure or "not in" in failure for failure in failures))

    def test_native_evidence_file_must_match_manifest(self) -> None:
        recorded = json.loads(self.native_path.read_text())
        recorded["status"] = "failed"
        self.native_path.write_text(json.dumps(recorded), encoding="utf-8")
        self.manifest["native_ui_evidence"]["recorded_evidence"]["sha256"] = sha(
            self.native_path
        )
        failures = self.failures()
        self.assertTrue(
            any("native UI evidence record differs" in failure for failure in failures)
        )

    def test_failed_native_advanced_objects_fails(self) -> None:
        self.manifest["native_ui_evidence"]["operations"]["advanced_objects"][
            "status"
        ] = "failed"
        failures = self.failures()
        self.assertTrue(
            any("native UI operation advanced_objects did not pass" in failure for failure in failures)
        )

    def test_windows_xmind_installer_hash_mismatch_fails(self) -> None:
        self.manifest["xmind"]["installer"]["sha256"] = "f" * 64
        failures = self.failures()
        self.assertTrue(
            any("installer SHA-256 mismatch" in failure for failure in failures)
        )

    def test_windows_xmind_overlay_and_tab_restore_must_be_verified(self) -> None:
        self.manifest["xmind"]["quick_start_overlay_dismissed"] = False
        self.manifest["xmind"]["capture_session_restored"] = False
        for capture in self.manifest["captures"]:
            if capture["role"] == "xmind-readback":
                capture["xmind_session"]["restored"] = False
                capture["validation"]["window"]["overlays"]["passed"] = False
        failures = self.failures()
        joined = "\n".join(failures)
        self.assertIn("overlay was not dismissed", joined)
        self.assertIn("temporary readback tab was not restored", joined)
        self.assertIn("lacks verified overlay/session provenance", joined)

    def test_windows_xmind_build_is_not_the_macos_build(self) -> None:
        self.manifest["xmind"]["build"] = GATE.XMIND_MACOS_BUILD
        for capture in self.manifest["captures"]:
            if capture["role"] == "xmind-readback":
                capture["xmind_build"] = GATE.XMIND_MACOS_BUILD
        failures = self.failures()
        self.assertTrue(any("XMind version/build mismatch" in f for f in failures))

    def test_xmind_readback_cannot_satisfy_native_ui_evidence(self) -> None:
        self.manifest["native_ui_evidence"]["operations"]["open"]["capture_ids"] = [
            "xmind-capability"
        ]
        failures = self.failures()
        self.assertTrue(any("references non-UI capture" in f for f in failures))

    def test_release_manifest_is_audited_and_tampering_fails(self) -> None:
        evidence_root = self.root / "docs/acceptance/mindmap/windows-physical"
        evidence_root.mkdir(parents=True)
        audited_path = evidence_root / "release-manifest.json"
        audited_path.write_text(json.dumps(self.manifest), encoding="utf-8")
        self.assertIn(audited_path, GATE.evidence_manifest_paths(self.root))
        with mock.patch.object(
            GATE,
            "XMIND_WINDOWS_INSTALLER_SHA256",
            sha(self.xmind_installer),
        ):
            row, failures = GATE.audit_evidence_manifest(audited_path)
        self.assertTrue(row["passed"], failures)
        self.output_capability.write_bytes(b"tampered")
        with mock.patch.object(
            GATE,
            "XMIND_WINDOWS_INSTALLER_SHA256",
            sha(self.xmind_installer),
        ):
            row, failures = GATE.audit_evidence_manifest(audited_path)
        self.assertFalse(row["passed"])
        self.assertTrue(any("sha256 mismatch" in failure for failure in failures))


if __name__ == "__main__":
    unittest.main()
