// App-local crash recovery. The active document still opens, edits, and saves
// through capabilities; the sidecar format is shared with Core's recovery reader.
extension MindmapRecoveryStore {
    func writeWorkingCopy(_ document: MindmapDocumentDto) throws {
        _ = try writeMindmapRecoveryJournal(
            path: document.path,
            expectedSourceSha256: document.sourceSha256,
            contentJson: document.contentJson,
            journalPath: journalURL(for: document.path).path
        )
    }
}
