# macOS Mindmap acceptance captures

These images were captured by the `Mindmap macOS parity` workflow with the app's programmatic acceptance launch path. The runner is a GitHub-hosted macOS 26 arm64 VM, not physical hardware. The workflow records either `screencapture` or the `NSView.cacheDisplay` fallback in its generated manifest; this snapshot records `screencapture` for all three captures.

The captures show the real SwiftUI editor, Markdown conversion preview, and low-confidence TXT preview. They are platform rendering evidence and do not replace the physical-Mac release gate. Physical hardware evidence is recorded in `../physical-mac/README.md`.
