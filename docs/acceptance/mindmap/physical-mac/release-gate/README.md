# Physical macOS release-gate partial evidence

This directory contains real, hash-recorded evidence collected on the physical
Mac described by `evidence.json`.

## Verified here

- Rust Core accepted both release fixtures through the executable acceptance CLI.
- The 3,019-topic capability fixture opened, searched, collapsed/expanded,
  changed zoom and pan transforms, edited a leaf, saved, reopened and restored
  the canonical tree.
- Advanced-object fixture counts: notes, hyperlinks, images, attachments,
  relationship, boundary and summary are all non-zero.
- XMind `27.01.05089` build `2026111606400` opened both fixtures. The committed
  PNGs are clean window captures with the quick-start overlay excluded.

## Not proven here

- The new SwiftUI `editor-full` and `editor-advanced` report scenarios were not
  executed in this collection window.
- Physical Windows evidence is absent.
- Cross-platform canonical equality therefore remains open.
- Human visual review of every marker, TODO, date, font, connector, boundary,
  relationship and summary field remains open.

`release_gate_eligible` is intentionally `false`. Do not close #299 from this
directory alone.
