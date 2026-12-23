# Kite v0.6.100

This is a bootstrap stable release that supersedes `v0.6.99-preview.6` and repairs the one-time updater migration gap for clients that identify themselves as `0.6.99`.

The release is intentionally numbered `0.6.100` so it sorts above both the old stable-style `0.6.99` builds and `0.6.99-preview.6` in SemVer. Clients using the stable `/releases/latest` endpoint can now discover an installable update instead of reporting that `0.6.99` is already current.

## Highlights

- Publish the Preview 6 feature set as stable `0.6.100` with the full version baked into macOS and Windows packages.
- Allow Preview 5 and earlier clients, as well as locally packaged `0.6.99` builds, to discover and install a fixed client through the stable update channel.
- Allow Preview 6 clients to migrate to the stable channel because `0.6.100` is newer than `0.6.99-preview.6`.
- Preserve the Arke-style updater flow: periodic checks, automatic download and SHA-256 verification, install on quit or idle, and explicit install-and-restart controls.
- Preserve the Git history cache fix, GPUI/Windows parity work, Documents improvements, Mindmap updates, and all other changes shipped in Preview 6.

## Release readiness

The formal `v0.6.99` readiness audit remains blocked by the tracked capability-matrix rows and macOS UI-boundary debt documented in `docs/RELEASE_NOTES_v0.6.99.md`. This `v0.6.100` release is an explicit bootstrap stable release for repairing the updater channel migration; it does not claim that those capability-contract blockers are resolved.

- Windows: use `Kite-v0.6.100-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.100-macOS-arm64.zip` on Apple Silicon.

macOS parity: not required. Since `v0.6.99-preview.6`, only version metadata and release notes changed; all functional changes are already shared by the Preview 6 macOS and Windows builds.

## Verification

- Core library regression tests and updater fixtures pass.
- macOS and Windows cross-target Clippy checks pass with `-D warnings`.
- The released Windows package is built with `KITE_RELEASE_TAG=v0.6.100` and contains the matching version identity.
- The macOS bundle is built with `KITE_RELEASE_TAG=v0.6.100`; `KiteBuildVersion` and the packaged version are `0.6.100`.
- Both platform packages are checksum-verified before publication.

## Known limitations

- The formal `v0.6.99` stable readiness gate remains blocked by the tracked capability-contract and macOS UI-boundary business debt.
- The macOS archive is ad-hoc signed; Gatekeeper acceptance still requires manual verification on target hardware.
- Windows physical-device, native-dialog, context-menu, and drag/upload smoke still require validation on target hardware.
