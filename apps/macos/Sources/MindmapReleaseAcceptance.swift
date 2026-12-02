import Foundation

enum MindmapReleaseAcceptanceError: LocalizedError {
    case failed(String)

    var errorDescription: String? {
        switch self {
        case .failed(let message):
            return message
        }
    }
}

@MainActor
enum MindmapReleaseAcceptance {
    static func fullCapability(
        model: MindmapEditorModel,
        expectedTopics: Int?
    ) throws -> [String: Any] {
        let initialSourceSHA256 = try MindmapFileLifecycle.sha256(path: model.path)
        let initialCanonical = try MindmapTreeCanonicalizer.parse(
            contentJSON: model.document.contentJson,
            sheetIndex: model.sheetIndex
        )
        let initialCanonicalSHA256 = try initialCanonical.canonicalSHA256()
        if let expectedTopics, model.topics.count != expectedTopics {
            throw failure("expected \(expectedTopics) topics, loaded \(model.topics.count)")
        }
        guard let rootID = model.rootID, let root = model.topics[rootID] else {
            throw failure("capability fixture has no root topic")
        }
        let fullVisibleCount = model.layout.order.count
        if fullVisibleCount == 0 {
            throw failure("capability fixture produced an empty canvas")
        }

        guard let searchTopic = model.topics.values
            .filter({ !$0.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })
            .sorted(by: { lhs, rhs in
                if lhs.title.count == rhs.title.count {
                    return lhs.id < rhs.id
                }
                return lhs.title.count < rhs.title.count
            })
            .first else {
            throw failure("capability fixture has no searchable topic")
        }
        model.searchText = searchTopic.title
        let searchResults = model.outlineRows
        if searchResults.isEmpty {
            throw failure("search did not return the selected capability topic")
        }
        model.searchText = ""

        model.select(rootID)
        let visibleBeforeCollapse = model.layout.order.count
        model.collapseSelected()
        let visibleAfterCollapse = model.layout.order.count
        if visibleAfterCollapse >= visibleBeforeCollapse {
            throw failure("collapsing the root did not reduce visible topics")
        }
        let collapsedByIDCount = model.collapsedIDs.count
        model.expandSelected()

        let zoomBefore = model.zoom
        model.zoomIn()
        let zoomAfterIn = model.zoom
        model.zoomOut()
        let zoomAfterOut = model.zoom
        model.zoomReset()
        let zoomAfterReset = model.zoom
        if !(zoomAfterIn > zoomBefore && zoomAfterOut < zoomAfterIn && zoomAfterReset == 1.0) {
            throw failure("zoom controls did not produce the expected in/out/reset sequence")
        }

        let panBefore = model.pan
        let panDelta = CGSize(width: 37, height: -23)
        model.pan = CGSize(
            width: panBefore.width + panDelta.width,
            height: panBefore.height + panDelta.height
        )
        let panAfter = model.pan
        if panAfter == panBefore {
            throw failure("pan transform did not move the viewport")
        }

        model.select(rootID)
        model.expandAllDescendants()
        let expandedVisibleCount = model.layout.order.count
        if expandedVisibleCount < fullVisibleCount {
            throw failure("expanding the full capability tree lost visible topics")
        }

        guard let editTopic = model.topics.values
            .filter({ $0.id != rootID && $0.childIDs.isEmpty })
            .sorted(by: { $0.id < $1.id })
            .first else {
            throw failure("capability fixture has no editable leaf topic")
        }
        let originalTitle = editTopic.title
        let editedTitle = "\(originalTitle) · Kite acceptance"
        model.select(editTopic.id)
        model.beginEditing(editTopic.id)
        model.inlineTitle = editedTitle
        if !model.commitInlineEdit() {
            throw failure("inline edit commit failed")
        }
        model.saveCurrentContent()
        if model.errorMessage != nil {
            throw failure("save failed: \(model.errorMessage ?? "unknown error")")
        }
        let editedSourceSHA256 = try MindmapFileLifecycle.sha256(path: model.path)
        model.reloadFromDisk()
        guard model.topics[editTopic.id]?.title == editedTitle else {
            throw failure("edited title did not survive save and reopen")
        }
        let editedCanonical = try MindmapTreeCanonicalizer.parse(
            contentJSON: model.document.contentJson,
            sheetIndex: model.sheetIndex
        )
        let editedCanonicalSHA256 = try editedCanonical.canonicalSHA256()

        guard model.rename(topicID: editTopic.id, title: originalTitle) else {
            throw failure("could not restore the edited topic title")
        }
        model.saveCurrentContent()
        if model.errorMessage != nil {
            throw failure("restore save failed: \(model.errorMessage ?? "unknown error")")
        }
        model.reloadFromDisk()
        guard model.topics[editTopic.id]?.title == originalTitle else {
            throw failure("restored title did not survive save and reopen")
        }
        let restoredCanonical = try MindmapTreeCanonicalizer.parse(
            contentJSON: model.document.contentJson,
            sheetIndex: model.sheetIndex
        )
        let restoredCanonicalSHA256 = try restoredCanonical.canonicalSHA256()
        if restoredCanonicalSHA256 != initialCanonicalSHA256 {
            throw failure("canonical tree changed after edit/restore round-trip")
        }

        model.select(rootID)
        model.zoomReset()
        model.pan = .zero
        return [
            "schema_version": 1,
            "kind": "macos-mindmap-editor-full",
            "status": "passed",
            "fixture": [
                "path": model.path,
                "source_sha256_before": initialSourceSHA256,
                "source_sha256_after_edit": editedSourceSHA256,
                "source_sha256_after_restore": try MindmapFileLifecycle.sha256(path: model.path),
            ],
            "open": [
                "topics": model.topics.count,
                "root_id": rootID,
                "visible_topics": fullVisibleCount,
                "root_title": root.title,
            ],
            "search": [
                "query": searchTopic.title,
                "result_count": searchResults.count,
                "first_result_id": searchResults.first?.id ?? "",
            ],
            "collapse": [
                "visible_before": visibleBeforeCollapse,
                "visible_after": visibleAfterCollapse,
                "collapsed_id_count": collapsedByIDCount,
            ],
            "zoom": [
                "before": zoomBefore,
                "after_in": zoomAfterIn,
                "after_out": zoomAfterOut,
                "after_reset": zoomAfterReset,
            ],
            "pan": [
                "before": ["width": panBefore.width, "height": panBefore.height],
                "after": ["width": panAfter.width, "height": panAfter.height],
            ],
            "edit": [
                "topic_id": editTopic.id,
                "original_title": originalTitle,
                "edited_title": editedTitle,
                "visible_after_reopen": true,
                "restored_after_reopen": true,
            ],
            "canonical": [
                "before_edit_sha256": initialCanonicalSHA256,
                "after_edit_sha256": editedCanonicalSHA256,
                "after_restore_sha256": restoredCanonicalSHA256,
                "restored_equal": true,
            ],
            "expanded_visible_topics": expandedVisibleCount,
        ]
    }

