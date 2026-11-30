import AppKit

enum MindmapShortcutRouting {
    /// Topic shortcuts are allowed only when AppKit focus is on the canvas/window
    /// surface, not on a native or SwiftUI-backed field/control in the responder chain.
    static func allowsTopicShortcut(firstResponder: NSResponder?) -> Bool {
        guard let firstResponder else { return true }
        if firstResponder is NSWindow { return true }
        if firstResponder is NSTextView { return false }
        if firstResponder is NSTextField { return false }
        if firstResponder is NSControl { return false }
        if firstResponder is NSScrollView { return false }
        if firstResponder is NSCollectionView { return false }
        if firstResponder is NSTableView { return false }
        if firstResponder is NSTabView { return false }
        return true
    }

    static func controlsHaveFocus(firstResponder: NSResponder?) -> Bool {
        !allowsTopicShortcut(firstResponder: firstResponder)
    }
}
