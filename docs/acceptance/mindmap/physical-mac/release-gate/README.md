# Historical physical-macOS release-gate claim (not accepted)

Status: **unverified; not release-gate eligible.**

`evidence.json` and the PNGs in this directory are historical self-reported
artifacts. They may be useful for investigation, but they do not satisfy the
current acceptance contract:

- `release_gate_eligible` is `false`.
- `acceptance_validated` is `false`.
- The XMind `27.01.05089` claim has not been re-verified by the hardened capture
  flow.
- The clean readbacks are not tied to both Kite-written release outputs with
  OCR/issue-marker assertions and schema-v2 evidence.
- Physical Windows evidence is absent.
- Cross-platform canonical equality remains open.
- Human visual review of every marker, TODO, date, font, connector, note,
  hyperlink, relationship, boundary, and summary remains open.

Do not close #299 or describe Mindmap as XMind 1:1 complete from this directory.

For the current collector and required physical run, use
`docs/acceptance/mindmap/physical-mac/README.md`. The collector now launches
the pinned XMind app itself, requires live window/OCR/pixel provenance, binds
each readback to the exact Kite-written output hash, and requires the explicit
human visual-review attestation.
