import AppKit
import SwiftUI

@MainActor
final class KiteRecentDirectoryCurtainModel: ObservableObject {
    @Published private(set) var snapshot: KiteFileCurtainSnapshot
    @Published private(set) var rows: [KiteFileCurtainRow]
    @Published private(set) var activeRowID: String?
    @Published private(set) var isPresented = false
    @Published private(set) var query = ""
    @Published private(set) var focusRequest = 0

    var openHandler: ((KiteFileNodeReference) -> Void)?

    init(
        snapshot: KiteFileCurtainSnapshot = .empty,
        openHandler: ((KiteFileNodeReference) -> Void)? = nil
    ) {
        self.snapshot = snapshot
        self.rows = KiteFileCurtainIndex.rows(for: snapshot, query: "")
        self.activeRowID = self.rows.first?.id
        self.openHandler = openHandler
    }

    var activeRow: KiteFileCurtainRow? {
        guard let activeRowID else { return rows.first }
        return rows.first { $0.id == activeRowID } ?? rows.first
    }

    func present(snapshot: KiteFileCurtainSnapshot? = nil) {
        if let snapshot {
            self.snapshot = snapshot
        }
        query = ""
        rebuildRows(selecting: nil)
        focusRequest &+= 1
        isPresented = true
    }

    func updateSnapshot(_ snapshot: KiteFileCurtainSnapshot) {
        self.snapshot = snapshot
        rebuildRows(selecting: activeRowID)
    }

    func setQuery(_ newQuery: String) {
        guard query != newQuery else { return }
        query = newQuery
        rebuildRows(selecting: nil)
    }

    func moveActive(by offset: Int) {
        guard !rows.isEmpty else {
            activeRowID = nil
            return
        }
        let currentIndex = activeRowID.flatMap { id in
            rows.firstIndex { $0.id == id }
        } ?? 0
        let nextIndex = min(max(currentIndex + offset, 0), rows.count - 1)
        activeRowID = rows[nextIndex].id
    }

    func activate(rowID: String) {
        guard rows.contains(where: { $0.id == rowID }) else { return }
        activeRowID = rowID
    }

    @discardableResult
    func submit() -> Bool {
        guard let activeRow else { return false }
        open(row: activeRow)
        return true
    }

    func open(row: KiteFileCurtainRow) {
        activeRowID = row.id
        openHandler?(row.node)
        dismiss()
    }

    func open(rowID: String) {
        guard let row = rows.first(where: { $0.id == rowID }) else { return }
        open(row: row)
    }

    func dismiss() {
        isPresented = false
    }

    func dismissFromOutsideClick() {
        dismiss()
    }

    private func rebuildRows(selecting preferredID: String?) {
        rows = KiteFileCurtainIndex.rows(for: snapshot, query: query)
        if let preferredID, rows.contains(where: { $0.id == preferredID }) {
            activeRowID = preferredID
        } else {
            activeRowID = rows.first?.id
        }
    }
}

@MainActor
extension KiteFileSessionTabStore {
    func makeRecentDirectoryCurtainModel(
        currentDirectoryOverride: URL? = nil
    ) -> KiteRecentDirectoryCurtainModel {
        KiteRecentDirectoryCurtainModel(
            snapshot: curtainSnapshot(currentDirectoryOverride: currentDirectoryOverride)
        ) { [weak self] node in
            self?.openTab(for: node)
        }
    }
}

struct KiteRecentDirectoryCurtain: View {
    @ObservedObject var model: KiteRecentDirectoryCurtainModel

    var body: some View {
        if model.isPresented {
            GeometryReader { proxy in
                ZStack(alignment: .top) {
                    Color.black.opacity(0.001)
                        .ignoresSafeArea()
                        .contentShape(Rectangle())
                        .onTapGesture {
                            model.dismissFromOutsideClick()
                        }

                    curtainPanel
                        .frame(width: min(560, max(320, proxy.size.width - 20)))
                        .frame(maxHeight: min(430, max(260, proxy.size.height - 20)))
                        .padding(.top, 8)
                        .transition(
                            .move(edge: .top)
                                .combined(with: .opacity)
                        )
                }
            }
            .animation(.snappy(duration: 0.18), value: model.isPresented)
            .onExitCommand {
                model.dismiss()
            }
        }
    }

