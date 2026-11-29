import SwiftUI

/// 侧栏底部：当前电脑（状态点 + 名称 + 线路 / 异常；多台时点按切换）+ 待处理 + 「更多」菜单（低频入口）。
struct IPadSidebarFooter: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let link: ComputerLink?
    let status: HomeStatusContext
    let actions: IPadSidebarActions
    @Environment(HomeRouter.self) private var router

    var body: some View {
        VStack(spacing: 8) {
            if status.status.pending > 0 {
                Button(action: status.tap) {
                    Label("\(status.status.pending) 项待处理", systemImage: "hand.raised.fill")
                        .font(.footnote.weight(.semibold))
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .buttonStyle(.borderless)
                .tint(.orange)
                .padding(.horizontal, 6)
            }
            HStack(spacing: 6) {
                computerMenu
                moreMenu
            }
        }
        .padding(10)
        .modifier(FooterSurface())
        .padding(.horizontal, 10)
        .padding(.bottom, 8)
    }

    // MARK: - 电脑

    private var computerMenu: some View {
        Menu {
            if hub.links.count > 1 {
                Section("切换电脑") {
                    ForEach(hub.links) { other in
                        Button { bench.computerId = other.id } label: {
                            Label(hub.name(other.id), systemImage: other.id == link?.id ? "checkmark" : "desktopcomputer")
                        }
                    }
                }
            }
            if let link, link.issue != nil || link.linkFailing {
                Button("重新连接", systemImage: "arrow.clockwise") {
                    Task { await hub.reconnect(link.id) }
                }
            }
            Button("管理电脑…", systemImage: "desktopcomputer") { router.sheet = .computers }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: "desktopcomputer")
                    .foregroundStyle(link?.status.isOnline == true ? Color.accentColor : .secondary)
                    .overlay(alignment: .bottomTrailing) {
                        Circle().fill(dotColor).frame(width: 8, height: 8)
                            .overlay(Circle().strokeBorder(Color(uiColor: .systemBackground), lineWidth: 1.5))
                            .offset(x: 3, y: 3)
                    }
                VStack(alignment: .leading, spacing: 1) {
                    Text(link.map { hub.name($0.id) } ?? "没有电脑").font(.subheadline.weight(.semibold)).lineLimit(1)
                    Text(detail).font(.caption)
                        .foregroundStyle(link?.issue == nil ? Color.secondary : .orange).lineLimit(1)
                }
                Spacer(minLength: 4)
                if hub.links.count > 1 {
                    Image(systemName: "chevron.up.chevron.down").font(.caption).foregroundStyle(.secondary)
                }
            }
            .contentShape(Rectangle())
        }
        .tint(.primary)
        .accessibilityLabel("电脑：\(link.map { hub.name($0.id) } ?? "无")，\(detail)")
    }

    private var detail: String {
        guard let link else { return "点按添加" }
        if let issue = link.issue { return issue.message }
        if link.status == .connecting { return "连接中…" }
        let route = HomeStatus.routeLabel(link.via) ?? link.status.label
        return hub.links.count > 1 ? "\(route) · 共 \(hub.links.count) 台" : route
    }

    private var dotColor: Color {
        switch link?.status {
        case .online: link?.hostDown == true || link?.linkFailing == true ? .orange : .green
        case .connecting, .offline, nil: .gray
        default: .orange
        }
    }

    // MARK: - 更多

    private var moreMenu: some View {
        Menu {
            Button("命令面板", systemImage: "command", action: actions.palette)
            Divider()
            ForEach(IPadPanel.allCases) { panel in
                Button { actions.panel(panel) } label: {
                    Label(panelTitle(panel), systemImage: panel.symbol)
                }
            }
            Divider()
            Button("设置", systemImage: "gearshape") { router.sheet = .settings }
        } label: {
            Image(systemName: "ellipsis.circle")
                .font(.title3)
                .frame(width: 36, height: 36)
                .overlay(alignment: .topTrailing) {
                    if badgeCount > 0 {
                        Circle().fill(.orange).frame(width: 9, height: 9).offset(x: -2, y: 4)
                    }
                }
        }
        .accessibilityLabel("更多：对话、通讯录、本机会话、设置")
        .hoverEffect(.highlight)
    }

    private var badgeCount: Int { hub.chatPending + hub.contacts.remotePending }

    private func panelTitle(_ panel: IPadPanel) -> String {
        let count = switch panel {
        case .chats: hub.chatPending
        case .contacts: hub.contacts.remotePending
        case .local: 0
        }
        return count > 0 ? "\(panel.title)（\(count) 待审批）" : panel.title
    }
}

/// 底部卡片底：iOS 26 玻璃，旧系统材质。
private struct FooterSurface: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content.glassEffect(.regular, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        } else {
            content.background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
    }
}
