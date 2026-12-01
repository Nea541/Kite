import AppKit
import Darwin
import Foundation

@main
struct MindmapEditorLifecycleSmoke {
    static func main() {
        _ = NSApplication.shared
        var edit = MindmapInlineEditSession()
        edit.begin(id: "topic-a", title: "Original")
        guard edit.requiresCommit(beforeSelecting: "topic-b") else {
            fail("editing a different topic must commit before selection")
        }
        guard !edit.requiresCommit(beforeSelecting: "topic-a") else {
            fail("selecting the active edit target must not commit twice")
        }
        edit.updateDraft("Changed")
        edit.finish(committed: false)
        guard edit.editingID == "topic-a", edit.draft == "Changed" else {
            fail("failed commit must keep the inline editor and draft open")
        }
        edit.finish(committed: true)
        guard !edit.isEditing, edit.draft.isEmpty else {
            fail("successful commit must clear the inline editor session")
        }
        edit.begin(id: "topic-b", title: "Draft")
        edit.cancel()
        guard !edit.isEditing, edit.draft.isEmpty else {
            fail("cancel must clear the inline editor session")
        }

        let textView = NSTextView()
        let textField = NSTextField()
        let slider = NSSlider()
        let stepper = NSStepper()
        let datePicker = NSDatePicker()
        let scrollView = NSScrollView()
        let canvasSurface = NSView()
        let controls: [(String, NSResponder)] = [
            ("NSTextView", textView),
            ("NSTextField", textField),
            ("NSSlider", slider),
            ("NSStepper", stepper),
            ("NSDatePicker", datePicker),
            ("NSScrollView", scrollView),
        ]
        for (name, responder) in controls {
            guard MindmapShortcutRouting.controlsHaveFocus(firstResponder: responder) else {
                fail("\(name) must own topic-shortcut keys")
            }
        }
        guard MindmapShortcutRouting.allowsTopicShortcut(firstResponder: canvasSurface) else {
            fail("canvas surface must allow topic shortcuts")
        }
        guard MindmapShortcutRouting.allowsTopicShortcut(firstResponder: nil) else {
            fail("window-level first responder must allow topic shortcuts")
        }

        let compositionView = NSTextView(frame: NSRect(x: 0, y: 0, width: 240, height: 60))
        compositionView.allowsUndo = true
        compositionView.setMarkedText(
            "zhong",
            selectedRange: NSRange(location: 0, length: 5),
            replacementRange: NSRange(location: 0, length: 0)
        )
        guard compositionView.hasMarkedText(),
              !MindmapNativeTextPolicy.canApplyExternalText(compositionView),
              !MindmapNativeTextPolicy.canPublishDraft(compositionView) else {
            fail("marked IME text was not protected from external updates")
        }
        compositionView.insertText(
            "中",
            replacementRange: compositionView.markedRange()
        )
        guard !compositionView.hasMarkedText(),
              compositionView.string == "中",
              MindmapNativeTextPolicy.canApplyExternalText(compositionView) else {
            fail("IME composition commit did not produce committed native text")
        }
        compositionView.setMarkedText(
            "wen",
            selectedRange: NSRange(location: 0, length: 3),
            replacementRange: NSRange(location: (compositionView.string as NSString).length, length: 0)
        )
        compositionView.insertText("", replacementRange: compositionView.markedRange())
        guard !compositionView.hasMarkedText(), compositionView.string == "中" else {
            fail("IME composition cancel did not leave committed text intact")
        }

        print("Mindmap editor lifecycle/router smoke passed")
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap editor lifecycle/router smoke failed: \(message)\n".utf8))
        exit(1)
    }
}