    private var curtainPanel: some View {
        VStack(spacing: 0) {
            searchHeader
            Rectangle()
                .fill(Color.primary.opacity(0.08))
                .frame(height: 0.5)
            resultList
        }
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(.regularMaterial)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.13), lineWidth: 0.7)
        )
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .shadow(color: .black.opacity(0.24), radius: 28, y: 14)
    }

    private var searchHeader: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)

            KiteCurtainSearchField(
                text: Binding(
                    get: { model.query },
                    set: { model.setQuery($0) }
                ),
                onMove: { model.moveActive(by: $0) },
                onSubmit: { model.submit() },
                onCancel: { model.dismiss() },
                focusRequest: model.focusRequest
            )
            .frame(height: 24)

            Button {
                model.dismiss()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .semibold))
                    .frame(width: 24, height: 24)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .help("关闭")
            .accessibilityLabel("关闭近期目录面板")
        }
        .padding(.leading, 12)
        .padding(.trailing, 8)
        .frame(height: 44)
    }

    private var resultList: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 1) {
                    if model.rows.isEmpty {
                        Text("没有匹配的磁盘、目录或文件")
                            .font(.system(size: 11))
                            .foregroundStyle(.tertiary)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 22)
                    } else {
                        ForEach(model.rows) { row in
                            KiteRecentDirectoryCurtainRow(
                                row: row,
                                isActive: model.activeRowID == row.id,
                                activate: { model.activate(rowID: row.id) },
                                open: { model.open(rowID: row.id) }
                            )
                            .id(row.id)
                        }
                    }
                }
                .padding(5)
            }
            .scrollIndicators(.hidden)
            .onChange(of: model.activeRowID) { activeRowID in
                guard let activeRowID else { return }
                withAnimation(.snappy(duration: 0.12)) {
                    proxy.scrollTo(activeRowID, anchor: .center)
                }
            }
        }
        .frame(minHeight: 96, maxHeight: 386)
    }
}

private struct KiteRecentDirectoryCurtainRow: View {
    let row: KiteFileCurtainRow
    let isActive: Bool
    let activate: () -> Void
    let open: () -> Void

    @State private var isHovering = false

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: row.node.kind.systemImage)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(isActive ? Color.accentColor : Color.secondary)
                .frame(width: 20)

            Text(row.node.displayName)
                .font(.system(size: 11.5, weight: isActive ? .semibold : .medium))
                .foregroundStyle(.primary)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(minWidth: 92, maxWidth: 168, alignment: .leading)

            Text(row.node.curtainPath)
                .font(.system(size: 10, design: .monospaced))
                .foregroundStyle(.tertiary)
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)

            if row.openTabCount > 0 {
                Text("\(row.openTabCount)")
                    .font(.system(size: 9, weight: .semibold, design: .rounded))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 5)
                    .frame(height: 17)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5))
                    .accessibilityLabel("\(row.openTabCount) 个标签页")
            }

            Text(row.metadataLabel)
                .font(.system(size: 9.5, weight: row.isCurrentDirectory ? .semibold : .regular))
                .foregroundStyle(row.isCurrentDirectory ? Color.accentColor : Color.secondary)
                .frame(minWidth: 44, alignment: .trailing)
                .lineLimit(1)
        }
        .padding(.horizontal, 7)
        .frame(height: 34)
        .contentShape(Rectangle())
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(rowBackground)
        )
        .overlay(alignment: .leading) {
            if isActive {
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(Color.accentColor)
                    .frame(width: 2.5, height: 18)
                    .padding(.leading, 1)
            }
        }
        .onHover { hovering in
            isHovering = hovering
            if hovering { activate() }
        }
        .onTapGesture(perform: open)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityAddTraits(isActive ? [.isSelected] : [])
    }

    private var rowBackground: Color {
        if isActive { return Color.accentColor.opacity(0.13) }
        if isHovering { return Color.primary.opacity(0.055) }
        if row.isCurrentDirectory { return Color.accentColor.opacity(0.055) }
        return .clear
    }

    private var accessibilityLabel: String {
        let current = row.isCurrentDirectory ? "当前目录，" : ""
        return "\(current)\(row.node.displayName)，\(row.node.curtainPath)，\(row.metadataLabel)"
    }
}

