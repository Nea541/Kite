import SwiftUI

/// Shared tab control used by the main Kite window and the standalone Mindmap
/// editor. Keeping one component guarantees identical material, selection,
/// hover, typography, and close-button affordances across windows.
struct KiteTabButton: View {
    let title: String
    let systemImage: String
    let isActive: Bool
    var isDirty = false
    var isReadOnly = false
    var width: CGFloat = 154
    var closeHelp: String? = nil
    var tabAccessibilityLabel: String? = nil
    var accessibilityValue: String? = nil
    let activate: () -> Void
    let close: (() -> Void)?

    @State private var isHovering = false

    init(
        title: String,
        systemImage: String,
        isActive: Bool,
        isDirty: Bool = false,
        isReadOnly: Bool = false,
        width: CGFloat = 154,
        closeHelp: String? = nil,
        tabAccessibilityLabel: String? = nil,
        accessibilityValue: String? = nil,
        activate: @escaping () -> Void,
        close: (() -> Void)? = nil
    ) {
        self.title = title
        self.systemImage = systemImage
        self.isActive = isActive
        self.isDirty = isDirty
        self.isReadOnly = isReadOnly
        self.width = width
        self.closeHelp = closeHelp
        self.tabAccessibilityLabel = tabAccessibilityLabel
        self.accessibilityValue = accessibilityValue
        self.activate = activate
        self.close = close
    }

    var body: some View {
        HStack(spacing: 4) {
            Button(action: activate) {
                HStack(spacing: 7) {
                    Image(systemName: systemImage)
                        .font(.system(size: 11, weight: .semibold))
                        .symbolRenderingMode(.hierarchical)
                        .foregroundStyle(isActive ? Color.accentColor : Color.secondary)

                    Text(title)
                        .font(.system(size: 11.5, weight: isActive ? .semibold : .regular))
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)

                    if isDirty {
                        Circle()
                            .fill(Color.secondary)
                            .frame(width: 5, height: 5)
                            .accessibilityHidden(true)
                    } else if isReadOnly {
                        Image(systemName: "lock.fill")
                            .font(.system(size: 7.5, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(tabAccessibilityLabel ?? title)
            .accessibilityValue(accessibilityValue ?? "")
            .accessibilityAddTraits(isActive ? .isSelected : [])

            if let close {
                Button(action: close) {
                    Image(systemName: "xmark")
                        .font(.system(size: 8, weight: .bold))
                        .frame(width: 18, height: 18)
                        .contentShape(RoundedRectangle(cornerRadius: 5, style: .continuous))
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help(closeHelp ?? "关闭 \(title)")
                .accessibilityLabel("关闭 \(title)")
            }
        }
        .padding(.leading, 10)
        .padding(.trailing, close == nil ? 10 : 5)
        .frame(width: width, height: 26)
        .background {
            if isActive {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .kiteGlass(.selection, cornerRadius: 8)
            } else if isHovering {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(Color.primary.opacity(0.055))
            }
        }
        .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .onHover { isHovering = $0 }
    }
}

/// Shared tab-bar add button matching the main window's new-tab affordance.
struct KiteTabAddButton: View {
    let action: () -> Void
    var help = "新建页签"
    var accessibilityLabel = "新建页签"

    var body: some View {
        Button(action: action) {
            Image(systemName: "plus")
                .font(.system(size: 10.5, weight: .semibold))
                .frame(width: 25, height: 25)
                .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
        }
        .buttonStyle(.plain)
        .foregroundStyle(.secondary)
        .background(
            Color.primary.opacity(0.055),
            in: RoundedRectangle(cornerRadius: 7, style: .continuous)
        )
        .help(help)
        .accessibilityLabel(accessibilityLabel)
    }
}
