import CryptoKit
import Foundation

struct KiteCapabilityResult {
    let traceId: String
    let data: Any
    let state: Any?
    let changed: Bool
    let idempotentReplay: Bool
    let recoveryPoint: String?

    init(dto: CoreCapabilityResultDto) throws {
        traceId = dto.traceId
        changed = dto.changed
        idempotentReplay = dto.idempotentReplay
        recoveryPoint = dto.recoveryPoint
        data = try Self.decode(dto.dataJson)
        if let stateJson = dto.stateJson {
            state = try Self.decode(stateJson)
        } else {
            state = nil
        }
    }

    var object: [String: Any] {
        data as? [String: Any] ?? [:]
    }

    private static func decode(_ text: String) throws -> Any {
        try JSONSerialization.jsonObject(with: Data(text.utf8), options: [.fragmentsAllowed])
    }
}

enum KiteCapabilityClientError: LocalizedError {
    case invalidArguments(String)
    case invalidResponse(String)
    case operationFailed(String)

    var errorDescription: String? {
        switch self {
        case .invalidArguments(let message), .invalidResponse(let message), .operationFailed(let message):
            return message
        }
    }
}


struct KiteCapabilityFailure: LocalizedError {
    let kind: String
    let code: String
    let message: String
    let retryable: Bool
    let recovery: String?
    let detailsJSON: String?

    var errorDescription: String? {
        code.isEmpty ? message : "\(code): \(message)"
    }

    static func project(_ error: Error) -> Error {
        guard let kiteError = error as? KiteError else { return error }
        if case let .Capability(kind, code, message, retryable, recovery, detailsJSON) = kiteError {
            return KiteCapabilityFailure(
                kind: kind,
                code: code,
                message: message,
                retryable: retryable,
                recovery: recovery,
                detailsJSON: detailsJSON
            )
        }
        return error
    }
}

struct KiteOperationFailure {
    let kind: String
    let code: String
    let message: String
    let retryable: Bool
    let recovery: String?
    let details: [String: Any]?
}

struct KiteOperationProgress {
    let completed: UInt64
    let total: UInt64?
    let unit: String
    let currentStep: String?
    let currentPath: String?
    let indeterminate: Bool

    var fraction: Double? {
        guard let total, total > 0 else { return nil }
        return min(max(Double(completed) / Double(total), 0), 1)
    }
}

struct KiteOperationSnapshot {
    let operationID: String
    let tool: String
    let state: String
    let phase: String
    let traceID: String
    let cancelRequested: Bool
    let progress: KiteOperationProgress
    let partial: [String: Any]
    let result: [String: Any]?
    let artifact: [String: Any]?
    let error: KiteOperationFailure?
    let warnings: [Any]
    let recovery: [String: Any]?
    let events: [[String: Any]]
    let nextEventSeq: UInt64
    let eventsTruncated: Bool
    let changed: Bool
    let idempotentReplay: Bool
    let recoveryPoint: String?

    var isTerminal: Bool {
        ["succeeded", "failed", "cancelled", "timed_out", "handed_off"].contains(state)
    }

    var destinationPath: String? {
        if let value = result?["destination"] as? String { return value }
        if let value = result?["destination_directory"] as? String { return value }
        if let value = result?["artifact_path"] as? String { return value }
        return partial["artifact_path"] as? String
    }
}

struct KiteDocumentDescriptor: Sendable {
    let documentID: String
    let path: String?
    let displayName: String
    let documentKind: String
    let contentClass: String
    let language: String
    let providerID: String
    let viewKind: String
    let matched: String
    let canEdit: Bool
    let canSaveAs: Bool
    let canExport: Bool
    let reloadOnExternalChange: Bool
    let maxInlineBytes: UInt64?
}

struct KiteDocumentStateSnapshot: Sendable {
    let revision: String
    let lifecycle: String
    let readOnly: Bool
    let dirty: Bool
    let externalChanged: Bool
    let saveFailed: Bool
    let externalChangeAcknowledged: Bool
    let baselineLogicalSHA256: String
    let baselineDiskSHA256: String
    let diskSHA256: String?
    let workingCopySHA256: String?
    let changeToken: String?
    let externalChangeKind: String?
    let recoveryOptions: [String]
    let warnings: [String]
}

struct KiteDocumentContent: Sendable {
    let kind: String
    let text: String
    let contentJSON: String?
    let entryCount: UInt32?
    let encoding: String
    let lineEnding: String
    let hasBOM: Bool
    let logicalSHA256: String
    let byteLen: UInt64
    let truncated: Bool
}

struct KiteDocumentSession: Sendable {
    let descriptor: KiteDocumentDescriptor
    let state: KiteDocumentStateSnapshot
    let content: KiteDocumentContent?
}

enum KiteDocumentOpenOutcome: Sendable {
    case opened(KiteDocumentSession)
    case externalRequired(KiteDocumentDescriptor)
}

struct KitePreviewInspection: Sendable {
    let descriptor: KiteDocumentDescriptor
    let diskSHA256: String?
    let mode: String
    let text: String?
    let textTruncated: Bool
    let imagePNGBase64: String?
    let imageWidth: UInt32?
    let imageHeight: UInt32?
    let reason: String?
    let warnings: [String]
}

struct KiteUpdaterArtifact: Sendable {
    let artifactID: String
    let releaseTag: String
    let version: String
    let channel: String
    let target: String
    let assetName: String
    let assetURL: String
    let size: UInt64
    let sha256: String
    let releaseBound: Bool

    init?(object: [String: Any]) {
        guard kiteBool(object, "release_bound", fallback: false) else { return nil }
        artifactID = kiteString(object, "artifact_id", fallback: "")
        releaseTag = kiteString(object, "release_tag", fallback: "")
        version = kiteString(object, "version", fallback: "")
        channel = kiteString(object, "channel", fallback: "stable")
        target = kiteString(object, "target", fallback: "")
        assetName = kiteString(object, "asset_name", fallback: "")
        assetURL = kiteString(object, "asset_url", fallback: "")
        size = kiteUInt64(object, "size")
        sha256 = kiteString(object, "sha256", fallback: "")
        releaseBound = true
    }

    var jsonObject: [String: Any] {
        [
            "artifact_id": artifactID,
            "release_tag": releaseTag,
            "version": version,
            "channel": channel,
            "target": target,
            "asset_name": assetName,
            "asset_url": assetURL,
            "size": size,
            "sha256": sha256,
            "release_bound": releaseBound,
        ]
    }
}

struct KiteUpdaterRouteStatus: Sendable, Equatable {
    let kind: String
    let host: String
    let fellBack: Bool
    let fallbackReason: String?

    init?(value: Any?) {
        guard let object = value as? [String: Any] else { return nil }
        let host = kiteString(object, "host", fallback: "")
        let kind = kiteString(object, "kind", fallback: "")
        guard !host.isEmpty, !kind.isEmpty else { return nil }
        self.kind = kind
        self.host = host
        fellBack = kiteBool(object, "fell_back", fallback: false)
        let reason = kiteString(object, "fallback_reason", fallback: "")
        fallbackReason = reason.isEmpty ? nil : reason
    }
}

struct KiteUpdaterCheck: Sendable {
    let currentVersion: String
    let latestVersion: String
    let releaseURL: String
    let releaseNotes: String
    let updateAvailable: Bool
    let reason: String
    let source: String
    let routeUsed: KiteUpdaterRouteStatus?
    let artifact: KiteUpdaterArtifact?
    let installSupported: Bool
    let installTargetPath: String?
}

struct KiteSettingsSnapshot: Equatable {
    var revision: String
    var restoreSession: Bool
    var appearance: String
    var sidebarVisible: Bool
    var previewVisible: Bool
    var columnDetailsVisible: Bool
    var dateColumnVisible: Bool
    var kindColumnVisible: Bool
    var sizeColumnVisible: Bool
    var columnWidth: UInt16
    var gitAutoFetch: Bool
    var gitAutoFetchMinutes: UInt32
    var branchFavorites: [String: Set<String>]
    var protectedPatterns: [String: Set<String>]
    var defaultColumnRule: StoredColumnViewRule
    var columnRules: [String: StoredColumnViewRule]
    var autoUpdate: Bool
    var updateChannel: String
    var downloadRoute: String
    var updateLastCheckedAtUnixMs: UInt64

    static let fallback = KiteSettingsSnapshot(
        revision: "rev_default",
        restoreSession: true,
        appearance: "system",
        sidebarVisible: true,
        previewVisible: true,
        columnDetailsVisible: false,
        dateColumnVisible: true,
        kindColumnVisible: true,
        sizeColumnVisible: true,
        columnWidth: 320,
        gitAutoFetch: false,
        gitAutoFetchMinutes: 15,
        branchFavorites: [:],
        protectedPatterns: [:],
        defaultColumnRule: .default,
        columnRules: [:],
        autoUpdate: true,
        updateChannel: "auto",
        downloadRoute: "",
        updateLastCheckedAtUnixMs: 0
    )

    init(
        revision: String,
        restoreSession: Bool,
        appearance: String,
        sidebarVisible: Bool,
        previewVisible: Bool,
        columnDetailsVisible: Bool,
        dateColumnVisible: Bool,
        kindColumnVisible: Bool,
        sizeColumnVisible: Bool,
        columnWidth: UInt16,
        gitAutoFetch: Bool,
        gitAutoFetchMinutes: UInt32,
        branchFavorites: [String: Set<String>],
        protectedPatterns: [String: Set<String>],
        defaultColumnRule: StoredColumnViewRule,
        columnRules: [String: StoredColumnViewRule],
        autoUpdate: Bool,
        updateChannel: String = "auto",
        downloadRoute: String = "",
        updateLastCheckedAtUnixMs: UInt64 = 0
    ) {
        self.revision = revision
        self.restoreSession = restoreSession
        self.appearance = appearance
        self.sidebarVisible = sidebarVisible
        self.previewVisible = previewVisible
        self.columnDetailsVisible = columnDetailsVisible
        self.dateColumnVisible = dateColumnVisible
        self.kindColumnVisible = kindColumnVisible
        self.sizeColumnVisible = sizeColumnVisible
        self.columnWidth = columnWidth
        self.gitAutoFetch = gitAutoFetch
        self.gitAutoFetchMinutes = gitAutoFetchMinutes
        self.branchFavorites = branchFavorites
        self.protectedPatterns = protectedPatterns
        self.defaultColumnRule = defaultColumnRule
        self.columnRules = columnRules
        self.autoUpdate = autoUpdate
        self.updateChannel = updateChannel
        self.downloadRoute = downloadRoute
        self.updateLastCheckedAtUnixMs = updateLastCheckedAtUnixMs
    }

    init?(data: [String: Any]) {
        guard let settings = data["settings"] as? [String: Any] else { return nil }
        let startup = settings["startup"] as? [String: Any] ?? [:]
        let layout = settings["layout"] as? [String: Any] ?? [:]
        let git = settings["git"] as? [String: Any] ?? [:]
        let columns = settings["columns"] as? [String: Any] ?? [:]
        let updates = settings["updates"] as? [String: Any] ?? [:]
        revision = kiteString(settings, "revision", fallback: "rev_default")
        restoreSession = kiteBool(startup, "restore_session", fallback: true)
        appearance = kiteString(settings, "appearance", fallback: "system")
        sidebarVisible = kiteBool(layout, "sidebar_visible", fallback: true)
        previewVisible = kiteBool(layout, "preview_visible", fallback: true)
        columnDetailsVisible = kiteBool(layout, "column_details_visible", fallback: false)
        dateColumnVisible = kiteBool(layout, "date_column_visible", fallback: true)
        kindColumnVisible = kiteBool(layout, "kind_column_visible", fallback: true)
        sizeColumnVisible = kiteBool(layout, "size_column_visible", fallback: true)
        columnWidth = UInt16(clamping: kiteUInt64(layout, "column_width", fallback: 320))
        gitAutoFetch = kiteBool(git, "auto_fetch", fallback: false)
        gitAutoFetchMinutes = UInt32(clamping: kiteUInt64(git, "auto_fetch_minutes", fallback: 15))
        branchFavorites = Self.decodeStringSetMap(git["branch_favorites"])
        protectedPatterns = Self.decodeStringSetMap(git["protected_patterns"])
        defaultColumnRule = Self.decodeRule(columns["default_rule"]) ?? .default
        var decodedRules: [String: StoredColumnViewRule] = [:]
        if let rawRules = columns["rules"] as? [String: Any] {
            for (key, value) in rawRules {
                if let rule = Self.decodeRule(value) {
                    decodedRules[key] = rule
                }
            }
        }
        columnRules = decodedRules
        autoUpdate = kiteBool(updates, "auto_update", fallback: true)
        updateChannel = kiteString(updates, "channel", fallback: "auto")
        downloadRoute = kiteString(updates, "download_route", fallback: "")
        updateLastCheckedAtUnixMs = kiteUInt64(updates, "last_checked_at_unix_ms")
    }

