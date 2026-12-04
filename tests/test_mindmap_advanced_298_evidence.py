#!/usr/bin/env python3
from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = REPO_ROOT / "scripts/acceptance/mindmap_advanced_298_evidence.py"
SPEC = importlib.util.spec_from_file_location("mindmap_advanced_298_evidence", MODULE_PATH)
assert SPEC and SPEC.loader
EVIDENCE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(EVIDENCE)


class AdvancedEvidenceDriverTests(unittest.TestCase):
    def test_advanced_test_command_targets_dedicated_integration_suites(self) -> None:
        self.assertEqual(
            EVIDENCE.advanced_test_command(),
            [
                "cargo",
                "test",
                "--locked",
                "--offline",
                "--test",
                "mindmap_advanced_objects",
                "--test",
                "mindmap_advanced_objects_ui",
                "--",
                "--test-threads=1",
            ],
        )

    def test_external_inputs_and_outputs_have_portable_absolute_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            parent = Path(temporary)
            root = parent / "worktree"
            outside = parent / "shared-target"
            root.mkdir()
            outside.mkdir()
            binary = outside / "kite-explorer.exe"
            binary.write_bytes(b"binary")

            self.assertEqual(
                EVIDENCE.portable_path(root, outside),
                outside.resolve().as_posix(),
            )
            self.assertEqual(
                EVIDENCE.file_evidence(root, [binary]),
                [
                    {
                        "path": binary.resolve().as_posix(),
                        "sha256": EVIDENCE.sha256_file(binary),
                        "bytes": 6,
                    }
                ],
            )

    def test_acceptance_environment_sets_windows_gpui_test_profile(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with mock.patch.dict(
                EVIDENCE.os.environ,
                {
                    "CARGO_PROFILE_TEST_DEBUG": "1",
                    "CARGO_PROFILE_TEST_OPT_LEVEL": "1",
                    "CARGO_INCREMENTAL": "1",
                    "RUST_MIN_STACK": "1",
                },
                clear=False,
            ):
                env = EVIDENCE.acceptance_environment(root)

            self.assertEqual(env["TEMP"], str(root / "target" / "tmp"))
            self.assertEqual(env["TMP"], env["TEMP"])
            self.assertEqual(env["CARGO_PROFILE_TEST_DEBUG"], "0")
            self.assertEqual(env["CARGO_PROFILE_TEST_OPT_LEVEL"], "0")
            self.assertEqual(env["CARGO_INCREMENTAL"], "0")
            self.assertEqual(env["RUST_MIN_STACK"], "134217728")


if __name__ == "__main__":
    unittest.main()
