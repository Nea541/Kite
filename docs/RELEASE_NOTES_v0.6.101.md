# Kite v0.6.101

This stable release rolls up the Windows GPUI, portable-device, and shared Core device/network work completed after `v0.6.100`.

## Windows GPUI and HIG polish

- Align the GPUI settings window and sidebar with Kite's current macOS visual system and Apple HIG hierarchy.
- Restore clickable titlebar tab controls and keep new-tab/close interactions responsive.
- Repair column-view focused and unfocused toolbar states so active sort headers no longer retain an incorrect focus pill, and inactive windows use secondary emphasis.
- Fix portable-device browsing in column view: MTP files now expose real size and modified metadata for sorting, preview text/images/documents through a bounded temporary cache, and show readable breadcrumbs, titles, and locations instead of raw Shell GUID paths.
- Filter mass-storage devices that Windows exposes through both WPD and a drive letter, and give genuine MTP/PTP devices stable readable identities.

## Shared Core: devices, network, and This PC

- Add `this_pc_list`, `devices_list`, and `network_inspect` Core API capabilities for GPUI, SwiftUI, `kite-cli`, and MCP.
- Add bounded SMB reachability probes so offline network locations fail quickly instead of waiting for the default SMB timeout, while preserving a grace window and a misjudged-server cache when Windows can still list a server.
- Resolve mapped-drive UNC targets and Explorer-style labels, reconnect remembered drives when needed, and enumerate server shares through `NetShareEnum`.
- Avoid querying network-drive space or optical media during device snapshots, and remove duplicate macOS internal `/System/Volumes/*` entries from This PC results.
- Keep device metadata, stable IDs, and friendly folder/share paths available to both UI and headless callers through the same Core contract.

## Compatibility

- Windows: full GPUI release package and standalone update asset.
- macOS: shared Rust Core update and version metadata refresh; no macOS SwiftUI source changes since `v0.6.100`.

macOS parity: not required for SwiftUI source; the macOS app is rebuilt with the updated shared Rust Core and `0.6.101` version metadata.

## Verification

- Shared Rust library suite: 640 passed, 0 failed, 11 ignored.
- Core API contract suite: 4 passed, including CLI/MCP registry parity and the committed contract snapshot.
- macOS SwiftUI/AppKit release build completed for `0.6.101`; bundle version keys and deep code signature verified.
- Windows x86_64 release build completed; the packaged `Kite.exe` reports `0.6.101`, and the standalone `Kite.exe` bootstrap asset reconstructs the executable payload exactly.
- The Windows ZIP and standalone asset include the pinned Kensaku CLI and daemon sidecars.

## Known limitations

- The formal release-readiness audit remains blocked by the tracked release-blocking capability-contract and macOS UI-boundary debt documented in the repository.
- Physical Windows validation of MTP devices, SMB servers, native dialogs, and drag/drop remains environment-specific and should be rechecked on target hardware.
- The macOS archive is ad-hoc signed; Gatekeeper acceptance still requires verification on target hardware.

## Install

- Windows: use `Kite-v0.6.101-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.101-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