    var patch: [String: Any] {
        [
            "startup": ["restore_session": restoreSession],
            "appearance": appearance,
            "layout": [
                "sidebar_visible": sidebarVisible,
                "preview_visible": previewVisible,
                "column_details_visible": columnDetailsVisible,
                "date_column_visible": dateColumnVisible,
                "kind_column_visible": kindColumnVisible,
                "size_column_visible": sizeColumnVisible,
                "column_width": columnWidth,
            ],
            "git": [
                "auto_fetch": gitAutoFetch,
                "auto_fetch_minutes": gitAutoFetchMinutes,
                "branch_favorites": branchFavorites.mapValues { $0.sorted() },
                "protected_patterns": protectedPatterns.mapValues { $0.sorted() },
            ],
            "columns": [
                "default_rule": Self.encodeRule(defaultColumnRule),
                "rules": columnRules.mapValues(Self.encodeRule),
            ],
            "updates": [
                "auto_update": autoUpdate,
                "channel": updateChannel,
                "download_route": downloadRoute,
                "last_checked_at_unix_ms": updateLastCheckedAtUnixMs,
            ],
        ]
    }

    private static func decodeStringSetMap(_ value: Any?) -> [String: Set<String>] {
        guard let raw = value as? [String: Any] else { return [:] }
        var result: [String: Set<String>] = [:]
        for (key, value) in raw {
            if let values = value as? [String] {
                result[key] = Set(values)
            }
        }
        return result
    }

    private static func decodeRule(_ value: Any?) -> StoredColumnViewRule? {
        guard let object = value as? [String: Any] else { return nil }
        let sort = object["sort"] as? [String: Any] ?? [:]
        let sortKey = BrowserColumnSortKey(
            rawValue: kiteString(sort, "key", fallback: "name")
        ) ?? .name
        let groupValue = kiteString(object, "group", fallback: "none")
        let group = BrowserColumnGroup(
            rawValue: groupValue == "extension" ? "extensionName" : groupValue
        ) ?? .none
        let collapsed = Set(object["collapsed_groups"] as? [String] ?? [])
        return StoredColumnViewRule(
            sortKey: sortKey,
            sortAscending: kiteBool(sort, "ascending", fallback: true),
            group: group,
            collapsedGroups: collapsed
        )
    }

    private static func encodeRule(_ rule: StoredColumnViewRule) -> Any {
        [
            "sort": [
                "key": rule.sortKey.rawValue,
                "ascending": rule.sortAscending,
            ],
            "group": rule.group == .extensionName ? "extension" : rule.group.rawValue,
            "collapsed_groups": Array(rule.collapsedGroups).sorted(),
        ]
    }
}

struct KiteWindowState {
    let windowKey: String
    let surface: String
    let revision: String
    let width: UInt32
    let height: UInt32
}

struct KiteNavigationTarget {
    let resolvedDirectory: String
    let selectedFile: String?
    let historyEffect: String
}

enum KiteFileOperationKind {
    case copy
    case move
    case delete
}

final class KiteCapabilityFileOperationMonitor: @unchecked Sendable {
    private let lock = NSLock()
    private var storedProgress = FileOperationProgressDto(
        kind: .copy,
        phase: .scanning,
        totalItems: nil,
        completedItems: 0,
        totalBytes: nil,
        completedBytes: 0,
        currentSource: nil,
        currentDestination: nil,
        indeterminate: true
    )
    private var requestedCancel = false
    private var operationID: String?

    func snapshot() -> FileOperationProgressDto {
        lock.lock()
        defer { lock.unlock() }
        return storedProgress
    }

    func cancel() {
        lock.lock()
        requestedCancel = true
        lock.unlock()
    }

    var cancelRequested: Bool {
        lock.lock()
        defer { lock.unlock() }
        return requestedCancel
    }

    func begin(operationID: String, kind: FileOperationKindDto) {
        lock.lock()
        self.operationID = operationID
        storedProgress.kind = kind
        storedProgress.phase = .scanning
        storedProgress.indeterminate = true
        lock.unlock()
    }

    func update(snapshot: [String: Any], kind: FileOperationKindDto) {
        let totals = snapshot["totals"] as? [String: Any] ?? [:]
        let progress = snapshot["progress"] as? [String: Any] ?? [:]
        let dto = FileOperationProgressDto(
            kind: kind,
            phase: kiteFilePhase(kiteString(snapshot, "phase", fallback: "queued")),
            totalItems: optionalUInt64(totals["items"]),
            completedItems: kiteUInt64(progress, "completed_items"),
            totalBytes: optionalUInt64(totals["bytes"]),
            completedBytes: kiteUInt64(progress, "completed_bytes"),
            currentSource: progress["current_source"] as? String,
            currentDestination: progress["current_destination"] as? String,
            indeterminate: kiteBool(progress, "indeterminate", fallback: true)
        )
        lock.lock()
        storedProgress = dto
        lock.unlock()
    }
}

final class KiteCapabilityGitProgressMonitor: @unchecked Sendable {
    private let lock = NSLock()
    private var storedProgress = GitOperationProgressDto(
        operation: nil,
        phase: .idle,
        message: "",
        detail: "",
        fraction: nil,
        active: false,
        cancelled: false
    )
    private var requestedCancel = false

    func snapshot() -> GitOperationProgressDto {
        lock.lock()
        defer { lock.unlock() }
        return storedProgress
    }

    func cancel() {
        lock.lock()
        requestedCancel = true
        lock.unlock()
    }

    var cancelRequested: Bool {
        lock.lock()
        defer { lock.unlock() }
        return requestedCancel
    }

    func update(snapshot: GitOperationProgressDto) {
        lock.lock()
        storedProgress = snapshot
        if requestedCancel {
            storedProgress.cancelled = true
        }
        lock.unlock()
    }

    func update(operation: [String: Any], tool: String) {
        let state = kiteString(operation, "state", fallback: "")
        let progress = operation["progress"] as? [String: Any] ?? [:]
        let completed = optionalUInt64(progress["completed_units"])
            ?? optionalUInt64(progress["processed_bytes"])
            ?? 0
        let total = optionalUInt64(progress["total_units"])
            ?? optionalUInt64(progress["total_bytes"])
        let percentFraction = (progress["percent"] as? NSNumber).map {
            min(1, max(0, $0.doubleValue / 100.0))
        }
        let fraction = percentFraction
            ?? total.flatMap { $0 > 0 ? min(1, Double(completed) / Double($0)) : nil }
        let phase: GitProgressPhaseDto
        switch state {
        case "succeeded": phase = .completed
        case "failed", "partial": phase = .failed
        case "cancelled": phase = .cancelled
        default:
            let phaseName = kiteString(operation, "phase", fallback: kiteString(progress, "current_step", fallback: ""))
            switch phaseName {
            case "preparing", "queued", "validating": phase = .preparing
            case "resolving": phase = .resolving
            case "finalizing": phase = .finalizing
            default: phase = .transferring
            }
        }
        let step = kiteString(progress, "current_step", fallback: "")
        let path = kiteString(progress, "current_path", fallback: "")
        let detail = [step, path].filter { !$0.isEmpty }.joined(separator: " · ")
        let dto = GitOperationProgressDto(
            operation: tool,
            phase: phase,
            message: compactOperationMessage(tool, state: state),
            detail: detail,
            fraction: fraction,
            active: !["succeeded", "partial", "failed", "cancelled", "timed_out"].contains(state),
            cancelled: state == "cancelled" || requestedCancel
        )
        lock.lock()
        storedProgress = dto
        lock.unlock()
    }
}

private final class KiteCapabilityGitCloneBridge: @unchecked Sendable {
    let lowLevelMonitor = GitProgressMonitor()
    private let capabilityMonitor: KiteCapabilityGitProgressMonitor
    private let condition = NSCondition()
    private var stopped = false
    private var running = false

    init(capabilityMonitor: KiteCapabilityGitProgressMonitor) {
        self.capabilityMonitor = capabilityMonitor
    }

    func start() {
        condition.lock()
        running = true
        stopped = false
        condition.unlock()
        let thread = Thread { [weak self] in
            self?.run()
        }
        thread.name = "KiteGitCloneProgressBridge"
        thread.start()
    }

    func stop() {
        condition.lock()
        stopped = true
        while running {
            condition.wait()
        }
        condition.unlock()
    }

    private func run() {
        defer {
            condition.lock()
            running = false
            condition.broadcast()
            condition.unlock()
        }
        while true {
            condition.lock()
            let shouldStop = stopped
            condition.unlock()
            if shouldStop { return }

            capabilityMonitor.update(snapshot: lowLevelMonitor.snapshot())
            if capabilityMonitor.cancelRequested {
                lowLevelMonitor.cancel()
            }
            Thread.sleep(forTimeInterval: 0.1)
        }
    }
}

final class KiteSearchCancellationRegistry: @unchecked Sendable {
    private struct Entry {
        let epoch: UInt64
        var cancelled: Bool
        var submitted: Bool
    }

    private let lock = NSLock()
    private var entries: [String: Entry] = [:]
    private var epoch: UInt64 = 0

    func register(_ requestID: String) -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        let currentEpoch = epoch
        entries[requestID] = Entry(epoch: currentEpoch, cancelled: false, submitted: false)
        return currentEpoch
    }

    func markSubmitted(_ requestID: String, epoch: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        guard var entry = entries[requestID], entry.epoch == epoch else { return }
        entry.submitted = true
        entries[requestID] = entry
    }

    func isCurrent(_ requestID: String, epoch: UInt64) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let entry = entries[requestID] else { return false }
        return self.epoch == epoch && entry.epoch == epoch && !entry.cancelled
    }

    /// Marks a request cancelled and returns whether Core already owns it.
    @discardableResult
    func cancel(_ requestID: String) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard var entry = entries[requestID] else { return false }
        entry.cancelled = true
        entries[requestID] = entry
        return entry.submitted
    }

    /// Invalidates the current generation and returns the submitted requests
    /// whose Core cancellation still needs to be sent.
    func cancelAll() -> [String] {
        lock.lock()
        defer { lock.unlock() }
        epoch &+= 1
        var submitted: [String] = []
        for requestID in Array(entries.keys) {
            guard var entry = entries[requestID] else { continue }
            entry.cancelled = true
            entries[requestID] = entry
            if entry.submitted { submitted.append(requestID) }
        }
        return submitted.sorted()
    }

    func unregister(_ requestID: String) {
        lock.lock()
        entries.removeValue(forKey: requestID)
        lock.unlock()
    }

    var activeCount: Int {
        lock.lock()
        defer { lock.unlock() }
        return entries.count
    }
}

final class KiteCapabilityClient: @unchecked Sendable {
    let core: KiteCore
    private let stateLock = NSLock()
    private let searchCancellation = KiteSearchCancellationRegistry()
    private var sessionRevision: String?

    init(core: KiteCore) {
        self.core = core
    }

    func invoke(
        _ tool: String,
        arguments: [String: Any] = [:],
        mutating: Bool = false,
        confirmed: Bool = true,
        idempotencyKey: String? = nil,
        timeoutMs: UInt64? = nil
    ) throws -> KiteCapabilityResult {
        guard JSONSerialization.isValidJSONObject(arguments) else {
            throw KiteCapabilityClientError.invalidArguments("能力参数不是有效 JSON object。")
        }
        let payload = try JSONSerialization.data(withJSONObject: arguments, options: [.sortedKeys])
        guard let text = String(data: payload, encoding: .utf8) else {
            throw KiteCapabilityClientError.invalidArguments("能力参数编码失败。")
        }
        let result = try core.invokeCapability(
            tool: tool,
            argumentsJson: text,
            idempotencyKey: idempotencyKey ?? (mutating ? UUID().uuidString : nil),
            confirmed: confirmed,
            timeoutMs: timeoutMs
        )
        return try KiteCapabilityResult(dto: result)
    }

    // MARK: - Files

    func filesList(
        path: String,
        sortBy: String,
        ascending: Bool,
        includeVcs: Bool = true,
        limit: UInt64? = nil,
        offset: UInt64? = nil
    ) throws -> DirectoryListingDto {
        do {
            return try core.listDirectoryOptions(
                path: path,
                sortBy: sortBy,
                ascending: ascending,
                includeVcs: includeVcs,
                limit: limit,
                offset: offset
            )
        } catch let error as KiteError {
            if case let .OperationFailed(message) = error {
                throw KiteCapabilityClientError.operationFailed(message)
            }
            throw error
        }
    }

