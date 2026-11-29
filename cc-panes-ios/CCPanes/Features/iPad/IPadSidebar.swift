import SwiftUI

/// iPad 侧栏：分区（带角标与 ⌘ 数字提示）+ 电脑（多电脑在线状态 / 线路 / 会话数）+ 底部连接状态条。
/// iOS 26 下 `.sidebar` 列表由系统渲染为浮动 Liquid Glass 侧栏。
struct IPadSidebar: View {
    let hub: ConnectionHub
    @Binding var selection: IPadSection?
    let status: HomeStatusContext
    @Environment(HomeRouter.self) private var router

    var body: some View {
        List(selection: $selection) {
            Section {
                ForEach(IPadSection.allCases) { section in
                    sectionRow(section).tag(section)
                }
            }
            Section("电脑") {
                ForEach(hub.links) { link in
                    Button { router.sheet = .computers } label: { ComputerSidebarRow(hub: hub, link: link) }
                        .buttonStyle(.plain)
                        .hoverEffect(.highlight)
                }
                Button { router.sheet = .computers } label: {
                    Label("管理电脑与设置", systemImage: "gearshape")
                }
                .hoverEffect(.highlight)
            }
        }
        .listStyle(.sidebar)
        .navigationTitle("CC-Panes")
        .ignoresSafeArea(.keyboard)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            HomeStatusBar(context: status)
                .frame(height: 44)
                .modifier(SidebarStatusSurface())
                .padding(.horizontal, 12)
                .padding(.bottom, 8)
        }
    }

    private func sectionRow(_ section: IPadSection) -> some View {
        Label(section.title, systemImage: section.symbol)
            .badge(badge(section))
            .hoverEffect(.highlight)
            .accessibilityHint(section.shortcutDigit.map { "快捷键 Command \($0)" } ?? "快捷键 Command K")
    }

    private func badge(_ section: IPadSection) -> Int {
        switch section {
        case .chat: hub.chatPending
        case .contacts: hub.contacts.remotePending
        case .terminal: hub.terminalWaiting
        case .local, .workspace, .search: 0
        }
    }
}

/// 侧栏里一台电脑：在线点 + 名称 + 线路 / 异常原因 + 会话数。
private struct ComputerSidebarRow: View {
    let hub: ConnectionHub
    let link: ComputerLink

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "desktopcomputer")
                .foregroundStyle(link.status.isOnline ? Color.accentColor : .secondary)
                .overlay(alignment: .bottomTrailing) {
                    Circle().fill(dotColor).frame(width: 8, height: 8)
                        .overlay(Circle().strokeBorder(Color(uiColor: .systemBackground), lineWidth: 1.5))
                        .offset(x: 3, y: 3)
                }
            VStack(alignment: .leading, spacing: 1) {
                Text(hub.name(link.id)).font(.subheadline.weight(.medium)).lineLimit(1)
                Text(detail).font(.caption).foregroundStyle(link.issue == nil ? Color.secondary : .orange).lineLimit(1)
            }
            Spacer(minLength: 4)
            if let sessions, sessions > 0 {
                Text("\(sessions)")
                    .font(.caption.weight(.semibold)).monospacedDigit()
                    .foregroundStyle(.secondary)
                    .accessibilityLabel("\(sessions) 个会话（含 Agent 对话）")
            }
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }

    private var sessions: Int? {
        link.mirror.map { $0.state.groups.reduce(0) { $0 + $1.cards.count } }
    }

    private var detail: String {
        if let issue = link.issue { return issue.message }
        if link.status == .connecting { return "连接中…" }
        return HomeStatus.routeLabel(link.via) ?? link.status.label
    }

    private var dotColor: Color {
        switch link.status {
        case .online: link.hostDown || link.linkFailing ? .orange : .green
        case .connecting: .gray
        case .offline: .gray
        default: .orange
        }
    }
}

/// 侧栏底部状态条的底：iOS 26 玻璃胶囊，旧系统用材质。
private struct SidebarStatusSurface: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content.glassEffect(.regular.interactive(), in: Capsule())
        } else {
            content.background(.regularMaterial, in: Capsule())
        }
    }
}
