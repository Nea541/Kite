import AppKit
import SwiftUI

enum MindmapNativeTextPolicy {
    static func canApplyExternalText(_ textView: NSTextView) -> Bool {
        !textView.hasMarkedText()
    }

    static func canPublishDraft(_ textView: NSTextView) -> Bool {
        !textView.hasMarkedText()
    }
}

/// Native AppKit text input used by the canvas overlay. The NSTextView keeps
/// macOS input methods, marked text, selection, undo and multi-line editing on
/// the platform path instead of emulating them inside the SwiftUI canvas.
struct MindmapNativeTextView: NSViewRepresentable {
    @Binding var text: String
    let focused: FocusState<Bool>.Binding
    let fontSize: CGFloat
    let fontWeight: String?
    let italic: Bool
    let underline: Bool
    let strike: Bool
    let textColorHex: String?
    let onCommit: () -> Void
    let onCancel: () -> Void

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSScrollView()
        scrollView.drawsBackground = false
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.borderType = .noBorder

        let textView = NSTextView(frame: NSRect(x: 0, y: 0, width: 320, height: 80))
        textView.delegate = context.coordinator
        textView.isRichText = false
        textView.importsGraphics = false
        textView.allowsUndo = true
        textView.drawsBackground = false
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.isContinuousSpellCheckingEnabled = true
        textView.textContainerInset = NSSize(width: 6, height: 5)
        textView.textContainer?.widthTracksTextView = true
        textView.textContainer?.containerSize = NSSize(
            width: CGFloat.greatestFiniteMagnitude,
            height: CGFloat.greatestFiniteMagnitude
        )
        textView.textContainer?.lineFragmentPadding = 0
        textView.string = text
        scrollView.documentView = textView
        context.coordinator.textView = textView
        context.coordinator.scrollView = scrollView
        applyStyle(to: textView)
        sizeTextView(textView, in: scrollView)
        focus(textView)
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        guard let textView = scrollView.documentView as? NSTextView else { return }
        context.coordinator.parent = self
        context.coordinator.scrollView = scrollView
        let canApplyExternalText = MindmapNativeTextPolicy.canApplyExternalText(textView)
        if canApplyExternalText {
            if !context.coordinator.isUpdating, textView.string != text {
                textView.string = text
            }
            applyStyle(to: textView)
        }
        context.coordinator.isUpdating = false
        sizeTextView(textView, in: scrollView)
        if focused.wrappedValue {
            focus(textView)
        }
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(parent: self)
    }

    private func applyStyle(to textView: NSTextView) {
        let size = max(10, min(36, fontSize))
        var font = NSFont.systemFont(ofSize: size, weight: weight)
        if italic {
            font = NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask)
        }
        var attributes: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: color(textColorHex) ?? NSColor(calibratedWhite: 0.12, alpha: 1),
        ]
        if underline {
            attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue
        }
        if strike {
            attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
        }
        textView.typingAttributes = attributes
        textView.defaultParagraphStyle = {
            let paragraph = NSMutableParagraphStyle()
            paragraph.lineSpacing = 2
            paragraph.lineBreakMode = .byWordWrapping
            return paragraph
        }()
        if !textView.string.isEmpty {
            let range = NSRange(location: 0, length: (textView.string as NSString).length)
            textView.textStorage?.setAttributes(attributes, range: range)
        }
    }

    private func sizeTextView(_ textView: NSTextView, in scrollView: NSScrollView) {
        let contentSize = scrollView.contentSize
        guard contentSize.width > 1, contentSize.height > 1 else { return }
        textView.setFrameSize(
            NSSize(
                width: contentSize.width,
                height: max(contentSize.height, intrinsicTextHeight(textView))
            )
        )
    }

    private func intrinsicTextHeight(_ textView: NSTextView) -> CGFloat {
        guard let layoutManager = textView.layoutManager,
              let container = textView.textContainer else {
            return 40
        }
        layoutManager.ensureLayout(for: container)
        let used = layoutManager.usedRect(for: container).height
        return max(40, ceil(used + textView.textContainerInset.height * 2))
    }

    private var weight: NSFont.Weight {
        switch fontWeight?.lowercased() {
        case "bold", "700", "800", "900": return .bold
        case "600", "semibold": return .semibold
        case "500", "medium": return .medium
        case "300", "light": return .light
        default: return .medium
        }
    }

    private func focus(_ textView: NSTextView) {
        guard textView.window != nil else { return }
        if textView.window?.firstResponder !== textView {
            textView.window?.makeFirstResponder(textView)
        }
    }

    private func color(_ hex: String?) -> NSColor? {
        guard let hex else { return nil }
        let value = hex.trimmingCharacters(in: CharacterSet(charactersIn: "#")).uppercased()
        guard value.count == 6, let raw = UInt64(value, radix: 16) else { return nil }
        return NSColor(
            calibratedRed: CGFloat((raw >> 16) & 0xFF) / 255,
            green: CGFloat((raw >> 8) & 0xFF) / 255,
            blue: CGFloat(raw & 0xFF) / 255,
            alpha: 1
        )
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: MindmapNativeTextView
        weak var textView: NSTextView?
        weak var scrollView: NSScrollView?
        var isUpdating = false

        init(parent: MindmapNativeTextView) {
            self.parent = parent
        }

        func textDidChange(_ notification: Notification) {
            guard let textView,
                  !isUpdating,
                  MindmapNativeTextPolicy.canPublishDraft(textView) else {
                return
            }
            isUpdating = true
            parent.text = textView.string
            if let scrollView {
                scrollView.documentView?.setFrameSize(
                    NSSize(
                        width: max(1, scrollView.contentSize.width),
                        height: max(scrollView.contentSize.height, textView.frame.height)
                    )
                )
            }
        }

        func textView(_ textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
            if commandSelector == #selector(NSResponder.insertNewline(_:)) {
                if NSEvent.modifierFlags.contains(.shift) {
                    textView.insertNewlineIgnoringFieldEditor(nil)
                } else {
                    parent.onCommit()
                }
                return true
            }
            if commandSelector == #selector(NSResponder.cancelOperation(_:)) {
                parent.onCancel()
                return true
            }
            return false
        }
    }
}
