import Foundation

@main
struct KiteDocumentStateSmoke {
    static func main() {
        expect(
            KiteDocumentModePolicy.panes(for: .live) == [.live],
            "live must be a single rendered document surface"
        )
        expect(
            KiteDocumentModePolicy.panes(for: .split) == [.source, .preview],
            "split must be source plus read-only preview"
        )
        expect(
            !KiteDocumentModePolicy.allowsEditing(mode: .preview, isReadOnly: false),
            "preview surface must be read-only"
        )

        let baseline = String(repeating: "a", count: 64)
        let changed = String(repeating: "b", count: 64)

        expect(
            KiteDocumentExternalChangePolicy.observe(
                expectedSHA256: baseline,
                diskExists: true,
                diskSHA256: baseline
            ) == .unchanged,
            "matching disk content must be unchanged"
        )
        expect(
            KiteDocumentExternalChangePolicy.observe(
                expectedSHA256: baseline,
                diskExists: true,
                diskSHA256: changed
            ) == .modified(sha256: changed),
            "different disk content must be marked modified"
        )
        expect(
            KiteDocumentExternalChangePolicy.observe(
                expectedSHA256: baseline,
                diskExists: false,
                diskSHA256: nil
            ) == .missing,
            "missing disk content must be marked missing"
        )

        let dirtyActions = KiteDocumentExternalChangePolicy.recoveryActions(
            for: .modified(sha256: changed),
            hasUnsavedChanges: true
        )
        expect(
            dirtyActions == [.reload, .keepCurrent, .saveAs],
            "dirty external changes must expose reload, keep, and save-as"
        )
        let cleanActions = KiteDocumentExternalChangePolicy.recoveryActions(
            for: .modified(sha256: changed),
            hasUnsavedChanges: false
        )
        expect(cleanActions == [.reload], "clean external changes must offer reload")

        let acknowledgedActions = KiteDocumentExternalChangePolicy.recoveryActions(
            for: .modified(sha256: changed),
            hasUnsavedChanges: true,
            acknowledgedSHA256: changed
        )
        expect(
            acknowledgedActions == [.reload, .saveAs],
            "keeping current content must not permit in-place overwrite"
        )
        let acknowledgedState = KiteDocumentExternalChangeState(
            observation: .modified(sha256: changed),
            hasUnsavedChanges: true,
            acknowledgedSHA256: changed
        )
        expect(acknowledgedState.isAcknowledged, "retained content must remain acknowledged")
        expect(
            acknowledgedState.recoveryActions == [.reload, .saveAs],
            "state must expose no in-place overwrite after keeping content"
        )
        expect(
            KiteDocumentExternalChangePolicy.decision(
                for: .reload,
                observation: .modified(sha256: changed),
                hasUnsavedChanges: true
            ) == .reloadFromDisk,
            "reload must map to a disk reload"
        )
        expect(
            KiteDocumentExternalChangePolicy.decision(
                for: .keepCurrent,
                observation: .modified(sha256: changed),
                hasUnsavedChanges: true
            ) == .keepCurrentContent,
            "keep-current must preserve the local buffer"
        )
        expect(
            KiteDocumentExternalChangePolicy.decision(
                for: .saveAs,
                observation: .modified(sha256: changed),
                hasUnsavedChanges: true
            ) == .chooseSaveAs,
            "save-as must remain available after retaining content"
        )
        let coreDriven = KiteDocumentExternalChangeState(
            observation: .modified(sha256: changed),
            hasUnsavedChanges: true,
            acknowledgedSHA256: nil,
            recoveryOptionNames: ["reload_from_disk", "save_as"]
        )
        expect(
            coreDriven.recoveryActions == [.reload, .saveAs],
            "Core recovery options must be the presentation source of truth"
        )
        let rebindState = KiteDocumentExternalChangeState(
            observation: .missing,
            hasUnsavedChanges: false,
            acknowledgedSHA256: nil,
            recoveryOptionNames: ["rebind_path", "save_as"]
        )
        expect(
            rebindState.recoveryActions == [.rebind, .saveAs],
            "missing documents must expose Core rebind and save-as actions"
        )
        expect(
            KiteDocumentExternalChangePolicy.decision(
                for: .keepCurrent,
                observation: .missing,
                hasUnsavedChanges: false
            ) == .unavailable,
            "a clean missing document cannot retain an unsaved buffer"
        )

        expect(
            KiteDocumentAccessPolicy.isReadOnly(fileExists: true, isWritable: false),
            "an existing non-writable file must be read-only"
        )
        expect(
            !KiteDocumentAccessPolicy.isReadOnly(fileExists: true, isWritable: true),
            "a writable file must remain editable"
        )
        expect(
            !KiteDocumentAccessPolicy.isReadOnly(fileExists: false, isWritable: false),
            "a missing file is handled by recovery rather than read-only state"
        )
        expect(
            KiteMindmapProviderPolicy.canEdit(providerCanEdit: true, stateReadOnly: false),
            "writable Mindmap providers must remain editable"
        )
        expect(
            !KiteMindmapProviderPolicy.canEdit(providerCanEdit: true, stateReadOnly: true),
            "runtime read-only state must override provider edit capability"
        )
        expect(
            !KiteMindmapProviderPolicy.canEdit(providerCanEdit: false, stateReadOnly: false),
            "provider edit capability must not be inferred by the UI"
        )
        expect(
            KiteMindmapProviderPolicy.canSaveAs(providerCanSaveAs: true),
            "save-as must follow the provider declaration"
        )
        expect(
            !KiteMindmapProviderPolicy.canSaveAs(providerCanSaveAs: false),
            "save-as must stay unavailable when the provider does not declare it"
        )

        expect(
            KiteMindmapDocumentActionRouter.target(for: .open, embedsInWorkbench: true)
                == .currentDocument,
            "embedded open must target the current Workbench document"
        )
        expect(
            KiteMindmapDocumentActionRouter.target(for: .saveAs, embedsInWorkbench: true)
                == .currentDocument,
            "embedded save-as must target the current Workbench document"
        )
        expect(
            KiteMindmapDocumentActionRouter.target(for: .open, embedsInWorkbench: false)
                == .legacyWindowController,
            "standalone open may use the legacy window controller"
        )
        expect(
            KiteMindmapDocumentActionRouter.target(for: .saveAs, embedsInWorkbench: false)
                == .legacyWindowController,
            "standalone save-as may use the legacy window controller"
        )

        print("Kite document state smoke passed")
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        guard condition() else {
            FileHandle.standardError.write(Data("Kite document state smoke failed: \(message)\n".utf8))
            exit(1)
        }
    }
}