struct KiteCurtainSearchField: NSViewRepresentable {
    @Binding var text: String
    let onMove: (Int) -> Void
    let onSubmit: () -> Void
    let onCancel: () -> Void
    let focusRequest: Int

    func makeCoordinator() -> Coordinator {
        Coordinator(parent: self)
    }

    func makeNSView(context: Context) -> KiteCurtainSearchFieldControl {
        let field = KiteCurtainSearchFieldControl(frame: .zero)
        field.delegate = context.coordinator
        field.placeholderString = "搜索磁盘、目录或文件"
        field.sendsSearchStringImmediately = true
        field.focusRingType = .none
        field.bezelStyle = .roundedBezel
        field.controlSize = .small
        field.font = .systemFont(ofSize: 11.5)
        field.onMove = onMove
        field.onSubmit = onSubmit
        field.onCancel = onCancel
        context.coordinator.field = field
        context.coordinator.scheduleFocus(for: field, request: focusRequest)
        return field
    }

    func updateNSView(_ nsView: KiteCurtainSearchFieldControl, context: Context) {
        context.coordinator.parent = self
        nsView.onMove = onMove
        nsView.onSubmit = onSubmit
        nsView.onCancel = onCancel
        context.coordinator.scheduleFocus(for: nsView, request: focusRequest)
        if nsView.stringValue != text, !context.coordinator.isEditing(nsView) {
            nsView.stringValue = text
        }
    }

    final class Coordinator: NSObject, NSSearchFieldDelegate {
        var parent: KiteCurtainSearchField
        weak var field: KiteCurtainSearchFieldControl?
        private var lastFocusRequest: Int?

        init(parent: KiteCurtainSearchField) {
            self.parent = parent
        }

        func scheduleFocus(for field: KiteCurtainSearchFieldControl, request: Int) {
            guard lastFocusRequest != request else { return }
            lastFocusRequest = request
            DispatchQueue.main.async { [weak field] in
                guard let field, let window = field.window else { return }
                window.makeFirstResponder(field)
            }
        }

        func controlTextDidChange(_ notification: Notification) {
            guard let field = notification.object as? KiteCurtainSearchFieldControl else { return }
            if parent.text != field.stringValue {
                parent.text = field.stringValue
            }
        }

        func control(
            _ control: NSControl,
            textView: NSTextView,
            doCommandBy commandSelector: Selector
        ) -> Bool {
            guard let field = control as? KiteCurtainSearchFieldControl else { return false }
            return field.handleCommand(commandSelector)
        }

        func isEditing(_ field: KiteCurtainSearchFieldControl) -> Bool {
            guard let editor = field.currentEditor() else { return false }
            return editor.delegate as AnyObject? === field
        }
    }
}

final class KiteCurtainSearchFieldControl: NSSearchField {
    var onMove: ((Int) -> Void)?
    var onSubmit: (() -> Void)?
    var onCancel: (() -> Void)?

    override func cancelOperation(_ sender: Any?) {
        onCancel?()
    }

    @discardableResult
    func handleCommand(_ commandSelector: Selector) -> Bool {
        switch commandSelector {
        case #selector(NSResponder.moveDown(_:)):
            onMove?(1)
            return true
        case #selector(NSResponder.moveUp(_:)):
            onMove?(-1)
            return true
        case #selector(NSResponder.insertNewline(_:)),
             #selector(NSResponder.insertNewlineIgnoringFieldEditor(_:)):
            onSubmit?()
            return true
        case #selector(NSResponder.cancelOperation(_:)):
            onCancel?()
            return true
        default:
            return false
        }
    }
}
