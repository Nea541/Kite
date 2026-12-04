import Darwin
import Foundation

@main
struct MindmapTreeParitySmoke {
    static func main() throws {
        guard CommandLine.arguments.count == 2 else {
            fail("usage: MindmapTreeParitySmoke <repository-root>")
        }
        let repositoryRoot = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
        let fixtureRoot = repositoryRoot
            .appendingPathComponent("tests/fixtures/mindmap/ui-tree-parity", isDirectory: true)
        let content = try String(
            contentsOf: fixtureRoot.appendingPathComponent("content.json"),
            encoding: .utf8
        )
        let parsed = try MindmapTreeCanonicalizer.parse(contentJSON: content)
        let actual = try parsed.canonicalJSONData()
        let expectedData = try Data(
            contentsOf: fixtureRoot.appendingPathComponent("expected.canonical.json")
        )
        let expectedObject = try JSONSerialization.jsonObject(with: expectedData)
        let expected = try MindmapCanonicalJSONWriter.compactData(expectedObject)
        guard actual == expected else {
            fail("macOS UI parser canonical JSON differs from the committed Windows/macOS golden")
        }

        let expectedHash = try String(
            contentsOf: fixtureRoot.appendingPathComponent("expected.canonical.sha256"),
            encoding: .utf8
        ).trimmingCharacters(in: .whitespacesAndNewlines)
        let actualHash = try parsed.canonicalSHA256()
        guard actualHash == expectedHash else {
            fail("macOS UI parser canonical SHA-256 differs from the committed golden")
        }

        guard parsed.structure == "logic-right" else {
            fail("structure fallback drifted: \(parsed.structure)")
        }
        guard parsed.topics["alpha"]?.opaqueMarkerCount == 2 else {
            fail("opaque marker count drifted")
        }
        guard parsed.topics["empty-title"]?.title == "未命名主题" else {
            fail("empty title fallback drifted")
        }
        guard parsed.topics["alpha"]?.markers.map(\.id) == [
            "priority-1", "flag-red", "future-marker",
        ] else {
            fail("marker order or unknown marker retention drifted")
        }
        guard let task = parsed.topics["modern-task"]?.task else {
            fail("modern XMind 27.1 task fields were not parsed")
        }
        guard task.effectiveStatus == "done",
              task.effectiveProgress == 1.0,
              task.legacyStatus == "not-started",
              task.hasConflict,
              task.taskStartDate == "2026-11-27",
              task.taskDueDate == "2026-11-30" else {
            fail("modern task precedence or conflict normalization drifted")
        }
        guard parsed.topics["modern-task"]?.isComplete == true,
              parsed.topics["modern-task"]?.hasTodo == true,
              task.effectiveTaskMarkerID == "task-done" else {
            fail("modern done state must drive completion and the effective task control")
        }
        guard let stringProgressTask = parsed.topics["task-string-progress"]?.task,
              stringProgressTask.effectiveStatus == "paused",
              stringProgressTask.effectiveProgress == 0.5,
              stringProgressTask.todoProgress == 0.5 else {
            fail("string percentage task progress normalization drifted")
        }

        let whitespaceTitle = """
        [{
          "id": "sheet-whitespace",
          "rootTopic": {
            "id": "root-whitespace",
            "title": "Root",
            "children": {"attached": [{ "id": "padded-title", "title": " note" }]}
          }
        }]
        """
        let paddedTitle = try MindmapTreeCanonicalizer.parse(contentJSON: whitespaceTitle)
        guard paddedTitle.topics["padded-title"]?.title == " note" else {
            fail("canonical topic titles must preserve leading/trailing whitespace")
        }

        let multiSheet = """
        [{
          "id": "sheet-a",
          "title": "Overview",
          "rootTopic": {
            "id": "root-a",
            "title": "A",
            "children": {
              "attached": [{"id": "attached-a", "title": "Attached A"}],
              "detached": [{
                "id": "detached-a",
                "title": "Detached A",
                "children": {"attached": [
                  {"id": "detached-child-a", "title": "Detached Child A"}
                ]}
              }]
            }
          }
        }, {
          "id": "sheet-b",
          "title": "Delivery",
          "rootTopic": {
            "id": "root-b",
            "title": "B",
            "children": {"attached": [{
              "id": "child-b",
              "title": "Child",
              "image": {"src": "xap:resources/image.png"},
              "attachments": [{"path": "spec.pdf"}],
              "notes": {"plain": {"content": "A note"}},
              "href": "https://example.com/spec",
              "boundaries": [{"id": "topic-boundary", "range": "(0,1)"}],
              "summaries": [{"id": "topic-summary", "range": "(0,1)"}]
            }]}
          },
          "relationships": [{"id": "rel", "end1Id": "root-b", "end2Id": "child-b"}],
          "boundaries": [{"id": "boundary"}],
          "summaries": [{"id": "summary", "range": "(0,1)"}]
        }]
        """
        guard MindmapTreeCanonicalizer.sheetTitles(contentJSON: multiSheet) == ["Overview", "Delivery"] else {
            fail("multi-sheet title inventory drifted")
        }
        let firstSheet = try MindmapTreeCanonicalizer.parse(contentJSON: multiSheet, sheetIndex: 0)
        guard firstSheet.topics["detached-a"]?.parentID == nil,
              firstSheet.topics["detached-a"]?.childIDs == ["detached-child-a"],
              firstSheet.topics["detached-child-a"]?.parentID == "detached-a",
              firstSheet.rootID == "root-a" else {
            fail("detached roots were not parsed as independent selectable topics")
        }
        let secondSheet = try MindmapTreeCanonicalizer.parse(contentJSON: multiSheet, sheetIndex: 1)
        guard secondSheet.sheetIndex == 1,
              secondSheet.sheetCount == 2,
              secondSheet.sheetTitle == "Delivery",
              secondSheet.relationshipCount == 1,
              secondSheet.boundaryCount == 2,
              secondSheet.summaryCount == 2,
              secondSheet.relationships.first?.end1ID == "root-b",
              secondSheet.relationships.first?.end2ID == "child-b",
              secondSheet.boundaries.contains(where: { $0.ownerID == "child-b" }),
              secondSheet.summaries.contains(where: { $0.ownerID == "child-b" }) else {
            fail("multi-sheet metadata parsing drifted")
        }
        guard let richChild = secondSheet.topics["child-b"],
              richChild.imageSource == "xap:resources/image.png",
              richChild.attachmentCount == 1,
              richChild.note == "A note",
              richChild.hyperlink == "https://example.com/spec" else {
            fail("image, attachment, note, or hyperlink metadata parsing drifted")
        }

        let modernOnly = """
        [{
          "id": "sheet-modern",
          "rootTopic": {
            "id": "modern-root",
            "title": "Root",
            "children": {"attached": [{
              "id": "modern-only-done",
              "title": "Done without a legacy marker",
              "taskPresentation": "todo-checkbox",
              "todoStatus": "done",
              "todoProgress": 1.0
            }]}
          }
        }]
        """
        let modernParsed = try MindmapTreeCanonicalizer.parse(contentJSON: modernOnly)
        guard let modernDone = modernParsed.topics["modern-only-done"],
              modernDone.isComplete,
              modernDone.hasTodo,
              modernDone.task?.effectiveStatus == "done",
              modernDone.task?.effectiveTaskMarkerID == "task-done",
              modernDone.markers.isEmpty else {
            fail("modern-only TODO state did not override the absent legacy marker")
        }

        let clipboardFixture = """
        [
          {"id":"sheet-0","rootTopic":{"id":"same","title":"From sheet zero"}},
          {"id":"sheet-1","rootTopic":{"id":"same","title":"From sheet one"}}
        ]
        """
        guard let firstSheetCopy = MindmapTopicClipboard.topicJSON(
            contentJSON: clipboardFixture,
            sheetIndex: 0,
            topicID: "same"
        ), firstSheetCopy.contains("From sheet zero") else {
            fail("clipboard did not resolve the selected first sheet")
        }
        guard let secondSheetCopy = MindmapTopicClipboard.topicJSON(
            contentJSON: clipboardFixture,
            sheetIndex: 1,
            topicID: "same"
        ), secondSheetCopy.contains("From sheet one") else {
            fail("clipboard searched beyond the selected sheet")
        }

        try verifyErrors(fixtureRoot: fixtureRoot)
        print("Mindmap UI tree parity smoke passed: \(expectedHash)")
    }

    private static func verifyErrors(fixtureRoot: URL) throws {
        let expectedData = try Data(
            contentsOf: fixtureRoot.appendingPathComponent("expected-errors.json")
        )
        let expectedObject = try JSONSerialization.jsonObject(with: expectedData)
        guard let expected = expectedObject as? [String: String] else {
            fail("expected-errors.json must be a string map")
        }
        for fixture in expected.keys.sorted() {
            let path = fixtureRoot.appendingPathComponent("invalid").appendingPathComponent(fixture)
            let content = try String(contentsOf: path, encoding: .utf8)
            do {
                _ = try MindmapTreeCanonicalizer.parse(contentJSON: content)
                fail("\(fixture) unexpectedly parsed")
            } catch let error as MindmapTreeCanonicalizationError {
                guard error.code == expected[fixture] else {
                    fail("\(fixture): expected \(expected[fixture]!), got \(error.code)")
                }
            }
        }
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap UI tree parity smoke failed: \(message)\n".utf8))
        exit(1)
    }
}
