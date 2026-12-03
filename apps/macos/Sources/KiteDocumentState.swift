import Foundation

enum KiteDocumentDiskObservation: Equatable {
    case unchanged
    case modified(sha256: String?)
    case missing
}

struct KiteDocumentExternalChangeState: Equatable {
    let observation: KiteDocumentDiskObservation
    let hasUnsavedChanges: Bool
    let acknowledgedSHA256: String?
    let recoveryOptionNames: [String]?

    init(
        observation: KiteDocumentDiskObservation,
        hasUnsavedChanges: Bool,
        acknowledgedSHA256: String?,
        recoveryOptionNames: [String]? = nil
    ) {
        self.observation = observation
        self.hasUnsavedChanges = hasUnsavedChanges
        self.acknowledgedSHA256 = acknowledgedSHA256
        self.recoveryOptionNames = recoveryOptionNames
    }

    var isAcknowledged: Bool {
        guard case let .modified(sha256) = observation, let sha256 else { return false }
        return acknowledgedSHA256 == sha256
    }

    var recoveryActions: [KiteDocumentRecoveryAction] {
        if let recoveryOptionNames {
            return recoveryOptionNames.compactMap { name in
                switch name {
                case "reload_from_disk": return .reload
                case "keep_working_copy": return .keepCurrent
                case "save_as": return .saveAs
                case "rebind_path": return .rebind
                default: return nil
                }
            }
        }
        return KiteDocumentExternalChangePolicy.recoveryActions(
            for: observation,
            hasUnsavedChanges: hasUnsavedChanges,
            acknowledgedSHA256: acknowledgedSHA256
        )
    }
}

enum KiteDocumentRecoveryAction: String, CaseIterable, Equatable {
    case reload
    case keepCurrent
    case saveAs
    case rebind

    var title: String {
        switch self {
        case .reload: return "重新载入"
        case .keepCurrent: return "保留当前内容"
        case .saveAs: return "另存为…"
        case .rebind: return "重新绑定…"
        }
    }
}

enum KiteDocumentRecoveryDecision: Equatable {
    case reloadFromDisk
    case keepCurrentContent
    case chooseSaveAs
    case rebindPath
    case unavailable
}

enum KiteDocumentExternalChangePolicy {
    static func observe(
        expectedSHA256: String,
        diskExists: Bool,
        diskSHA256: String?
    ) -> KiteDocumentDiskObservation {
        guard diskExists else { return .missing }
        guard let diskSHA256 else { return .modified(sha256: nil) }
        return diskSHA256 == expectedSHA256
            ? .unchanged
            : .modified(sha256: diskSHA256)
    }

    static func recoveryActions(
        for observation: KiteDocumentDiskObservation,
        hasUnsavedChanges: Bool,
        acknowledgedSHA256: String? = nil
    ) -> [KiteDocumentRecoveryAction] {
        switch observation {
        case .unchanged:
            return []
        case .modified(let sha256):
            if hasUnsavedChanges {
                if let sha256, acknowledgedSHA256 == sha256 {
                    return [.reload, .saveAs]
                }
                return [.reload, .keepCurrent, .saveAs]
            }
            return [.reload]
        case .missing:
            return hasUnsavedChanges ? [.keepCurrent, .saveAs] : [.saveAs]
        }
    }

    static func decision(
        for action: KiteDocumentRecoveryAction,
        observation: KiteDocumentDiskObservation,
        hasUnsavedChanges: Bool,
        acknowledgedSHA256: String? = nil
    ) -> KiteDocumentRecoveryDecision {
        guard recoveryActions(
            for: observation,
            hasUnsavedChanges: hasUnsavedChanges,
            acknowledgedSHA256: acknowledgedSHA256
        ).contains(action) else {
            return .unavailable
        }
        switch action {
        case .reload:
            return .reloadFromDisk
        case .keepCurrent:
            return .keepCurrentContent
        case .saveAs:
            return .chooseSaveAs
        case .rebind:
            return .rebindPath
        }
    }
}

enum KiteDocumentAccessPolicy {
    static func isReadOnly(fileExists: Bool, isWritable: Bool) -> Bool {
        fileExists && !isWritable
    }
}

enum KiteMindmapProviderPolicy {
    static func canEdit(providerCanEdit: Bool, stateReadOnly: Bool) -> Bool {
        providerCanEdit && !stateReadOnly
    }

    static func canSaveAs(providerCanSaveAs: Bool) -> Bool {
        providerCanSaveAs
    }
}

enum KiteMindmapDocumentAction: Equatable {
    case open
    case saveAs
}

enum KiteMindmapDocumentActionTarget: Equatable {
    case currentDocument
    case legacyWindowController
}

enum KiteMindmapDocumentActionRouter {
    static func target(
        for action: KiteMindmapDocumentAction,
        embedsInWorkbench: Bool
    ) -> KiteMindmapDocumentActionTarget {
        if embedsInWorkbench {
            return .currentDocument
        }
        switch action {
        case .open, .saveAs:
            return .legacyWindowController
        }
    }
}