    func runFileOperation(
        kind: KiteFileOperationKind,
        sources: [String],
        destination: String?,
        monitor: KiteCapabilityFileOperationMonitor
    ) throws -> FileOperationResultDto {
        let tool: String
        let dtoKind: FileOperationKindDto
        var arguments: [String: Any]
        switch kind {
        case .copy:
            tool = "files_copy"
            dtoKind = .copy
            arguments = ["sources": sources, "destination": destination ?? "", "recursive": true, "conflict_policy": "unique"]
        case .move:
            tool = "files_move"
            dtoKind = .move
            arguments = ["sources": sources, "destination": destination ?? "", "recursive": true, "conflict_policy": "unique"]
        case .delete:
            tool = "files_delete"
            dtoKind = .recycle
            arguments = ["paths": sources, "mode": "trash", "recursive": true]
        }

        var result = try invoke(tool, arguments: arguments, mutating: true, timeoutMs: 300_000)
        var snapshot = result.object
        guard let operationID = snapshot["operation_id"] as? String else {
            throw KiteCapabilityClientError.invalidResponse("文件能力未返回 operation_id。")
        }
        monitor.begin(operationID: operationID, kind: dtoKind)
        monitor.update(snapshot: snapshot, kind: dtoKind)

        var cancellationSent = false
        while !isTerminalFilesState(kiteString(snapshot, "state", fallback: "")) {
            if monitor.cancelRequested && !cancellationSent {
                _ = try? invoke("files_operation_cancel", arguments: [
                    "operation_id": operationID,
                    "reason": "macos-ui-cancel",
                ], mutating: true, timeoutMs: 30_000)
                cancellationSent = true
            }
            Thread.sleep(forTimeInterval: 0.2)
            result = try invoke("files_operation_status", arguments: [
                "operation_id": operationID,
                "wait_ms": 250,
                "include_items": true,
                "item_limit": 200,
            ])
            snapshot = result.object
            monitor.update(snapshot: snapshot, kind: dtoKind)
        }

        let state = kiteString(snapshot, "state", fallback: "")
        if state == "failed" {
            let error = snapshot["error"] as? [String: Any] ?? [:]
            throw KiteCapabilityClientError.operationFailed(
                kiteString(error, "message", fallback: "文件操作失败")
            )
        }
        let cancellation = state == "cancelled" || kiteBool(snapshot, "cancel_requested", fallback: false)
        var rawItems = snapshot["items"] as? [[String: Any]] ?? []
        var nextOffset = optionalUInt64(snapshot["items_next_offset"])
        while let offset = nextOffset {
            let page = try invoke("files_operation_status", arguments: [
                "operation_id": operationID,
                "wait_ms": 0,
                "include_items": true,
                "item_offset": offset,
                "item_limit": 200,
            ])
            let pageObject = page.object
            rawItems.append(contentsOf: pageObject["items"] as? [[String: Any]] ?? [])
            nextOffset = optionalUInt64(pageObject["items_next_offset"])
        }
        let items = rawItems.map { item -> FileOperationItemDto in
            let rawStatus = kiteString(item, "status", fallback: "pending")
            let status: FileOperationItemStatusDto
            switch rawStatus {
            case "completed": status = .completed
            case "cancelled": status = .cancelled
            case "failed", "skipped": status = .failed
            default: status = .failed
            }
            let error = item["error"] as? [String: Any]
            let reason = kiteString(item, "reason", fallback: "")
            let message = error.map { kiteString($0, "message", fallback: "未完成") }
                ?? (reason.isEmpty ? nil : reason)
            return FileOperationItemDto(
                source: kiteString(item, "source", fallback: ""),
                destination: item["destination"] as? String,
                status: status,
                error: message
            )
        }
        return FileOperationResultDto(cancelled: cancellation, items: items)
    }

    // MARK: - Search

    func searchDirectory(path: String, query: String) throws -> DirectorySearchDto? {
        let result = try searchNames(
            roots: [path], query: query, kind: "all", modifiedWithinSeconds: nil, limit: 1_000
        )
        return DirectorySearchDto(
            path: path, query: result.query, entries: result.entries, truncated: result.truncated
        )
    }

    func searchNames(
        roots: [String],
        query: String,
        kind: String,
        modifiedWithinSeconds: UInt64?,
        limit: UInt64 = 1_000,
        requestId: String = UUID().uuidString
    ) throws -> GlobalSearchResultDto {
        var filters: [String: Any] = ["kind": kind]
        if let modifiedWithinSeconds { filters["modified_within_seconds"] = modifiedWithinSeconds }
        let epoch = registerSearch(requestId)
        defer { unregisterSearch(requestId) }
        guard searchIsCurrent(requestId, epoch: epoch) else {
            throw CancellationError()
        }
        _ = try invoke("search_names", arguments: [
            "request_id": requestId,
            "scope": ["roots": roots],
            "query": query,
            "query_mode": "literal",
            "case_sensitive": false,
            "filters": filters,
            "limit": limit,
            "wait_ms": 0,
        ], timeoutMs: 5_000)
        markSearchSubmitted(requestId, epoch: epoch)
        guard searchIsCurrent(requestId, epoch: epoch) else {
            try cancelSearch(requestId)
            throw CancellationError()
        }
        let resultObject = try awaitSearchTerminal(requestId, epoch: epoch, fallback: "名称搜索失败")
        let entries = (resultObject["entries"] as? [[String: Any]] ?? []).map(kiteSearchEntry)
        return GlobalSearchResultDto(
            roots: roots,
            query: kiteString(resultObject, "query", fallback: query),
            entries: entries,
            truncated: kiteBool(resultObject, "truncated", fallback: false),
            partial: kiteBool(resultObject, "partial", fallback: false)
        )
    }

    func searchContent(
        roots: [String],
        query: String,
        kind: String,
        modifiedWithinSeconds: UInt64?,
        maxFiles: UInt64 = 50,
        requestId: String = UUID().uuidString
    ) throws -> ContentSearchResultDto {
        var filters: [String: Any] = ["kind": kind]
        if let modifiedWithinSeconds { filters["modified_within_seconds"] = modifiedWithinSeconds }
        let epoch = registerSearch(requestId)
        defer { unregisterSearch(requestId) }
        guard searchIsCurrent(requestId, epoch: epoch) else {
            throw CancellationError()
        }
        _ = try invoke("search_content", arguments: [
            "request_id": requestId,
            "scope": ["roots": roots],
            "query": query,
            "query_mode": "literal",
            "case_sensitive": false,
            "filters": filters,
            "max_files": maxFiles,
            "wait_ms": 0,
        ], timeoutMs: 5_000)
        markSearchSubmitted(requestId, epoch: epoch)
        guard searchIsCurrent(requestId, epoch: epoch) else {
            try cancelSearch(requestId)
            throw CancellationError()
        }
        let resultObject = try awaitSearchTerminal(requestId, epoch: epoch, fallback: "内容搜索失败")
        let files = (resultObject["files"] as? [[String: Any]] ?? []).map { file -> ContentFileMatchDto in
            let snippets = (file["snippets"] as? [[String: Any]] ?? []).map { snippet in
                ContentLineMatchDto(
                    lineNumber: kiteUInt64(snippet, "line_number"),
                    columnStart: optionalUInt64(snippet["column_start"]),
                    columnEnd: optionalUInt64(snippet["column_end"]),
                    text: kiteString(snippet, "text", fallback: "")
                )
            }
            let path = kiteString(file, "path", fallback: "")
            return ContentFileMatchDto(
                path: path,
                root: kiteString(file, "root", fallback: ""),
                relativePath: kiteString(file, "relative_path", fallback: ""),
                name: kiteString(file, "name", fallback: URL(fileURLWithPath: path).lastPathComponent),
                kindLabel: kiteKindLabel(path: path, isDirectory: false),
                size: kiteUInt64(file, "size_bytes"),
                modifiedUnixMs: optionalInt64(file["modified_at_unix_ms"]),
                score: 0,
                matchCount: kiteUInt64(file, "match_count"),
                matches: snippets
            )
        }
        let status = try invoke("search_status", arguments: [
            "request_id": requestId,
            "include_request_result": false,
        ])
        let progress = (status.object["request"] as? [String: Any])?["progress"] as? [String: Any] ?? [:]
        return ContentSearchResultDto(
            query: kiteString(resultObject, "query", fallback: query),
            roots: roots,
            files: files,
            indexState: kiteString(progress, "phase", fallback: "ready"),
            partial: kiteBool(resultObject, "partial", fallback: false),
            truncated: kiteBool(resultObject, "truncated", fallback: false),
            scannedDocuments: kiteUInt64(progress, "processed"),
            totalMatches: kiteUInt64(resultObject, "total_matches"),
            durationMs: kiteUInt64(resultObject, "duration_ms")
        )
    }

    func rebuildSearch(roots: [String]) throws {
        let requestId = UUID().uuidString
        let epoch = registerSearch(requestId)
        defer { unregisterSearch(requestId) }
        guard searchIsCurrent(requestId, epoch: epoch) else {
            throw CancellationError()
        }
        _ = try invoke("search_rebuild", arguments: [
            "roots": roots,
            "request_id": requestId,
            "indices": ["name", "content"],
            "mode": "incremental",
            "wait_ms": 0,
        ], mutating: true, timeoutMs: 30_000)
        markSearchSubmitted(requestId, epoch: epoch)
        guard searchIsCurrent(requestId, epoch: epoch) else {
            try cancelSearch(requestId)
            throw CancellationError()
        }
    }

    func cancelSearch(_ requestId: String) throws {
        guard searchCancellation.cancel(requestId) else { return }
        do {
            _ = try invoke("search_cancel", arguments: ["request_id": requestId], mutating: true)
        } catch {
            if !isSearchRequestNotFound(error) { throw error }
        }
    }

    func cancelAllSearches() {
        for id in searchCancellation.cancelAll() {
            do {
                try cancelSearch(id)
            } catch {
                NSLog("Kite search cancellation failed for %@: %@", id, error.localizedDescription)
            }
        }
    }

    // MARK: - Settings and session

    func settingsGet() throws -> KiteSettingsSnapshot {
        let result = try invoke("settings_get", arguments: ["include_defaults": true])
        return KiteSettingsSnapshot(data: result.object) ?? .fallback
    }

    func settingsUpdate(_ snapshot: KiteSettingsSnapshot) throws -> KiteSettingsSnapshot {
        let current = try invoke("settings_get", arguments: ["include_defaults": true])
        guard let currentSettings = current.object["settings"] as? [String: Any] else {
            throw KiteCapabilityClientError.invalidResponse("设置能力未返回 settings。")
        }
        guard let tools = currentSettings["tools"] as? [String: Any] else {
            throw KiteCapabilityClientError.invalidResponse("设置能力未返回 tools。")
        }
        var settings = snapshot.patch
        settings["tools"] = tools
        let result = try invoke("settings_update", arguments: [
            "expected_revision": snapshot.revision,
            "mode": "replace",
            "settings": settings,
        ], mutating: true)
        return KiteSettingsSnapshot(data: result.object) ?? snapshot
    }

    func restoreSession(fallbackDirectory: String) throws -> SessionStateDto? {
        let result = try invoke("session_restore", arguments: [
            "mode": "repair",
            "missing_path_policy": "parent",
            "path_replacements": [:],
            "fallback_directory": fallbackDirectory,
            "include_git_client_windows": true,
        ])
        guard let session = result.object["session"] as? [String: Any] else { return nil }
        let found = kiteBool(result.object, "found", fallback: false)
        setSessionRevision(found ? session["revision"] as? String : nil)
        return parseSession(session)
    }

    func saveSession(_ state: SessionStateDto) throws -> SessionStateDto? {
        let arguments = sessionSaveArguments(state)
        let result = try invoke("session_save", arguments: arguments, mutating: true)
        let session = result.object["session"] as? [String: Any]
        setSessionRevision(session?["revision"] as? String)
        return session.flatMap(parseSession)
    }

    func sessionSaveArguments(_ state: SessionStateDto) -> [String: Any] {
        var arguments: [String: Any] = ["session": makeSessionDocument(state)]
        if let revision = currentSessionRevision() { arguments["expected_revision"] = revision }
        return arguments
    }

    func windowStateGet(windowKey: String, surface: String) throws -> KiteWindowState {
        let result = try invoke("window_state_get", arguments: [
            "window_key": windowKey,
            "surface": surface,
        ])
        let state = result.object["state"] as? [String: Any] ?? [:]
        let geometry = state["geometry"] as? [String: Any] ?? [:]
        return KiteWindowState(
            windowKey: kiteString(result.object, "window_key", fallback: windowKey),
            surface: kiteString(state, "surface", fallback: surface),
            revision: kiteString(result.object, "revision", fallback: "rev_default"),
            width: UInt32(clamping: kiteUInt64(geometry, "width", fallback: 800)),
            height: UInt32(clamping: kiteUInt64(geometry, "height", fallback: 600))
        )
    }

    func saveWindowState(windowKey: String, surface: String, width: UInt32, height: UInt32) throws {
        let previous = try? windowStateGet(windowKey: windowKey, surface: surface)
        var arguments: [String: Any] = [
            "state": [
                "window_key": windowKey,
                "surface": surface,
                "geometry": [
                    "x": 100,
                    "y": 100,
                    "width": width,
                    "height": height,
                    "maximized": false,
                    "fullscreen": false,
                    "display_id": NSNull(),
                ],
            ],
        ]
        if let revision = previous?.revision { arguments["expected_revision"] = revision }
        _ = try invoke("window_state_update", arguments: arguments, mutating: true)
    }

