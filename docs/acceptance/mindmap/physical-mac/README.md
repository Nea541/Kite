# Historical physical-Mac capture claim (not current acceptance)

Status: **unverified historical evidence; `release_gate_eligible: false`.**

This directory contains self-reported captures dated 2026-11-29. They are kept
for forensic comparison, but the hardened evidence auditor does not accept them
as proof of the current physical-macOS release gate because:

- There is no schema-v2 capture manifest with live process/title, OCR,
  issue-marker, DPI, tool-version, and screenshot-uniqueness assertions.
- The directory has no independently reproduced clean XMind
  `27.01.05089` readback tied to both Kite-written release outputs.
- Fixture round-trip and `task-done` semantics do not establish visual parity
  for every marker, TODO, date, font, connector, note, hyperlink, relationship,
  boundary, or summary field.
- The committed `manifest.json` predates the hardened capture contract and
  remains non-eligible.

Historical host/XCUITest/capture claims are preserved in `manifest.json` and
`release-gate/evidence.json`, but those files now explicitly record
`acceptance_validated: false`. Do not cite this directory as a completed
physical-Mac or XMind `27.01.05089` gate.

A replacement must be collected on physical macOS with exact XMind
`27.01.05089`, a clean readback for both Kite-written outputs, and the hardened
manifest/OCR/hash contract.
