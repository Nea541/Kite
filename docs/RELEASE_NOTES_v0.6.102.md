# Kite v0.6.102

This stable release aligns Kite's updater with Arke's quiet-update workflow and folds in the update-discovery resilience fixes completed after `v0.6.101`.

## Updater route and channel controls

- Add an updater-only **Download route** setting on Windows GPUI and macOS SwiftUI: an `https://` mirror prefix or a `host:port` HTTP proxy.
- Apply the configured route consistently to Release API checks, Release page and Atom fallbacks, `SHA256SUMS.txt` discovery, artifact downloads, Range resume requests, and integrity retries.
- Try the configured route first and fall back to GitHub directly when the route fails or returns bytes that fail size/SHA-256 validation. Settings shows the route used or the explicit fallback reason instead of switching silently.
- Add **Update channel** selection: follow the current build, stable, or preview. Changing the channel triggers a fresh check through the shared Core API.
- Persist update channel, download route, and last-check time in Settings.

## Update resilience

- Add API rate-limit fallbacks for stable and preview channels: use the fixed Release page or Releases Atom feed when GitHub returns `403`/`429`, then read the matching asset digest from `SHA256SUMS.txt` without probing the download CDN during update checks.
- Continue falling back when an API response is present but its asset metadata is unusable.
- Support the canonical `Kite-<tag>-windows-x64.zip` name when deriving assets from the Releases feed.
- Treat fallback `size: 0` as unknown and use the authoritative transfer length plus mandatory SHA-256 verification at download time.

## Automatic update behavior

- Persist last-check time and enforce a minimum 50-minute interval while retaining the hourly background timer.
- Detect metered, roaming, or over-limit connections on Windows. Pause automatic downloads on those connections, keep manual download available, and resume automatically on a later non-metered check.
- Retry failed automatic downloads after 1 minute, 10 minutes, and 1 hour, for up to four attempts, then fall back to the manual download flow.
- Run updater download workers at low priority so checks and transfers do not compete with foreground work.
- Preserve automatic install at quit or after the idle window, and keep explicit "Restart to update" available.

## Compatibility

- Windows: full GPUI release package, standalone update bootstrap `Kite.exe`, and version-pinned release asset.
- macOS: rebuilt SwiftUI/AppKit app with the updated shared Rust Core and version metadata.
- Existing stable and preview update URLs and SHA-256 artifact identity rules remain compatible.

## Verification

- Shared Rust library suite: 647 passed, 0 failed, 11 ignored.
- Updater integration suite: 20 passed, covering route success, route fallback, page/feed/checksum routing, integrity retry, resume, verification, and install identity.
- Settings integration suite: 14 passed, including channel, route, and last-check persistence.
- Rust Clippy passed for the core library, GPUI production target, and Windows x86_64 production target.
- macOS Debug app build and Swift capability-client smoke passed before the release build; release bundle version and code signature are verified before upload.
- Windows x86_64 release package is built by the repository's Windows CI using the pinned release tag.

## Known limitations

- The formal release-readiness audit remains blocked by the repository's tracked release-blocking capability-contract and macOS UI-boundary debt, as documented in the previous release.
- Custom HTTPS mirrors are explicitly user-trusted transports. Kite validates canonical asset URLs and SHA-256, but this release does not yet add Arke's separate release-signature scheme, so users should only configure a mirror they trust.
- The full local GPUI test binary was not runnable on the macOS release host because `rustc` terminated with SIGBUS/stack overflow while expanding test-only macros; production macOS/Windows targets, Core tests, and Windows CI cover the shipped binaries.
- The macOS archive is ad-hoc signed; Gatekeeper acceptance still requires verification on target hardware.

## Install

- Windows: use `Kite-v0.6.102-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.102-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