    func loadGitClientWindowState(repositoryRoot: String) -> GitClientWindowSessionDto? {
        let parent = URL(fileURLWithPath: repositoryRoot).deletingLastPathComponent().path
        guard let session = try? restoreSession(fallbackDirectory: parent),
              let window = session.gitClientWindows.first(where: {
                  standardizedPath($0.repositoryRoot) == standardizedPath(repositoryRoot)
              }) else {
            return nil
        }
        guard let geometry = try? windowStateGet(
            windowKey: gitWindowKey(repositoryRoot), surface: "git_workspace"
        ) else {
            return window
        }
        return GitClientWindowSessionDto(
            repositoryRoot: window.repositoryRoot,
            width: geometry.width,
            height: geometry.height,
            changesRatioBp: window.changesRatioBp,
            detailsRatioBp: window.detailsRatioBp,
            consoleRatioBp: window.consoleRatioBp,
            consoleExpanded: window.consoleExpanded,
            lastView: window.lastView
        )
    }

    func saveGitClientWindowState(_ window: GitClientWindowSessionDto) throws {
        let parent = URL(fileURLWithPath: window.repositoryRoot).deletingLastPathComponent().path
        let restored = try? restoreSession(fallbackDirectory: parent)
        var windows = restored?.gitClientWindows ?? []
        if let index = windows.firstIndex(where: {
            standardizedPath($0.repositoryRoot) == standardizedPath(window.repositoryRoot)
        }) {
            windows[index] = window
        } else {
            windows.append(window)
        }
        let state = SessionStateDto(
            schemaVersion: restored?.schemaVersion ?? 2,
            activeTab: restored?.activeTab ?? 0,
            tabs: restored?.tabs ?? [],
            workbenchTabs: restored?.workbenchTabs ?? [],
            activeWorkbenchTab: restored?.activeWorkbenchTab,
            gitClientWindows: windows
        )
        _ = try saveSession(state)
        try saveWindowState(
            windowKey: gitWindowKey(window.repositoryRoot),
            surface: "git_workspace",
            width: window.width,
            height: window.height
        )
    }

    func resolveNavigation(input: String, workingDirectory: String, allowFile: Bool) throws -> KiteNavigationTarget {
        let result = try invoke("navigation_resolve", arguments: [
            "input": input,
            "working_directory": workingDirectory,
            "intent": "path_input",
            "allow_file": allowFile,
            "must_exist": true,
            "fallback_paths": [],
            "allow_shell_namespace": false,
        ])
        guard let directory = result.object["resolved_directory"] as? String else {
            throw KiteCapabilityClientError.invalidResponse("navigation_resolve 未返回目录。")
        }
        return KiteNavigationTarget(
            resolvedDirectory: directory,
            selectedFile: result.object["selected_file"] as? String,
            historyEffect: kiteString(result.object, "history_effect", fallback: "push")
        )
    }

    // MARK: - Git and SVN

    func gitStatus(repository: String, includeIgnored: Bool = false) throws -> GitRepositoryChangesDto {
        let result = try invoke("git_status", arguments: [
            "schema_version": 1,
            "repository": repository,
            "scope": NSNull(),
            "include_ignored": includeIgnored,
            "include_untracked": true,
            "include_gitlinks": true,
        ])
        return try parseGitStatus(result.object, includeIgnored: includeIgnored)
    }

    func gitRepositoryRoot(path: String) -> String? {
        if let status = try? gitStatus(repository: path) { return status.repositoryRoot }
        let parent = URL(fileURLWithPath: path).deletingLastPathComponent().path
        return (try? gitStatus(repository: parent))?.repositoryRoot
    }

    func gitChangesDiff(
        repositoryRoot: String,
        path: String,
        scope: GitDiffScopeDto
    ) throws -> GitFileChangesDiffDto {
        let relative = repositoryRelativePath(path: path, root: repositoryRoot)
        let compare: [String: Any]
        switch scope {
        case .staged:
            compare = ["old": ["kind": "treeish", "revision": "HEAD"], "new": ["kind": "index"]]
        case .unstaged:
            compare = ["old": ["kind": "index"], "new": ["kind": "worktree"]]
        }
        let result = try invoke("git_diff", arguments: [
            "schema_version": 1,
            "repository": repositoryRoot,
            "scope": ["kind": "paths", "paths": [relative]],
            "compare": compare,
            "context_lines": 3,
            "ignore_whitespace": false,
            "include_word_ranges": false,
            "wait_ms": 30_000,
        ], timeoutMs: 35_000)
        return try parseGitDiff(result.object, path: path, scope: scope)
    }

    func gitStagePaths(repositoryRoot: String, paths: [String]) throws -> GitChangeOperationResultDto {
        let targets = paths.map { path -> [String: Any] in
            ["path": repositoryRelativePath(path: path, root: repositoryRoot), "selection": ["kind": "all"]]
        }
        _ = try runVcsOperation("git_stage", arguments: [
            "schema_version": 1, "repository": repositoryRoot, "targets": targets, "wait_ms": 30_000,
        ])
        return GitChangeOperationResultDto(
            message: "已暂存 \(paths.count) 个路径",
            changes: try gitStatus(repository: repositoryRoot)
        )
    }

    func gitUnstagePaths(repositoryRoot: String, paths: [String]) throws -> GitChangeOperationResultDto {
        let targets = paths.map { path -> [String: Any] in
            ["path": repositoryRelativePath(path: path, root: repositoryRoot), "selection": ["kind": "all"]]
        }
        _ = try runVcsOperation("git_unstage", arguments: [
            "schema_version": 1, "repository": repositoryRoot, "targets": targets, "wait_ms": 30_000,
        ])
        return GitChangeOperationResultDto(
            message: "已取消暂存 \(paths.count) 个路径",
            changes: try gitStatus(repository: repositoryRoot)
        )
    }

    func gitCommit(options: GitCommitOptionsDto) throws -> GitCommitResultDto {
        let signing: String
        switch options.signing {
        case .gitConfig: signing = "git_config"
        case .enabled: signing = "enabled"
        case .disabled: signing = "disabled"
        }
        var arguments: [String: Any] = [
            "schema_version": 1,
            "repository": options.repositoryPath,
            "message": options.message,
            "amend": options.amend,
            "signoff": options.signoff,
            "signing": signing,
            "skip_hooks": options.skipHooks,
            "wait_ms": 30_000,
        ]
        if let author = options.author { arguments["author"] = author }
        if options.push { arguments["push_after"] = [:] }
        let operation = try runVcsOperation("git_commit", arguments: arguments)
        let value = operation["result"] as? [String: Any] ?? [:]
        let push = value["push"] as? [String: Any] ?? [:]
        return GitCommitResultDto(
            hash: kiteString(value, "hash", fallback: ""),
            shortHash: kiteString(value, "short_hash", fallback: ""),
            subject: kiteString(value, "subject", fallback: options.message),
            amended: kiteBool(value, "amended", fallback: options.amend),
            signed: kiteBool(value, "signed", fallback: false),
            pushed: kiteBool(push, "succeeded", fallback: false),
            commandOutput: value["hook_output"] as? String,
            pushError: push["error"].map { kiteMessage($0, fallback: "推送失败") },
            pushOutput: nil
        )
    }

    func gitClone(
        url: String,
        target: String,
        options: GitCloneOptionsDto,
        credentials: GitCredentialsDto?,
        monitor: KiteCapabilityGitProgressMonitor
    ) throws -> GitCloneResultDto {
        let bridge = KiteCapabilityGitCloneBridge(capabilityMonitor: monitor)
        bridge.start()
        defer { bridge.stop() }
        do {
            let result = try core.gitClone(
                url: url,
                target: target,
                options: options,
                credentials: credentials,
                monitor: bridge.lowLevelMonitor
            )
            monitor.update(snapshot: bridge.lowLevelMonitor.snapshot())
            return result
        } catch {
            monitor.update(snapshot: bridge.lowLevelMonitor.snapshot())
            throw error
        }
    }

    func gitFetch(
        path: String,
        allRemotes: Bool,
        monitor: KiteCapabilityGitProgressMonitor
    ) throws -> String {
        let operation = try runVcsOperation("git_fetch", arguments: [
            "schema_version": 1,
            "repository": path,
            "remote": NSNull(),
            "all_remotes": allRemotes,
            "prune": true,
            "include_tags": false,
            "wait_ms": 30_000,
        ], monitor: monitor)
        return kiteOperationMessage(operation)
    }

    func gitPull(
        path: String,
        strategy: GitPullStrategyDto,
        autoStash: Bool,
        remote: String?,
        branch: String?,
        monitor: KiteCapabilityGitProgressMonitor
    ) throws -> String {
        let strategyValue: String
        switch strategy {
        case .merge: strategyValue = "merge"
        case .rebase: strategyValue = "rebase"
        case .fastForwardOnly: strategyValue = "fast_forward_only"
        }
        var arguments: [String: Any] = [
            "schema_version": 1,
            "repository": path,
            "strategy": strategyValue,
            "auto_stash": autoStash,
            "wait_ms": 30_000,
        ]
        if let remote { arguments["remote"] = remote }
        if let branch { arguments["branch"] = branch }
        let operation = try runVcsOperation("git_pull", arguments: arguments, monitor: monitor)
        return kiteOperationMessage(operation)
    }

    func gitPush(
        path: String,
        options: GitPushOptionsDto,
        monitor: KiteCapabilityGitProgressMonitor
    ) throws -> String {
        var arguments: [String: Any] = [
            "schema_version": 1,
            "repository": path,
            "include_tags": options.includeTags,
            "force_with_lease": options.forceWithLease,
            "wait_ms": 30_000,
        ]
        if let remote = options.remote { arguments["remote"] = remote }
        if let branch = options.branch { arguments["branch"] = branch }
        if let commit = options.upToCommit { arguments["up_to_commit"] = commit }
        let operation = try runVcsOperation("git_push", arguments: arguments, monitor: monitor)
        return kiteOperationMessage(operation)
    }

    func svnWorkingCopyRoot(path: String) -> String? {
        guard let result = try? invoke("svn_status", arguments: [
            "schema_version": 1,
            "repository": path,
            "scope": NSNull(),
            "include_unversioned": true,
            "include_ignored": false,
            "include_externals": false,
        ], timeoutMs: 35_000) else {
            return nil
        }
        let workingCopy = result.object["working_copy"] as? [String: Any] ?? [:]
        return workingCopy["root"] as? String
    }

    func runVcsShortcut(
        tool: VcsToolDto,
        operation: VcsOperationDto,
        path: String,
        cancellation: VcsCancellation? = nil
    ) throws -> String {
        let repository: String
        if tool == .git {
            repository = gitRepositoryRoot(path: path) ?? path
        } else {
            repository = svnWorkingCopyRoot(path: path) ?? path
        }
        let scope = vcsScope(path: path, repository: repository)
        let toolName: String
        let arguments: [String: Any]
        switch (tool, operation) {
        case (.git, .add):
            toolName = "git_stage"
            arguments = ["schema_version": 1, "repository": repository,
                "targets": [["path": repositoryRelativePath(path: path, root: repository), "selection": ["kind": "all"]]], "wait_ms": 30_000]
        case (.git, .unstage):
            toolName = "git_unstage"
            arguments = ["schema_version": 1, "repository": repository,
                "targets": [["path": repositoryRelativePath(path: path, root: repository), "selection": ["kind": "all"]]], "wait_ms": 30_000]
        case (.git, .commit(let message)):
            toolName = "git_commit"
            arguments = ["schema_version": 1, "repository": repository, "message": message, "wait_ms": 30_000]
        case (.git, .fetch):
            toolName = "git_fetch"
            arguments = ["schema_version": 1, "repository": repository,
                "remote": NSNull(), "all_remotes": false, "prune": true, "include_tags": false, "wait_ms": 30_000]
        case (.git, .pull):
            toolName = "git_pull"
            arguments = ["schema_version": 1, "repository": repository,
                "strategy": "fast_forward_only", "auto_stash": true, "wait_ms": 30_000]
        case (.git, .push):
            toolName = "git_push"
            arguments = ["schema_version": 1, "repository": repository,
                "include_tags": false, "force_with_lease": false, "wait_ms": 30_000]
        case (.git, .clean):
            toolName = "git_clean"
            arguments = ["schema_version": 1, "repository": repository,
                "scope": ["kind": "repository"], "include_ignored": false, "wait_ms": 30_000]
        case (.svn, .add):
            toolName = "svn_add"
            arguments = ["schema_version": 1, "repository": repository,
                "scope": scope, "depth": NSNull(), "no_ignore": true, "force": false, "wait_ms": 30_000]
        case (.svn, .revert):
            toolName = "svn_revert"
            arguments = ["schema_version": 1, "repository": repository,
                "scope": scope, "depth": NSNull(), "wait_ms": 30_000]
        case (.svn, .commit(let message)):
            toolName = "svn_commit"
            arguments = ["schema_version": 1, "repository": repository,
                "scope": scope, "message": message, "include_unversioned": false, "wait_ms": 30_000]
        case (.svn, .update):
            toolName = "svn_update"
            arguments = ["schema_version": 1, "repository": repository,
                "scope": NSNull(), "revision": NSNull(), "depth": NSNull(), "ignore_externals": true,
                "force": false, "conflict_policy": "postpone", "wait_ms": 30_000]
        case (.svn, .cleanup):
            toolName = "svn_cleanup"
            arguments = ["schema_version": 1, "repository": repository,
                "remove_unversioned": false, "remove_ignored": false, "fix_recorded_timestamps": true,
                "vacuum_pristines": false, "wait_ms": 30_000]
        case (.svn, .lock):
            toolName = "svn_lock"
            arguments = ["schema_version": 1, "repository": repository,
                "scope": scope, "comment": NSNull(), "steal": false, "wait_ms": 30_000]
        case (.svn, .unlock):
            toolName = "svn_unlock"
            arguments = ["schema_version": 1, "repository": repository,
                "scope": scope, "break_lock": false, "wait_ms": 30_000]
        default:
            throw KiteCapabilityClientError.operationFailed("该 VCS 动作尚未定义 Core capability。")
        }
        let operationValue = try runVcsOperation(toolName, arguments: arguments, cancellation: cancellation)
        return kiteOperationMessage(operationValue)
    }

