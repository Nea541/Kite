import AppKit

/// Compatibility entry point for existing editor call sites. All document
/// loading, conflict detection, and persistence live in KiteCore and are
/// exposed through the shared independent preview/editor window.
@MainActor
final class TextEditorWindowController {
    static func open(path: String) throws {
        try KitePreviewWindowController.open(path: path, mode: .edit)
    }

    static func saveKeyWindow() {
        KitePreviewWindowController.saveKeyWindow()
    }

    static func showFindInKeyWindow(replace: Bool) {
        KitePreviewWindowController.showFindInKeyWindow(replace: replace)
    }
}