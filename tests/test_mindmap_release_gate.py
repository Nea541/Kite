#!/usr/bin/env python3
from __future__ import annotations

import copy
import hashlib
import importlib.util
import json
import contextlib
import io
import struct
import tempfile
import unittest
from unittest import mock
import zipfile
from datetime import datetime, timezone
from pathlib import Path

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
                "xmind_version": GATE.XMIND_VERSION,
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
                "xmind_version": GATE.XMIND_VERSION,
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
                "quick_start_overlay_dismissed": True,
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
        return GATE.validate_manifest(self.manifest_path, "physical-windows")["failures"]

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
        with mock.patch.object(GATE, "XMIND_WINDOWS_SHA256", expected_hash):
            evidence = GATE.windows_xmind_evidence(
                self.xmind_exe,
                version=GATE.XMIND_VERSION,
                build=GATE.XMIND_WINDOWS_BUILD,
                readbacks=[],
            )
        self.assertEqual(evidence["build"], "202611160719")
        self.assertEqual(evidence["executable"]["sha256"], expected_hash)
        self.assertEqual(GATE.XMIND_MACOS_BUILD, "2026111606400")
        with self.assertRaisesRegex(RuntimeError, "version/build"):
            GATE.windows_xmind_evidence(
                self.xmind_exe,
                version=GATE.XMIND_VERSION,
                build=GATE.XMIND_MACOS_BUILD,
                readbacks=[],
            )
        with mock.patch.object(GATE, "XMIND_WINDOWS_SHA256", "0" * 64):
            with self.assertRaisesRegex(RuntimeError, "executable SHA-256 mismatch"):
                GATE.windows_xmind_evidence(
                    self.xmind_exe,
                    version=GATE.XMIND_VERSION,
                    build=GATE.XMIND_WINDOWS_BUILD,
                    readbacks=[],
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
        for capture in mac_manifest["captures"]:
            capture["platform"] = "macOS"
            if capture["role"] == "xmind-readback":
                capture["xmind_executable_sha256"] = GATE.XMIND_APP_SHA256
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
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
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

    def test_release_manifest_is_audited_and_tampering_fails(self) -> None:
        evidence_root = self.root / "docs/acceptance/mindmap/windows-physical"
        evidence_root.mkdir(parents=True)
        audited_path = evidence_root / "release-manifest.json"
        audited_path.write_text(json.dumps(self.manifest), encoding="utf-8")
        self.assertIn(audited_path, GATE.evidence_manifest_paths(self.root))
        row, failures = GATE.audit_evidence_manifest(audited_path)
        self.assertTrue(row["passed"], failures)
        self.output_capability.write_bytes(b"tampered")
        row, failures = GATE.audit_evidence_manifest(audited_path)
        self.assertFalse(row["passed"])
        self.assertTrue(any("sha256 mismatch" in failure for failure in failures))


if __name__ == "__main__":
    unittest.main()
