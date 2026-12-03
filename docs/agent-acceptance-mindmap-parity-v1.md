# Mindmap acceptance evidence audit (#293/#299)

Status: **gate open; not XMind 1:1 complete**.

This document replaces the previous completion claim. It records what the
repository can and cannot prove after hardening the screenshot evidence chain.

## Current machine identity

The local Windows XMind package is:

- File version: `27.1.5088.202611110744`
- Normalized release: `27.01.05088`
- Executable SHA-256:
  `70f85e013d5cc6b8a2689ff753338dfc10afee2982256aa04b08efcf8b106ded`

The release gate requires exactly `27.01.05089`. The required version/build is
therefore **not present on this machine**, and no evidence produced here may be
described as an XMind `27.01.05089` pass.

## What the historical Windows screenshots prove

`docs/acceptance/mindmap/v1/` contains four historical captures. They are useful
for visual diagnosis only:

- The generator checked only a small foreground/color ratio.
- The XMind image is from `27.01.05088`, not `27.01.05089`.
- The XMind quick-start overlay is visible over the canvas.
- The old manifest predates git/feature/binary/tool/DPI/OCR fields.
- It has no issue-specific OCR marker, unique-hash assertion, or live XMind
  process/version binding.

The legacy manifest now explicitly records `acceptance_validated: false` and
top-level `validation.passed: false`.

## Core coverage versus UI coverage

Rust Core tests and fixtures cover important serialization behavior, including
round-trip preservation and non-zero advanced-object counts for notes,
hyperlinks, images, attachments, relationships, boundaries, and summaries.

That is not the same as physical Windows acceptance. The Windows editor implements
Inspector surfaces for relationships, boundaries, summaries, notes, hyperlinks,
image references and attachments, with automated Core/model/controller coverage.
That coverage proves implementation behavior only. Physical interaction and clean
XMind `27.01.05089` visual readback remain unverified and are required before
release-gate closure.

## Hardened screenshot contract

`scripts/acceptance/mindmap_screenshots.py` now writes a schema-v2 manifest with
separate diagnostic and acceptance classes. Acceptance requires all of:

- Physical capture class and exact physical-hardware attestation.
- Live, observed Kite/XMind windows; prebuilt images are diagnostic-only.
- Minimum dimensions, aspect ratio, foreground/edge/variance/color checks.
- OCR of expected fixture titles and issue-specific markers, with hash-recorded
  text sidecars.
- Unique screenshot hashes and manifest/file hash agreement.
- Artifact-relative capture and OCR paths only; absolute paths, `..`, and
  resolve-time directory escapes are rejected.
- Capture IDs are bound back to repository expectations for role, mode,
  fixture, artifact role, minimum dimensions, title terms, and OCR terms. The
  validator ignores manifest-supplied thresholds, OCR terms, and
  `acceptance_passed`; acceptance is recomputed from files and expectations.
- Git commit/dirty state, cargo features, Kite binary SHA-256, script/fixture
  hashes, OS/DPI/scale/theme, tool versions, timestamps, and XMind identity.
- Both Kite-written capability and advanced-object outputs plus their XMind
  readbacks.
- Exact XMind `27.01.05089` version match.
- Replace-with-backup publication; a failed acceptance run is written to a
  sibling `*.rejected-*` directory and cannot overwrite older evidence. If the
  process is interrupted between moves, the retained `*.backup-*` directory is
  restored on the next run or can be recovered manually.
- A clean git worktree (`working_tree_dirty=false`) at the captured commit.
- Exact detected XMind version/build matching the platform: macOS
  `27.01.05089` / `2026111606400`; Windows `27.01.05089` / `202611160719`.
  Declared values never substitute for missing detection.
- Repository-pinned XMind artifacts: macOS app `104accf2...4c5369`, Windows
  executable `f7ce67bb...72926e5`, and Windows signed installer
  `4aa219de...b21050c`. Full paths and hashes are in the acceptance README.

## Evidence-tooling verification

Run these reproducible checks on the review checkout. They validate the
collector and release gate only; they do not prove physical-machine XMind
acceptance. Results belong to the review run log and are not asserted as a
historical completion claim by this document.

```text
python -m unittest tests.test_mindmap_screenshots -v
python tests/test_mindmap_release_gate.py
python scripts/acceptance/mindmap_release_gate.py audit
python scripts/acceptance/mindmap_screenshots.py --skip-kite --skip-xmind
```

The final command must exit non-zero and write a rejected manifest with zero
captures when no evidence was collected.

## Remaining un-forgeable gates

1. Run on physical Windows hardware, not a VM or hosted runner.
2. Install XMind `27.01.05089` and verify its exact executable hash/version.
3. Produce clean, unobstructed XMind readbacks of both Kite-written outputs.
4. Provide native GPUI interaction evidence for the implemented operations.
5. Run the equivalent physical macOS collection with a clean XMind
   `27.01.05089` readback.
6. Obtain cross-platform canonical equality from both physical manifests.
7. Complete human visual review, with no partial-success labels.

Until those gates pass, `release_gate_eligible` must remain `false`.
