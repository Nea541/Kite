import SwiftUI

enum KiteAgentComposerMenu: Hashable {
    case model
    case reasoning
    case access

    var popoverWidth: CGFloat {
        switch self {
        case .model: return 292
        case .reasoning: return 236
        case .access: return 296
        }
    }
}

struct KiteAgentMenuButton<Label: View, Content: View>: View {
    let menu: KiteAgentComposerMenu
    @Binding var openMenu: KiteAgentComposerMenu?
    let accessibilityLabel: String
    let accessibilityValue: String
    let accessibilityIdentifier: String
    let help: String
    let isDisabled: Bool
    private let label: () -> Label
    private let content: () -> Content

    init(
        menu: KiteAgentComposerMenu,
        openMenu: Binding<KiteAgentComposerMenu?>,
        accessibilityLabel: String,
        accessibilityValue: String,
        accessibilityIdentifier: String,
        help: String,
        isDisabled: Bool = false,
        @ViewBuilder label: @escaping () -> Label,
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.menu = menu
        self._openMenu = openMenu
        self.accessibilityLabel = accessibilityLabel
        self.accessibilityValue = accessibilityValue
        self.accessibilityIdentifier = accessibilityIdentifier
        self.help = help
        self.isDisabled = isDisabled
        self.label = label
        self.content = content
    }

    private var isOpen: Bool {
        openMenu == menu
    }

    var body: some View {
        Button {
            openMenu = isOpen ? nil : menu
        } label: {
            label()
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .help(help)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityValue(accessibilityValue)
        .accessibilityIdentifier(accessibilityIdentifier)
        .popover(
            isPresented: Binding(
                get: { isOpen },
                set: { presented in
                    if !presented, openMenu == menu {
                        openMenu = nil
                    }
                }
            ),
            arrowEdge: .top
        ) {
            VStack(alignment: .leading, spacing: 6) {
                content()
            }
            .padding(8)
            .frame(width: menu.popoverWidth)
        }
        .onChange(of: isDisabled) { disabled in
            if disabled, openMenu == menu {
                openMenu = nil
            }
        }
    }
}

struct KiteAgentMenuRow<Leading: View>: View {
    let title: String
    let subtitle: String
    let selected: Bool
    let destructive: Bool
    let action: () -> Void
    private let leading: () -> Leading
    @State private var isHovered = false

    init(
        title: String,
        subtitle: String = "",
        selected: Bool = false,
        destructive: Bool = false,
        action: @escaping () -> Void,
        @ViewBuilder leading: @escaping () -> Leading
    ) {
        self.title = title
        self.subtitle = subtitle
        self.selected = selected
        self.destructive = destructive
        self.action = action
        self.leading = leading
    }

    var body: some View {
        Button(action: action) {
            HStack(alignment: .center, spacing: 9) {
                leading()
                    .frame(width: 18, height: 18)
                    .foregroundStyle(destructive ? Color.orange : Color.secondary)

                VStack(alignment: .leading, spacing: 1.5) {
                    Text(title)
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    if !subtitle.isEmpty {
                        Text(subtitle)
                            .font(.system(size: 9.5))
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }

                Spacer(minLength: 8)

                if selected {
                    Image(systemName: "checkmark")
                        .font(.system(size: 9.5, weight: .bold))
                        .foregroundStyle(Color.accentColor)
                        .frame(width: 14, height: 14)
                }
            }
            .padding(.horizontal, 7)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                isHovered ? Color.primary.opacity(0.06) : Color.clear,
                in: RoundedRectangle(cornerRadius: 7, style: .continuous)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { isHovered = $0 }
        .accessibilityLabel(subtitle.isEmpty ? title : "\(title)，\(subtitle)")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct KiteAgentMenuHeader: View {
    let title: String
    let subtitle: String

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(.system(size: 10.5, weight: .semibold))
                .foregroundStyle(.primary)
            if !subtitle.isEmpty {
                Text(subtitle)
                    .font(.system(size: 9))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, 7)
        .padding(.top, 2)
        .padding(.bottom, 3)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