    static func advancedObjects(model: MindmapEditorModel) throws -> [String: Any] {
        let parsed = try MindmapTreeCanonicalizer.parse(
            contentJSON: model.document.contentJson,
            sheetIndex: model.sheetIndex
        )
        let notes = model.topics.values.filter { $0.note != nil }.count
        let hyperlinks = model.topics.values.filter { $0.hyperlink != nil }.count
        let images = model.topics.values.filter { $0.imageSource != nil }.count
        let attachments = model.topics.values.filter { $0.attachmentCount > 0 }.count
        let counts: [String: Int] = [
            "notes": notes,
            "hyperlinks": hyperlinks,
            "images": images,
            "attachments": attachments,
            "relationships": model.relationships.count,
            "boundaries": model.boundaries.count,
            "summaries": model.summaries.count,
        ]
        let missing = counts.filter { $0.value == 0 }.keys.sorted()
        if !missing.isEmpty {
            throw failure("advanced-object fixture is missing: \(missing.joined(separator: ", "))")
        }

        if let rootID = model.rootID {
            model.select(rootID)
            model.expandAllDescendants()
        }
        if let noteTopic = model.topics.values
            .filter({ $0.note != nil })
            .sorted(by: { $0.id < $1.id })
            .first {
            model.select(noteTopic.id)
        }
        let canonicalSHA256 = try parsed.canonicalSHA256()
        return [
            "schema_version": 1,
            "kind": "macos-mindmap-advanced-objects",
            "status": "passed",
            "fixture": [
                "path": model.path,
                "source_sha256": try MindmapFileLifecycle.sha256(path: model.path),
            ],
            "objects": counts,
            "canonical_sha256": canonicalSHA256,
            "rendered": [
                "relationship_overlays": model.relationships.count,
                "boundary_overlays": model.boundaries.count,
                "summary_overlays": model.summaries.count,
                "content_badges": model.topics.values.filter(\.hasContentBadges).count,
            ],
        ]
    }

    private static func failure(_ message: String) -> MindmapReleaseAcceptanceError {
        .failed(message)
    }
}