    func vcsQueryText(tool: VcsToolDto, path: String, query: VcsQueryDto) throws -> String {
        let repository: String
        if tool == .git {
            repository = gitRepositoryRoot(path: path) ?? path
        } else {
            repository = svnWorkingCopyRoot(path: path) ?? path
        }
        let scope = vcsScope(path: path, repository: repository)
        let result: KiteCapabilityResult
        if tool == .git, query == .diff {
            result = try invoke("git_diff", arguments: [
                "schema_version": 1, "repository": repository, "scope": scope, "wait_ms": 30_000,
            ], timeoutMs: 35_000)
        } else if tool == .git {
            result = try invoke("git_history", arguments: [
                "schema_version": 1, "repository": repository, "scope": scope,
                "filters": NSNull(), "include_graph": false, "limit": 200, "wait_ms": 30_000,
            ], timeoutMs: 35_000)
        } else if query == .diff {
            result = try invoke("svn_diff", arguments: [
                "schema_version": 1, "repository": repository, "scope": scope, "wait_ms": 30_000,
            ], timeoutMs: 35_000)
        } else {
            result = try invoke("svn_history", arguments: [
                "schema_version": 1, "repository": repository, "scope": scope,
                "limit": 200, "include_changed_paths": true, "wait_ms": 30_000,
            ], timeoutMs: 35_000)
        }
        return try prettyJSON(result.data)
    }

    private func runVcsOperation(
        _ tool: String,
        arguments: [String: Any],
        monitor: KiteCapabilityGitProgressMonitor? = nil,
        cancellation: VcsCancellation? = nil
    ) throws -> [String: Any] {
        let result = try invoke(tool, arguments: arguments, mutating: true, timeoutMs: 300_000)
        var operation = result.object["operation"] as? [String: Any] ?? result.object
        var state = kiteString(operation, "state", fallback: "")
        let operationID = kiteString(operation, "operation_id", fallback: "")
        monitor?.update(operation: operation, tool: tool)
        var cancellationSent = false
        while !["succeeded", "partial", "failed", "cancelled", "timed_out"].contains(state) {
            if (monitor?.cancelRequested == true || cancellation?.isCancelled() == true) && !cancellationSent {
                _ = try? invoke("vcs_operation_cancel", arguments: [
                    "operation_id": operationID,
                    "reason": "macos-ui-cancel",
                    "wait_ms": 250,
                ], mutating: true)
                cancellationSent = true
            }
            Thread.sleep(forTimeInterval: 0.15)
            let status = try invoke("vcs_operation_status", arguments: [
                "operation_id": operationID,
                "after_event_seq": NSNull(), "wait_ms": 1_000, "include_events": false,
            ])
            operation = status.object["operation"] as? [String: Any] ?? status.object
            state = kiteString(operation, "state", fallback: state)
            monitor?.update(operation: operation, tool: tool)
        }
        if state == "partial" {
            return operation
        }
        if ["failed", "cancelled", "timed_out"].contains(state) {
            let error = operation["error"] as? [String: Any] ?? [:]
            throw KiteCapabilityClientError.operationFailed(
                kiteString(error, "message", fallback: "VCS 操作未成功：\(state)")
            )
        }
        return operation
    }

    private func parseGitStatus(
        _ data: [String: Any],
        includeIgnored: Bool
    ) throws -> GitRepositoryChangesDto {
        let repository = data["repository"] as? [String: Any] ?? [:]
        let changes = data["changes"] as? [String: Any] ?? [:]
        let head = repository["head"] as? [String: Any] ?? [:]
        var files: [GitChangeFileDto] = []
        let groups: [(String, GitChangeGroupDto)] = [
            ("staged", .staged), ("unstaged", .unstaged), ("conflicted", .conflicted),
            ("untracked", .untracked), ("ignored", .ignored),
        ]
        for (key, group) in groups {
            for entry in changes[key] as? [[String: Any]] ?? [] {
                let status = kiteString(entry, "status", fallback: "modified")
                files.append(GitChangeFileDto(
                    path: kiteString(entry, "path", fallback: ""),
                    oldPath: entry["old_path"] as? String,
                    group: group,
                    status: status,
                    statusCode: gitStatusCode(status)
                ))
            }
        }
        let warning = (data["warnings"] as? [[String: Any]] ?? []).first.map {
            kiteString($0, "message", fallback: "")
        } ?? nil
        return GitRepositoryChangesDto(
            repositoryRoot: kiteString(repository, "work_tree", fallback: ""),
            branch: head["name"] as? String,
            headShortHash: head["short_oid"] as? String,
            upstream: repository["upstream"] as? String,
            ahead: UInt32(clamping: kiteUInt64(repository, "ahead")),
            behind: UInt32(clamping: kiteUInt64(repository, "behind")),
            operation: repository["operation"] as? String,
            files: files,
            stagedCount: UInt32(files.filter { $0.group == .staged }.count),
            unstagedCount: UInt32(files.filter { $0.group == .unstaged }.count),
            untrackedCount: UInt32(files.filter { $0.group == .untracked }.count),
            conflictedCount: UInt32(files.filter { $0.group == .conflicted }.count),
            ignoredCount: UInt32(files.filter { $0.group == .ignored }.count),
            crlfWarning: warning,
            includesIgnored: includeIgnored
        )
    }

    private func parseGitDiff(
        _ data: [String: Any],
        path: String,
        scope: GitDiffScopeDto
    ) throws -> GitFileChangesDiffDto {
        guard let file = (data["files"] as? [[String: Any]])?.first else {
            return GitFileChangesDiffDto(
                path: path, oldPath: nil, scope: scope, hunks: [],
                binary: false, truncated: false, lineEndingWarning: nil
            )
        }
        let hunks = (file["hunks"] as? [[String: Any]] ?? []).map { hunk -> GitDiffHunkDto in
            let lines = (hunk["lines"] as? [[String: Any]] ?? []).map { line -> GitHunkLineDto in
                let kind: GitHunkLineKindDto
                switch kiteString(line, "kind", fallback: "context") {
                case "added": kind = .added
                case "removed": kind = .removed
                default: kind = .context
                }
                return GitHunkLineDto(
                    kind: kind,
                    text: kiteString(line, "text", fallback: ""),
                    oldLine: optionalUInt32(line["old_line"]),
                    newLine: optionalUInt32(line["new_line"])
                )
            }
            let index = UInt32(clamping: kiteUInt64(hunk, "index"))
            return GitDiffHunkDto(
                index: index,
                header: kiteString(hunk, "header", fallback: ""),
                oldStart: UInt32(clamping: kiteUInt64(hunk, "old_start")),
                oldCount: UInt32(clamping: kiteUInt64(hunk, "old_count")),
                newStart: UInt32(clamping: kiteUInt64(hunk, "new_start")),
                newCount: UInt32(clamping: kiteUInt64(hunk, "new_count")),
                lines: lines,
                selections: lines.filter { $0.kind != .context }.map {
                    GitLineSelectionDto(hunkIndex: index, oldLine: $0.oldLine, newLine: $0.newLine)
                }
            )
        }
        let warning = (data["warnings"] as? [[String: Any]] ?? []).first.map {
            kiteString($0, "message", fallback: "")
        } ?? nil
        return GitFileChangesDiffDto(
            path: kiteString(file, "path", fallback: path),
            oldPath: file["old_path"] as? String,
            scope: scope,
            hunks: hunks,
            binary: kiteBool(file, "binary", fallback: false),
            truncated: kiteBool(file, "truncated", fallback: false),
            lineEndingWarning: warning
        )
    }

    // MARK: - Content capabilities

