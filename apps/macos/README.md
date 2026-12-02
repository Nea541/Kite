# Kite macOS

Kite macOS uses SwiftUI for the application shell and AppKit for native file-system integration.

The Rust `kite_core` library provides file listing, sorting, device discovery, VCS state, indexed content search, and typed UniFFI records.
The Swift application does not embed GPUI.
The macOS 26 build uses Liquid Glass for the navigation shell, tab rail, sidebar, selection lens, preview pane, and status bar.
macOS 13 through 15 use a native material fallback.

## Build

macOS needs stable Rust, Xcode 26 or newer, and Xcode Command Line Tools.
The deployment target is macOS 13.

GitHub Actions does not run macOS builds. A local build is the required verification.

Run the complete local verification with:

```bash
bash apps/macos/verify.sh
```

The script checks formatting, runs core tests, runs Clippy, runs the macOS smoke tests, and builds the release application.

To build only the application, run:

```bash
bash apps/macos/build.sh
```

The build script creates `apps/macos/build/Kite.app`.

## Current native coverage

- SwiftUI column browser.
- Column multi-selection with range and toggle selection.
- Independent global search window for file names or indexed file content.
- Independent XMind-compatible Mindmap editor window backed by the Rust core.
- Independent multi-tab preview/editor window for images, text, code, and Markdown, with Core-backed save conflict protection.
- Mindmap entry points in the main toolbar, File menu, `.xmind` context menu, and file double-click.
- Mindmap outline search, inline node editing, keyboard tree operations, and undo/redo.
- Mindmap graph/connector styles, markers, TODO completion, date insertion, and font/node formatting.
- Document import preview for Markdown, DOCX, TXT, HTML, and OPML into new `.xmind` files.
- Current-folder, favorite-folder, local-disk, and root-disk scopes in both search modes.
- Ranked name results with collapsible duplicate locations.
- Content results with line context and highlighted matches.
- `Command+Shift+F` opens the global search window.
- Search scopes: current folder, favorites, local disks, and the root disk.
- Configurable detail columns and persisted column-width presets.
- SwiftUI tab rail with new, close, and switch commands.
- Tab and directory restoration on app relaunch.
- One breadcrumb and path-entry control with Command+L focus and Command+Up parent navigation.
- Sidebar for standard locations, favorites, Rust-enumerated volumes, and a settings window entry.
- Sidebar context menus for opening locations, revealing them in Finder, and showing Finder info.
- Toolbar and context-menu favorite controls.
- macOS 26 Liquid Glass surfaces, controls, and selected rows.
- Automatic horizontal positioning of the active directory column.
- macOS 13 through 15 material fallback.
- Native settings window with General, Appearance, Layout, File Handling, Updates, and About panes.
- AppKit workspace actions.
- One canonical Rust-composed plan for file, directory, and search-result context menus.
- Context-menu providers declare actions only; grouping, ordering, visibility, risk, and native fallback are centralized.
- ZIP and TAR.GZ compression and extraction.
- LaunchServices folder-opener selection.
- Folder open requests from Finder or other apps.
- Finder reveal requests for the current user file viewer.
- AppKit sharing service picker.
- Quick Look panel.
- File and folder drag and drop with Finder integration.
- macOS pasteboard.
- macOS Trash API.
- Git remote management, Fetch, merge/rebase/ff-only Pull, push preview, and force-with-lease.
- Cancellable full and shallow Git clone with incomplete-directory cleanup confirmation.
- Git repository initialization and optional 15-minute background Fetch.
- UniFFI-generated Swift bindings.
- ScreenCaptureKit-backed display/window capture through the Core capability bridge.
- System-level frozen-frame capture overlay with window highlighting, display switching, magnifier, coordinates, and eight-direction selection.
- Dedicated Kite capture editor with Core-backed annotations, OCR selection/copy/TXT export, clipboard, save, and `NSSharingServicePicker` routing.
- Menu bar capture entry and a minimal Carbon global shortcut.

Capture and Preview/Edit entries above are source coverage in this checkout. ScreenCaptureKit, Vision OCR, NSSharingServicePicker, Carbon shortcuts, Accessibility-driven long capture, and the independent Preview/Edit window still require a macOS 13+ / Xcode 26 build plus TCC and runtime acceptance. See [Capture / Preview 双平台验收](../../docs/architecture/capture-acceptance.md).

## Default file viewer

macOS 13 through 15 can set Kite as the `public.folder` handler.
macOS 26 and later keeps Finder as the folder handler.
Kite writes the supported global `NSFileViewer` preference on every supported release.
Kite handles `misc/mvis` and `FNDR/show` Apple Events for reveal requests.

## UI structure

- `ContentView.swift`: window shell, tab rail, breadcrumb toolbar, and status bar.
- `KiteSidebar.swift`: locations, favorites, and volumes.
- `KiteColumnBrowser.swift`: column cards, file rows, and search result views.
- `KiteGlobalSearchWindow.swift`: separate global search window.
- `KiteMindmapWindow.swift`: industrial canvas, topic inspector, and Rust-backed XMind edits.
- `KiteGitClientWindow.swift`: repository-scoped Git client shell, session, and shortcuts.
- `Sources/CaptureUI`: Capture Core client, overlay, editor, menu-bar entry, and global shortcut.
- `Sources/CaptureBackend` + `CaptureCLI`: headless ScreenCaptureKit helper used by the Rust Core.
- `KitePreviewPane.swift`: Quick Look preview, actions, and metadata.
- `KitePreviewWindow.swift`: shared independent preview/editor window, document tabs, Markdown modes, image zoom, and dirty-close handling.
- `GlassSurface.swift`: Liquid Glass components, fallback materials, and the Kite backdrop.

All filesystem, sorting, VCS, volume, session, and file-operation logic stays in the Rust `kite_core` library.
