import AppKit

@MainActor
final class KiteWorkbenchCommandRouter {
    static let shared = KiteWorkbenchCommandRouter()

    private weak var model: KiteModel?
    private weak var shellModel: KiteWorkbenchShellModel?
    private weak var documentsWorkspace: KiteDocumentsWorkspaceModel?
    private weak var mainWindow: NSWindow?

    private init() {}

    func register(model: KiteModel, shellModel: KiteWorkbenchShellModel) {
        self.model = model
        self.shellModel = shellModel
    }

    func register(documentsWorkspace: KiteDocumentsWorkspaceModel) {
        self.documentsWorkspace = documentsWorkspace
    }

    func register(mainWindow: NSWindow) {
        self.mainWindow = mainWindow
    }

    var isMainShellKey: Bool {
        mainWindow?.isKeyWindow == true
    }

    var isDocumentsActive: Bool {
        isMainShellKey && shellModel?.mode == .documents
    }

    @discardableResult
    func switchMode(_ mode: KiteWorkbenchMode) -> Bool {
        guard isMainShellKey, let shellModel else { return false }
        shellModel.selectMode(mode)
        return true
    }

    @discardableResult
    func save() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        documentsWorkspace.saveActive()
        return true
    }

    @discardableResult
    func saveAs() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        return documentsWorkspace.saveAsActive()
    }

    @discardableResult
    func showFind(replace: Bool) -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        documentsWorkspace.showFindInActive(replace: replace)
        return true
    }

    @discardableResult
    func nextTab() -> Bool {
        guard isDocumentsActive, let documentsWorkspace else {
            return false
        }
        documentsWorkspace.nextTab()
        return true
    }

    @discardableResult
    func previousTab() -> Bool {
        guard isDocumentsActive, let documentsWorkspace else {
            return false
        }
        documentsWorkspace.previousTab()
        return true
    }

    @discardableResult
    func closeTab() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        documentsWorkspace.closeActive()
        return true
    }
}