    func documentResolve(
        path: String,
        providerHint: String? = nil
    ) throws -> KiteDocumentDescriptor {
        do {
            var arguments: [String: Any] = ["path": path]
            if let providerHint, !providerHint.isEmpty {
                arguments["provider_hint"] = providerHint
            }
            let result = try invoke("document_resolve", arguments: arguments, timeoutMs: 30_000)
            return try parseDocumentDescriptor(result.object["document"])
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func documentProviders() throws -> [[String: Any]] {
        do {
            let result = try invoke("document_providers_list", arguments: [
                "include_extensions": true,
                "include_mime_types": true,
            ], timeoutMs: 30_000)
            return result.object["providers"] as? [[String: Any]] ?? []
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func logicalContentSHA256(_ text: String) -> String {
        let normalized = text
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        return SHA256.hash(data: Data(normalized.utf8))
            .map { String(format: "%02x", $0) }
            .joined()
    }

    func documentContentSHA256(_ content: String, providerID: String) -> String {
        if providerID == "xmind" {
            return SHA256.hash(data: Data(content.utf8))
                .map { String(format: "%02x", $0) }
                .joined()
        }
        return logicalContentSHA256(content)
    }

    func previewInspect(
        path: String,
        includeContent: Bool = true,
        includeImageData: Bool = false,
        maxTextChars: UInt64 = 6_000,
        maxImageWidth: UInt64 = 1_920,
        maxImageHeight: UInt64 = 1_440
    ) throws -> KitePreviewInspection {
        do {
            let result = try invoke("preview_inspect", arguments: [
                "path": path,
                "include_content": includeContent,
                "max_text_chars": maxTextChars,
                "max_image_width": maxImageWidth,
                "max_image_height": maxImageHeight,
                "include_image_data": includeImageData,
            ], timeoutMs: 30_000)
            return try parsePreviewInspection(result.object)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func openDocument(
        path: String,
        mode: String = "edit",
        providerHint: String? = nil,
        includeContent: Bool = true,
        idempotencyKey: String? = nil
    ) throws -> KiteDocumentOpenOutcome {
        do {
            var arguments: [String: Any] = [
                "path": path,
                "mode": mode,
                "include_content": includeContent,
            ]
            if let providerHint { arguments["provider_hint"] = providerHint }
            let result = try invoke(
                "document_open",
                arguments: arguments,
                mutating: true,
                idempotencyKey: idempotencyKey,
                timeoutMs: 60_000
            )
            return try parseDocumentOpenOutcome(result.object)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func openUntitledDocument(
        displayName: String,
        contentClass: String = "plain_text",
        language: String = "text",
        providerHint: String? = nil,
        initialContent: String = "",
        idempotencyKey: String
    ) throws -> KiteDocumentSession {
        do {
            var arguments: [String: Any] = [
                "path": NSNull(),
                "mode": "edit",
                "include_content": true,
                "untitled": [
                    "display_name": displayName,
                    "content_class": contentClass,
                    "language": language,
                    "initial_content": initialContent,
                ],
            ]
            if let providerHint { arguments["provider_hint"] = providerHint }
            let result = try invoke(
                "document_open",
                arguments: arguments,
                mutating: true,
                idempotencyKey: idempotencyKey,
                timeoutMs: 30_000
            )
            switch try parseDocumentOpenOutcome(result.object) {
            case .opened(let session):
                return session
            case .externalRequired:
                throw KiteCapabilityClientError.invalidResponse("未命名文档被解析为外部打开。")
            }
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func documentStatus(
        documentID: String,
        workingCopySHA256: String?,
        checkExternal: Bool = true
    ) throws -> KiteDocumentSession {
        do {
            var arguments: [String: Any] = [
                "document_id": documentID,
                "check_external": checkExternal,
            ]
            if let workingCopySHA256 {
                arguments["working_copy_sha256"] = workingCopySHA256
            }
            let result = try invoke("document_status", arguments: arguments, timeoutMs: 30_000)
            return try parseDocumentSession(result.object)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func saveDocument(
        _ session: KiteDocumentSession,
        text: String,
        idempotencyKey: String? = nil
    ) throws -> KiteDocumentSession {
        do {
            let result = try invoke("document_save", arguments: [
                "document_id": session.descriptor.documentID,
                "expected_revision": session.state.revision,
                "mode": "save",
                "content": text,
                "content_sha256": documentContentSHA256(
                    text,
                    providerID: session.descriptor.providerID
                ),
            ], mutating: true, idempotencyKey: idempotencyKey, timeoutMs: 60_000)
            return try parseDocumentSession(result.object)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func documentDestinationSHA256(_ path: String) throws -> String {
        guard let hash = try previewInspect(path: path, includeContent: false, includeImageData: false,
            maxTextChars: 1, maxImageWidth: 1, maxImageHeight: 1).diskSHA256 else {
            throw KiteCapabilityClientError.invalidResponse("无法读取另存为目标指纹。")
        }
        return hash
    }

    func saveDocumentAs(
        _ session: KiteDocumentSession,
        text: String,
        destinationPath: String,
        overwriteConfirmed: Bool,
        confirmedTargetSHA256: String? = nil,
        idempotencyKey: String? = nil
    ) throws -> KiteDocumentSession {
        do {
            let targetDiskSHA256 = try confirmedTargetSHA256 ?? (
                overwriteConfirmed && FileManager.default.fileExists(atPath: destinationPath)
                    ? documentDestinationSHA256(destinationPath) : nil
            )
            var arguments: [String: Any] = [
                "document_id": session.descriptor.documentID,
                "expected_revision": session.state.revision,
                "mode": "save_as",
                "destination_path": destinationPath,
                "content": text,
                "content_sha256": documentContentSHA256(
                    text,
                    providerID: session.descriptor.providerID
                ),
                "overwrite": targetDiskSHA256 != nil && overwriteConfirmed,
            ]
            if let targetDiskSHA256 {
                arguments["expected_target_disk_sha256"] = targetDiskSHA256
            }
            let result = try invoke(
                "document_save",
                arguments: arguments,
                mutating: true,
                confirmed: overwriteConfirmed,
                idempotencyKey: idempotencyKey,
                timeoutMs: 60_000
            )
            return try parseDocumentSession(result.object)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func overwriteExternalDocument(
        _ session: KiteDocumentSession,
        text: String,
        idempotencyKey: String? = nil
    ) throws -> KiteDocumentSession {
        do {
            guard let changeToken = session.state.changeToken else {
                throw KiteCapabilityClientError.invalidResponse("外部修改 token 缺失，请先刷新状态。")
            }
            let result = try invoke("document_save", arguments: [
                "document_id": session.descriptor.documentID,
                "expected_revision": session.state.revision,
                "mode": "overwrite_external",
                "content": text,
                "content_sha256": documentContentSHA256(
                    text,
                    providerID: session.descriptor.providerID
                ),
                "change_token": changeToken,
            ], mutating: true, confirmed: true, idempotencyKey: idempotencyKey, timeoutMs: 60_000)
            return try parseDocumentSession(result.object)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func recoverDocument(
        _ session: KiteDocumentSession,
        action: String,
        path: String? = nil,
        includeContent: Bool = false,
        confirmed: Bool = false,
        idempotencyKey: String? = nil
    ) throws -> KiteDocumentSession {
        do {
            var arguments: [String: Any] = [
                "document_id": session.descriptor.documentID,
                "expected_revision": session.state.revision,
                "action": action,
                "include_content": includeContent,
            ]
            if let workingCopySHA256 = session.state.workingCopySHA256 {
                arguments["working_copy_sha256"] = workingCopySHA256
            }
            if let changeToken = session.state.changeToken {
                arguments["change_token"] = changeToken
            }
            if let path { arguments["path"] = path }
            let result = try invoke(
                "document_recover",
                arguments: arguments,
                mutating: true,
                confirmed: confirmed,
                idempotencyKey: idempotencyKey,
                timeoutMs: 60_000
            )
            return try parseDocumentSession(result.object)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func closeDocument(
        _ session: KiteDocumentSession,
        discardDirty: Bool,
        idempotencyKey: String? = nil
    ) throws {
        do {
            var arguments: [String: Any] = [
                "document_id": session.descriptor.documentID,
                "expected_revision": session.state.revision,
                "dirty_policy": discardDirty ? "discard" : "error",
            ]
            if let workingCopySHA256 = session.state.workingCopySHA256 {
                arguments["working_copy_sha256"] = workingCopySHA256
            }
            _ = try invoke(
                "document_close",
                arguments: arguments,
                mutating: true,
                confirmed: discardDirty,
                idempotencyKey: idempotencyKey,
                timeoutMs: 30_000
            )
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func saveTextAs(
        _ text: String,
        destinationPath: String,
        overwriteConfirmed: Bool,
        idempotencyKey: String? = nil
    ) throws -> String {
        let baseKey = idempotencyKey ?? UUID().uuidString
        let displayName = URL(fileURLWithPath: destinationPath).lastPathComponent
        let session = try openUntitledDocument(
            displayName: displayName.isEmpty ? "Untitled.txt" : displayName,
            initialContent: "",
            idempotencyKey: baseKey + "-open"
        )
        do {
            let saved = try saveDocumentAs(
                session,
                text: text,
                destinationPath: destinationPath,
                overwriteConfirmed: overwriteConfirmed,
                idempotencyKey: baseKey + "-save"
            )
            try closeDocument(saved, discardDirty: false, idempotencyKey: baseKey + "-close")
            return destinationPath
        } catch {
            _ = try? closeDocument(session, discardDirty: true, idempotencyKey: baseKey + "-abort-close")
            throw error
        }
    }

    func materializeAgentDraft(
        text: String,
        suggestedName: String
    ) throws -> String {
        let root = FileManager.default.urls(
            for: .applicationSupportDirectory,
            in: .userDomainMask
        ).first?.appendingPathComponent("Kite", isDirectory: true)
            .appendingPathComponent("agent", isDirectory: true)
            .appendingPathComponent("drafts", isDirectory: true)
            ?? FileManager.default.temporaryDirectory.appendingPathComponent("KiteAgentDrafts", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let name = sanitizedAgentFileName(suggestedName)
        var target = root.appendingPathComponent(name)
        if FileManager.default.fileExists(atPath: target.path) {
            let url = URL(fileURLWithPath: name)
            let stem = url.deletingPathExtension().lastPathComponent
            let ext = url.pathExtension
            for index in 2..<10_000 {
                let candidate = ext.isEmpty ? "\(stem)-\(index)" : "\(stem)-\(index).\(ext)"
                target = root.appendingPathComponent(candidate)
                if !FileManager.default.fileExists(atPath: target.path) { break }
            }
        }
        return try saveTextAs(text, destinationPath: target.path, overwriteConfirmed: false)
    }

    func archiveCreate(
        source: String,
        format: String,
        idempotencyKey: String? = nil
    ) throws -> KiteOperationSnapshot {
        do {
            let result = try invoke("archive_create", arguments: [
                "sources": [source],
                "destination_mode": "auto",
                "format": format.replacingOccurrences(of: ".", with: "_"),
                "overwrite": "unique",
                "wait_ms": 0,
            ], mutating: true, confirmed: true, idempotencyKey: idempotencyKey, timeoutMs: 30_000)
            return try parseOperationSnapshot(result)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func archiveExtract(
        source: String,
        destinationDirectory: String?,
        idempotencyKey: String? = nil
    ) throws -> KiteOperationSnapshot {
        do {
            var arguments: [String: Any] = [
                "source": source,
                "destination_mode": destinationDirectory == nil ? "auto_folder" : "explicit_directory",
                "overwrite": destinationDirectory == nil ? "unique" : "fail",
                "wait_ms": 0,
            ]
            if let destinationDirectory {
                arguments["destination_directory"] = destinationDirectory
            }
            let result = try invoke("archive_extract", arguments: arguments, mutating: true,
                                    confirmed: true, idempotencyKey: idempotencyKey, timeoutMs: 30_000)
            return try parseOperationSnapshot(result)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func archiveStatus(
        operationID: String,
        afterEventSeq: UInt64 = 0,
        waitMs: UInt64 = 1_000,
        includeEvents: Bool = true
    ) throws -> KiteOperationSnapshot {
        do {
            let result = try invoke("archive_status", arguments: [
                "operation_id": operationID,
                "after_event_seq": afterEventSeq,
                "wait_ms": waitMs,
                "include_events": includeEvents,
            ], timeoutMs: 35_000)
            return try parseOperationSnapshot(result, inheritedChanged: false)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func archiveCancel(
        operationID: String,
        waitMs: UInt64 = 5_000,
        idempotencyKey: String? = nil
    ) throws -> KiteOperationSnapshot {
        do {
            let result = try invoke("archive_cancel", arguments: [
                "operation_id": operationID,
                "wait_ms": waitMs,
            ], mutating: true, confirmed: true, idempotencyKey: idempotencyKey, timeoutMs: 35_000)
            return try parseOperationSnapshot(result)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func updaterCheck(
        channel: String = "auto",
        downloadRoute: String = "",
        target: String = "auto",
        includeReleaseNotes: Bool = true
    ) throws -> KiteUpdaterCheck {
        do {
            let result = try invoke("updater_check", arguments: [
                "schema_version": 1,
                "channel": channel,
                "download_route": downloadRoute,
                "target": target,
                "timeout_ms": 30_000,
                "include_release_notes": includeReleaseNotes,
            ], timeoutMs: 35_000)
            let current = result.object["current"] as? [String: Any] ?? [:]
            let latest = result.object["latest"] as? [String: Any] ?? [:]
            let support = result.object["install_support"] as? [String: Any] ?? [:]
            let artifact: KiteUpdaterArtifact?
            if let artifactObject = result.object["artifact"] as? [String: Any] {
                artifact = KiteUpdaterArtifact(object: artifactObject)
            } else {
                artifact = nil
            }
            return KiteUpdaterCheck(
                currentVersion: kiteString(current, "version", fallback: ""),
                latestVersion: kiteString(latest, "version", fallback: ""),
                releaseURL: kiteString(latest, "release_url", fallback: ""),
                releaseNotes: kiteString(latest, "release_notes", fallback: ""),
                updateAvailable: kiteBool(result.object, "update_available", fallback: false),
                reason: kiteString(result.object, "reason", fallback: ""),
                source: kiteString(result.object, "source", fallback: ""),
                routeUsed: KiteUpdaterRouteStatus(value: result.object["route_used"]),
                artifact: artifact,
                installSupported: kiteBool(support, "supported", fallback: false),
                installTargetPath: support["target_path"] as? String
            )
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func updaterDownload(
        artifact: KiteUpdaterArtifact,
        downloadRoute: String = "",
        resumePolicy: String = "auto",
        idempotencyKey: String? = nil
    ) throws -> KiteOperationSnapshot {
        do {
            let result = try invoke("updater_download", arguments: [
                "schema_version": 1,
                "artifact": artifact.jsonObject,
                "download_route": downloadRoute,
                "resume_policy": resumePolicy,
                "wait_ms": 0,
            ], mutating: true, idempotencyKey: idempotencyKey, timeoutMs: 35_000)
            return try parseOperationSnapshot(result)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func updaterVerify(
        artifactPath: String,
        artifact: KiteUpdaterArtifact,
        idempotencyKey: String? = nil
    ) throws -> KiteOperationSnapshot {
        do {
            let result = try invoke("updater_verify", arguments: [
                "schema_version": 1,
                "artifact_path": artifactPath,
                "expected": artifact.jsonObject,
                "wait_ms": 0,
            ], mutating: true, confirmed: true, idempotencyKey: idempotencyKey, timeoutMs: 35_000)
            return try parseOperationSnapshot(result)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func updaterInstall(
        artifactPath: String,
        artifact: KiteUpdaterArtifact,
        confirmedVersion: String,
        idempotencyKey: String? = nil
    ) throws -> KiteOperationSnapshot {
        do {
            let result = try invoke("updater_install", arguments: [
                "schema_version": 1,
                "artifact_path": artifactPath,
                "artifact": artifact.jsonObject,
                "confirmed_version": confirmedVersion,
                "restart": true,
                "wait_for_handoff_ms": 10_000,
            ], mutating: true, confirmed: true, idempotencyKey: idempotencyKey, timeoutMs: 35_000)
            return try parseOperationSnapshot(result)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func updaterStatus(
        operationID: String,
        afterEventSeq: UInt64 = 0,
        waitMs: UInt64 = 1_000,
        includeEvents: Bool = false
    ) throws -> KiteOperationSnapshot {
        do {
            let result = try invoke("updater_status", arguments: [
                "schema_version": 1,
                "operation_id": operationID,
                "after_event_seq": afterEventSeq,
                "wait_ms": waitMs,
                "include_events": includeEvents,
            ], timeoutMs: 35_000)
            return try parseOperationSnapshot(result, inheritedChanged: false)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    func updaterCancel(
        operationID: String,
        reason: String = "macos-ui-cancel",
        waitMs: UInt64 = 5_000,
        idempotencyKey: String? = nil
    ) throws -> KiteOperationSnapshot {
        do {
            let result = try invoke("updater_cancel", arguments: [
                "schema_version": 1,
                "operation_id": operationID,
                "reason": reason,
                "wait_ms": waitMs,
            ], mutating: true, confirmed: true, idempotencyKey: idempotencyKey, timeoutMs: 35_000)
            return try parseOperationSnapshot(result)
        } catch {
            throw KiteCapabilityFailure.project(error)
        }
    }

    // MARK: - Parsing helpers

    private func parseSession(_ session: [String: Any]) -> SessionStateDto? {
        var tabs: [SessionTabDto] = []
        var workbenchTabs: [WorkbenchTab] = []
        var activeTab: UInt32 = 0
        var activeWorkbenchTab: String?
        let activeWorkspace = session["active_workspace_id"] as? String
        for workspace in session["workspaces"] as? [[String: Any]] ?? [] {
            let kind = kiteString(workspace, "kind", fallback: "")
            if activeWorkspace == (workspace["workspace_id"] as? String) {
                activeWorkbenchTab = kind
            }
            if kind == "files" {
                let activeTabID = workspace["active_tab_id"] as? String
                for (index, tab) in (workspace["tabs"] as? [[String: Any]] ?? []).enumerated() {
                    let state = tab["state"] as? [String: Any] ?? [:]
                    if activeTabID == (tab["tab_id"] as? String) { activeTab = UInt32(index) }
                    tabs.append(SessionTabDto(
                        currentDirectory: kiteString(state, "current_directory", fallback: ""),
                        viewMode: kiteString(state, "view_mode", fallback: "columns"),
                        showPathBar: kiteBool(state, "show_path_bar", fallback: true)
                    ))
                }
            } else if kind == "documents" {
                let documents = (workspace["tabs"] as? [[String: Any]] ?? []).compactMap { tab -> DocumentTab? in
                    let state = tab["state"] as? [String: Any] ?? [:]
                    let path = kiteString(state, "path", fallback: "")
                    guard !path.isEmpty else { return nil }
                    return DocumentTab(
                        documentId: kiteString(tab, "tab_id", fallback: path),
                        path: path,
                        providerId: kiteString(state, "provider_id", fallback: "text"),
                        viewState: state["view_state"] as? String
                    )
                }
                let activeDocument = (workspace["tabs"] as? [[String: Any]] ?? [])
                    .first { kiteString($0, "tab_id", fallback: "") == (workspace["active_tab_id"] as? String) }
                    .map { kiteString($0, "tab_id", fallback: "") }
                workbenchTabs.append(WorkbenchTab(
                    id: "documents", kind: .documents, title: "Documents", closable: false,
                    documents: documents, activeDocumentTab: activeDocument ?? documents.first?.documentId
                ))
            } else if kind == "git" {
                workbenchTabs.append(WorkbenchTab(
                    id: "git", kind: .git, title: "Git", closable: false,
                    documents: [], activeDocumentTab: nil
                ))
            }
        }
        if !workbenchTabs.contains(where: { $0.kind == .files }) {
            workbenchTabs.insert(WorkbenchTab(
                id: "files", kind: .files, title: "Files", closable: false,
                documents: [], activeDocumentTab: nil
            ), at: 0)
        }
        if !workbenchTabs.contains(where: { $0.kind == .documents }) {
            workbenchTabs.append(WorkbenchTab(
                id: "documents", kind: .documents, title: "Documents", closable: false,
                documents: [], activeDocumentTab: nil
            ))
        }
        let windows = (session["git_client_windows"] as? [[String: Any]] ?? []).map { window in
            GitClientWindowSessionDto(
                repositoryRoot: kiteString(window, "repository_root", fallback: ""),
                width: UInt32(clamping: kiteUInt64(window, "width", fallback: 1_180)),
                height: UInt32(clamping: kiteUInt64(window, "height", fallback: 760)),
                changesRatioBp: UInt16(clamping: kiteUInt64(window, "changes_ratio_bp", fallback: 3_300)),
                detailsRatioBp: UInt16(clamping: kiteUInt64(window, "details_ratio_bp", fallback: 2_900)),
                consoleRatioBp: UInt16(clamping: kiteUInt64(window, "console_ratio_bp", fallback: 1_800)),
                consoleExpanded: kiteBool(window, "console_expanded", fallback: true),
                lastView: kiteString(window, "last_view", fallback: "changes")
            )
        }
        if tabs.isEmpty && windows.isEmpty { return nil }
        return SessionStateDto(
            schemaVersion: UInt32(clamping: kiteUInt64(session, "schema_version", fallback: 2)),
            activeTab: activeTab,
            tabs: tabs,
            workbenchTabs: workbenchTabs,
            activeWorkbenchTab: activeWorkbenchTab,
            gitClientWindows: windows
        )
    }

    func makeSessionDocument(_ state: SessionStateDto) -> [String: Any] {
        let filesTabs = state.tabs.enumerated().map { index, tab -> [String: Any] in
            [
                "tab_id": "tab-\(index + 1)",
                "kind": "files",
                "title": URL(fileURLWithPath: tab.currentDirectory).lastPathComponent,
                "state": [
                    "schema": "kite.files.tab",
                    "schema_version": 1,
                    "current_directory": tab.currentDirectory,
                    "view_mode": tab.viewMode,
                    "show_path_bar": tab.showPathBar,
                ],
            ]
        }
        let documentsTab = state.workbenchTabs.first { $0.kind == .documents }
        let documents = (documentsTab?.documents ?? []).map { document -> [String: Any] in
            var documentState: [String: Any] = [
                "path": document.path,
                "provider_id": document.providerId,
            ]
            if let viewState = document.viewState { documentState["view_state"] = viewState }
            return [
                "tab_id": document.documentId,
                "kind": "documents",
                "title": URL(fileURLWithPath: document.path).lastPathComponent,
                "state": [
                    "schema": "kite.document.tab",
                    "schema_version": 1,
                ].merging(documentState) { _, new in new },
            ]
        }
        let activeWorkspace: String
        switch state.activeWorkbenchTab {
        case "documents": activeWorkspace = "workspace-documents"
        case "git": activeWorkspace = "workspace-git"
        default: activeWorkspace = "workspace-files"
        }
        let windows = state.gitClientWindows.map { window -> [String: Any] in
            [
                "repository_root": window.repositoryRoot,
                "width": window.width,
                "height": window.height,
                "changes_ratio_bp": window.changesRatioBp,
                "details_ratio_bp": window.detailsRatioBp,
                "console_ratio_bp": window.consoleRatioBp,
                "console_expanded": window.consoleExpanded,
                "last_view": window.lastView,
            ]
        }
        let activeFilesTabID: Any
        if filesTabs.isEmpty {
            activeFilesTabID = NSNull()
        } else {
            activeFilesTabID = "tab-\(Int(state.activeTab) + 1)"
        }
        let activeDocumentTabID: Any
        if let activeDocumentTab = documentsTab?.activeDocumentTab {
            activeDocumentTabID = activeDocumentTab
        } else {
            activeDocumentTabID = NSNull()
        }
        return [
            "schema_version": state.schemaVersion,
            "active_workspace_id": activeWorkspace,
            "workspaces": [
                [
                    "workspace_id": "workspace-files",
                    "kind": "files",
                    "active_tab_id": activeFilesTabID,
                    "tabs": filesTabs,
                ],
                ["workspace_id": "workspace-git", "kind": "git"],
                [
                    "workspace_id": "workspace-documents",
                    "kind": "documents",
                    "active_tab_id": activeDocumentTabID,
                    "tabs": documents,
                ],
            ],
            "git_client_windows": windows,
        ]
    }

    private func awaitSearchTerminal(
        _ requestId: String,
        epoch: UInt64,
        fallback: String
    ) throws -> [String: Any] {
        let deadline = Date().addingTimeInterval(35)
        while Date() < deadline {
            guard searchIsCurrent(requestId, epoch: epoch) else {
                try cancelSearch(requestId)
                throw CancellationError()
            }
            let status = try invoke("search_status", arguments: [
                "request_id": requestId,
                "include_request_result": true,
            ])
            guard let request = status.object["request"] as? [String: Any] else {
                unregisterSearch(requestId)
                throw KiteCapabilityClientError.invalidResponse("search_status 未返回 request。")
            }
            let state = kiteString(request, "state", fallback: "")
            if ["completed", "failed", "cancelled", "timed_out"].contains(state) {
                unregisterSearch(requestId)
                return try terminalSearchResult(request, fallback: fallback)
            }
            Thread.sleep(forTimeInterval: 0.1)
        }
        try cancelSearch(requestId)
        throw KiteCapabilityClientError.operationFailed("搜索超时：\(fallback)")
    }

    private func terminalSearchResult(_ data: [String: Any], fallback: String) throws -> [String: Any] {
        if kiteString(data, "state", fallback: "") == "failed" {
            let error = data["error"] as? [String: Any] ?? [:]
            throw KiteCapabilityClientError.operationFailed(
                kiteString(error, "message", fallback: fallback)
            )
        }
        guard let result = data["result"] as? [String: Any] else {
            throw KiteCapabilityClientError.operationFailed(fallback)
        }
        return result
    }

    private func registerSearch(_ id: String) -> UInt64 {
        searchCancellation.register(id)
    }

    private func markSearchSubmitted(_ id: String, epoch: UInt64) {
        searchCancellation.markSubmitted(id, epoch: epoch)
    }

    private func searchIsCurrent(_ id: String, epoch: UInt64) -> Bool {
        searchCancellation.isCurrent(id, epoch: epoch)
    }

    private func unregisterSearch(_ id: String) {
        searchCancellation.unregister(id)
    }

    private func isSearchRequestNotFound(_ error: Error) -> Bool {
        guard let kiteError = error as? KiteError,
              case let .Capability(_, code, _, _, _, _) = kiteError else {
            return false
        }
        return code == "SEARCH_REQUEST_NOT_FOUND"
    }

    private func setSessionRevision(_ revision: String?) {
        stateLock.lock()
        sessionRevision = revision
        stateLock.unlock()
    }

    private func currentSessionRevision() -> String? {
        stateLock.lock()
        defer { stateLock.unlock() }
        return sessionRevision
    }
}

private func parseDocumentDescriptor(_ value: Any?) throws -> KiteDocumentDescriptor {
    guard let object = value as? [String: Any] else {
        throw KiteCapabilityClientError.invalidResponse("能力响应缺少 document descriptor。")
    }
    let capabilities = object["capabilities"] as? [String: Any] ?? [:]
    let documentID = kiteString(object, "document_id", fallback: "")
    guard !documentID.isEmpty else {
        throw KiteCapabilityClientError.invalidResponse("document descriptor 缺少 document_id。")
    }
    return KiteDocumentDescriptor(
        documentID: documentID,
        path: object["path"] as? String,
        displayName: kiteString(object, "display_name", fallback: "Untitled"),
        documentKind: kiteString(object, "document_kind", fallback: "unknown"),
        contentClass: kiteString(object, "content_class", fallback: "external"),
        language: kiteString(object, "language", fallback: "text"),
        providerID: kiteString(object, "provider_id", fallback: "external"),
        viewKind: kiteString(object, "view_kind", fallback: "external"),
        matched: kiteString(object, "matched", fallback: "fallback"),
        canEdit: kiteBool(capabilities, "can_edit", fallback: false),
        canSaveAs: kiteBool(capabilities, "can_save_as", fallback: false),
        canExport: kiteBool(capabilities, "can_export", fallback: false),
        reloadOnExternalChange: kiteBool(capabilities, "reload_on_external_change", fallback: false),
        maxInlineBytes: optionalUInt64(capabilities["max_inline_bytes"])
    )
}

private func parseDocumentState(_ value: Any?) throws -> KiteDocumentStateSnapshot {
    guard let object = value as? [String: Any] else {
        throw KiteCapabilityClientError.invalidResponse("文档响应缺少 state。")
    }
    let baseline = object["baseline"] as? [String: Any] ?? [:]
    let disk = object["disk"] as? [String: Any] ?? [:]
    let change = object["external_change"] as? [String: Any]
    return KiteDocumentStateSnapshot(
        revision: kiteString(object, "revision", fallback: ""),
        lifecycle: kiteString(object, "lifecycle", fallback: "open"),
        readOnly: kiteBool(object, "read_only", fallback: false),
        dirty: kiteBool(object, "dirty", fallback: false),
        externalChanged: kiteBool(object, "external_changed", fallback: false),
        saveFailed: kiteBool(object, "save_failed", fallback: false),
        externalChangeAcknowledged: kiteBool(object, "external_change_acknowledged", fallback: false),
        baselineLogicalSHA256: kiteString(baseline, "logical_sha256", fallback: ""),
        baselineDiskSHA256: kiteString(baseline, "disk_sha256", fallback: ""),
        diskSHA256: disk["disk_sha256"] as? String,
        workingCopySHA256: object["working_copy_sha256"] as? String,
        changeToken: change.flatMap { $0["change_token"] as? String },
        externalChangeKind: change.flatMap { $0["kind"] as? String },
        recoveryOptions: (object["recovery_options"] as? [String]) ?? [],
        warnings: (object["warnings"] as? [String]) ?? []
    )
}

private func parseDocumentContent(_ value: Any?) -> KiteDocumentContent? {
    guard let object = value as? [String: Any],
          ["text", "mindmap"].contains(kiteString(object, "kind", fallback: "")) else {
        return nil
    }
    let kind = kiteString(object, "kind", fallback: "text")
    return KiteDocumentContent(
        kind: kind,
        text: kiteString(object, "text", fallback: ""),
        contentJSON: object["content_json"] as? String,
        entryCount: (object["entry_count"] as? NSNumber)?.uint32Value,
        encoding: kiteString(object, "encoding", fallback: "utf-8"),
        lineEnding: kiteString(object, "line_ending", fallback: "lf"),
        hasBOM: kiteBool(object, "has_bom", fallback: false),
        logicalSHA256: kiteString(object, "logical_sha256", fallback: ""),
        byteLen: kiteUInt64(object, "byte_len"),
        truncated: kiteBool(object, "truncated", fallback: false)
    )
}

private func parseDocumentSession(_ object: [String: Any]) throws -> KiteDocumentSession {
    KiteDocumentSession(
        descriptor: try parseDocumentDescriptor(object["document"]),
        state: try parseDocumentState(object["state"]),
        content: parseDocumentContent(object["content"])
    )
}

private func parseDocumentOpenOutcome(_ object: [String: Any]) throws -> KiteDocumentOpenOutcome {
    if kiteString(object, "outcome", fallback: "") == "external_required" {
        return .externalRequired(try parseDocumentDescriptor(object["document"]))
    }
    return .opened(try parseDocumentSession(object))
}

private func parsePreviewInspection(_ object: [String: Any]) throws -> KitePreviewInspection {
    let file = object["file"] as? [String: Any] ?? [:]
    let preview = object["preview"] as? [String: Any] ?? [:]
    let content = preview["content"] as? [String: Any] ?? [:]
    let image = preview["image"] as? [String: Any] ?? [:]
    let warnings = (object["warnings"] as? [[String: Any]] ?? []).map {
        kiteString($0, "message", fallback: kiteString($0, "code", fallback: "preview_warning"))
    }
    return KitePreviewInspection(
        descriptor: try parseDocumentDescriptor(object["document"]),
        diskSHA256: file["disk_sha256"] as? String,
        mode: kiteString(preview, "mode", fallback: "external"),
        text: content.isEmpty ? nil : kiteString(content, "text", fallback: ""),
        textTruncated: kiteBool(content, "truncated", fallback: false),
        imagePNGBase64: image["data_png_base64"] as? String,
        imageWidth: optionalUInt32(image["preview_width"]),
        imageHeight: optionalUInt32(image["preview_height"]),
        reason: preview["reason"] as? String,
        warnings: warnings
    )
}

private func parseOperationSnapshot(
    _ result: KiteCapabilityResult,
    inheritedChanged: Bool? = nil
) throws -> KiteOperationSnapshot {
    let data = result.object
    guard let operation = (data["operation"] as? [String: Any])
        ?? (result.state as? [String: Any]) else {
        throw KiteCapabilityClientError.invalidResponse("能力响应缺少 operation。")
    }
    let progress = operation["progress"] as? [String: Any] ?? [:]
    let partial = operation["partial"] as? [String: Any] ?? [:]
    let resultObject = operation["result"] as? [String: Any]
    let artifact = operation["artifact"] as? [String: Any]
    let error = operation["error"] as? [String: Any]
    let recovery = operation["recovery"] as? [String: Any]
    let events = data["events"] as? [[String: Any]] ?? []
    let unit = kiteString(progress, "unit", fallback: kiteString(progress, "bytes_unit", fallback: ""))
    let completed = optionalUInt64(progress["completed"])
        ?? optionalUInt64(progress["processed_bytes"])
        ?? optionalUInt64(progress["completed_entries"])
        ?? 0
    let total = optionalUInt64(progress["total"])
        ?? optionalUInt64(progress["total_bytes"])
        ?? optionalUInt64(progress["total_entries"])
    return KiteOperationSnapshot(
        operationID: kiteString(operation, "operation_id", fallback: ""),
        tool: kiteString(operation, "tool", fallback: ""),
        state: kiteString(operation, "state", fallback: ""),
        phase: kiteString(operation, "phase", fallback: ""),
        traceID: kiteString(operation, "trace_id", fallback: result.traceId),
        cancelRequested: kiteBool(operation, "cancel_requested", fallback: false),
        progress: KiteOperationProgress(
            completed: completed,
            total: total,
            unit: unit,
            currentStep: progress["current_step"] as? String,
            currentPath: progress["current_path"] as? String,
            indeterminate: kiteBool(progress, "indeterminate", fallback: total == nil)
        ),
        partial: partial,
        result: resultObject,
        artifact: artifact,
        error: error.map {
            KiteOperationFailure(
                kind: kiteString($0, "kind", fallback: ""),
                code: kiteString($0, "code", fallback: ""),
                message: kiteString($0, "message", fallback: "操作失败"),
                retryable: kiteBool($0, "retryable", fallback: false),
                recovery: $0["recovery"] as? String,
                details: $0["details"] as? [String: Any]
            )
        },
        warnings: operation["warnings"] as? [Any] ?? [],
        recovery: recovery,
        events: events,
        nextEventSeq: optionalUInt64(data["next_event_seq"]) ?? 0,
        eventsTruncated: kiteBool(data, "events_truncated", fallback: false),
        changed: inheritedChanged ?? result.changed,
        idempotentReplay: result.idempotentReplay,
        recoveryPoint: result.recoveryPoint
    )
}

private func sanitizedAgentFileName(_ value: String) -> String {
    let invalid = CharacterSet(charactersIn: "/\\:*?\"<>|").union(.controlCharacters)
    let components = value.components(separatedBy: invalid)
    let cleaned = components.joined().trimmingCharacters(in: .whitespacesAndNewlines)
        .trimmingCharacters(in: CharacterSet(charactersIn: "."))
    let limited = String(cleaned.prefix(160))
    return limited.isEmpty ? "agent-result.md" : limited
}

private func kiteDirectoryEntry(_ value: [String: Any]) -> DirectoryEntryDto {
    let path = kiteString(value, "path", fallback: "")
    let isDirectory = kiteBool(value, "is_dir", fallback: false)
    return DirectoryEntryDto(
        path: path,
        name: kiteString(value, "name", fallback: URL(fileURLWithPath: path).lastPathComponent),
        isDirectory: isDirectory,
        size: kiteUInt64(value, "size"),
        modifiedUnixMs: optionalInt64(value["modified_unix_ms"]),
        kindLabel: kiteString(value, "type", fallback: kiteKindLabel(path: path, isDirectory: isDirectory)),
        gitStatus: value["git_status"] as? String,
        svnStatus: value["svn_status"] as? String
    )
}

private func kiteSearchEntry(_ value: [String: Any]) -> DirectoryEntryDto {
    let path = kiteString(value, "path", fallback: "")
    let isDirectory = kiteString(value, "kind", fallback: "") == "folder"
    return DirectoryEntryDto(
        path: path,
        name: kiteString(value, "name", fallback: URL(fileURLWithPath: path).lastPathComponent),
        isDirectory: isDirectory,
        size: kiteUInt64(value, "size_bytes"),
        modifiedUnixMs: optionalInt64(value["modified_at_unix_ms"]),
        kindLabel: kiteKindLabel(path: path, isDirectory: isDirectory),
        gitStatus: nil,
        svnStatus: nil
    )
}

private func kiteKindLabel(path: String, isDirectory: Bool) -> String {
    if isDirectory { return "文件夹" }
    let ext = URL(fileURLWithPath: path).pathExtension.uppercased()
    return ext.isEmpty ? "文件" : "\(ext) 文件"
}

func kiteString(_ object: [String: Any], _ key: String, fallback: String) -> String {
    object[key] as? String ?? fallback
}

func kiteBool(_ object: [String: Any], _ key: String, fallback: Bool) -> Bool {
    if let value = object[key] as? Bool { return value }
    if let value = object[key] as? NSNumber { return value.boolValue }
    return fallback
}

func kiteUInt64(_ object: [String: Any], _ key: String, fallback: UInt64 = 0) -> UInt64 {
    guard let value = object[key] else { return fallback }
    if let value = value as? UInt64 { return value }
    if let value = value as? Int64 { return UInt64(max(0, value)) }
    if let value = value as? Int { return UInt64(max(0, value)) }
    if let value = value as? NSNumber { return UInt64(max(0, value.int64Value)) }
    if let value = value as? String, let parsed = UInt64(value) { return parsed }
    return fallback
}

func optionalUInt64(_ value: Any?) -> UInt64? {
    guard let value, !(value is NSNull), !(value is Bool) else { return nil }
    if let value = value as? UInt64 { return value }
    if let value = value as? Int64 { return value >= 0 ? UInt64(value) : nil }
    if let value = value as? Int { return value >= 0 ? UInt64(value) : nil }
    if let value = value as? NSNumber { return value.int64Value >= 0 ? UInt64(value.int64Value) : nil }
    return nil
}

func optionalInt64(_ value: Any?) -> Int64? {
    guard let value, !(value is NSNull) else { return nil }
    if let value = value as? Int64 { return value }
    if let value = value as? Int { return Int64(value) }
    if let value = value as? NSNumber { return value.int64Value }
    return nil
}

func optionalUInt32(_ value: Any?) -> UInt32? {
    optionalUInt64(value).map { UInt32(clamping: $0) }
}

private func kiteFilePhase(_ value: String) -> FileOperationPhaseDto {
    switch value {
    case "scanning": return .scanning
    case "transferring": return .transferring
    case "deleting_source": return .deletingSource
    case "recycling": return .recycling
    default: return .finishing
    }
}

private func isTerminalFilesState(_ value: String) -> Bool {
    ["completed", "partial", "failed", "cancelled"].contains(value)
}

private func gitStatusCode(_ status: String) -> String {
    switch status {
    case "added": return "A"
    case "deleted": return "D"
    case "renamed": return "R"
    case "untracked": return "?"
    case "ignored": return "!"
    case "conflicted": return "C"
    case "property_modified": return "P"
    case "missing": return "!"
    case "external": return "X"
    case "type_changed": return "T"
    case "copied": return "C"
    default: return "M"
    }
}

private func standardizedPath(_ path: String) -> String {
    URL(fileURLWithPath: path).standardizedFileURL.path
}

private func repositoryRelativePath(path: String, root: String) -> String {
    let normalizedPath = standardizedPath(path)
    let normalizedRoot = standardizedPath(root)
    if normalizedPath == normalizedRoot { return "" }
    let prefix = normalizedRoot.hasSuffix("/") ? normalizedRoot : normalizedRoot + "/"
    guard normalizedPath.hasPrefix(prefix) else { return path }
    return String(normalizedPath.dropFirst(prefix.count)).replacingOccurrences(of: "\\", with: "/")
}

func vcsScope(path: String, repository: String) -> [String: Any] {
    let relative = repositoryRelativePath(path: path, root: repository)
    return relative.isEmpty ? ["kind": "repository"] : ["kind": "paths", "paths": [relative]]
}

enum KiteVcsShortcutDispatch {
    case capability
    case legacyCancellable
}

func vcsShortcutDispatch(for operation: VcsOperationDto) -> KiteVcsShortcutDispatch {
    if case .stash = operation { return .legacyCancellable }
    return .capability
}

private func gitWindowKey(_ repositoryRoot: String) -> String {
    "git:" + standardizedPath(repositoryRoot)
}

private func kiteMessage(_ value: Any, fallback: String) -> String {
    if let text = value as? String, !text.isEmpty { return text }
    if let object = value as? [String: Any] {
        return kiteString(object, "message", fallback: fallback)
    }
    return fallback
}

private func kiteOperationMessage(_ operation: [String: Any]) -> String {
    if kiteString(operation, "state", fallback: "") == "partial" {
        let error = operation["error"] as? [String: Any] ?? [:]
        return kiteString(error, "message", fallback: "操作部分完成")
    }
    if let result = operation["result"] { return kiteMessage(result, fallback: "操作已完成") }
    return "操作已完成"
}

private func prettyJSON(_ value: Any) throws -> String {
    guard JSONSerialization.isValidJSONObject(value) else { return String(describing: value) }
    let data = try JSONSerialization.data(withJSONObject: value, options: [.prettyPrinted, .sortedKeys])
    return String(data: data, encoding: .utf8) ?? String(describing: value)
}

extension SearchKindFilter {
    var capabilityValue: String {
        switch self {
        case .all: return "all"
        case .folders: return "folders"
        case .documents: return "documents"
        case .sourceCode: return "source_code"
        case .markdown: return "markdown"
        case .images: return "images"
        case .media: return "media"
        }
    }
}

extension SearchTimeFilter {
    var capabilitySeconds: UInt64? {
        switch self {
        case .any: return nil
        case .last24Hours: return 86_400
        case .last7Days: return 604_800
        case .last30Days: return 2_592_000
        }
    }
}

private func compactOperationMessage(_ tool: String, state: String) -> String {
    let label = tool.hasPrefix("svn_") ? "SVN" : "Git"
    switch state {
    case "succeeded": return "\(label) 操作完成"
    case "failed", "partial": return "\(label) 操作失败"
    case "cancelled": return "\(label) 操作已取消"
    case "timed_out": return "\(label) 操作超时"
    default: return "正在执行 \(label) 操作"
    }
}