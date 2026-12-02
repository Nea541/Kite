# Mindmap release-gate fixtures

- `kite-mindmap-format-v1.xmind`: small marker/TODO/date/font/connector fixture.
- `low-confidence.txt`: TXT conversion warning fixture.
- `kite-mindmap-advanced-objects.xmind`: release-gate advanced-object fixture derived
  from the MIT-licensed `xmind-advanced-objects.xmind`. It adds a stable boundary,
  attachment collection, attachment topic and raw attachment entry while retaining
  the upstream note, hyperlink, image, relationship and summary objects.
- `kite-mindmap-advanced-objects.manifest.json`: SHA-256, entry count and required
  object counts.
- `release-canonical.json`: canonical UI-tree hashes shared by the Windows Rust
  and macOS Swift parsers.

Do not update these files without regenerating and reviewing the manifests,
canonical baseline and physical evidence.
