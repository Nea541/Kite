import Foundation

struct MindmapInlineEditSession: Equatable {
    private(set) var editingID: String?
    private(set) var draft = ""

    var isEditing: Bool { editingID != nil }

    mutating func begin(id: String, title: String) {
        editingID = id
        draft = title
    }

    mutating func updateDraft(_ value: String) {
        guard editingID != nil else { return }
        draft = value
    }

    mutating func finish(committed: Bool) {
        guard committed else { return }
        editingID = nil
        draft = ""
    }

    mutating func cancel() {
        editingID = nil
        draft = ""
    }

    func requiresCommit(beforeSelecting targetID: String?) -> Bool {
        guard let editingID else { return false }
        return targetID != editingID
    }
}
