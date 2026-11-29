import SwiftUI

/// iPad 工作台侧栏：一棵「工作空间 → 项目 → 会话」树（一台电脑），底部是这台电脑的连接状态 + 低频入口菜单。
/// 点会话 = 在聚焦的分屏打开；项目行的「+」= 新建会话。电脑状态只在这里出现一次（多台电脑时点按切换）。
struct IPadSidebar: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let status: HomeStatusContext
    let actions: IPadSidebarActions
    @Environment(HomeRouter.self) private var router
    @Environment(\.supportsMultipleWindows) private var supportsMultipleWindows
    @Environment(\.openWindow) private var openWindow
    /// 收起的工作空间（默认全部展开）。
    @State private var collapsed: Set<String> = []
    /// 展开的项目（首次按「有会话」展开，之后由用户决定）。
    @State private var expanded: Set<String> = []
    @State private var seeded: Set<String> = []

    private var link: ComputerLink? {
        hub.links.first { $0.id == bench.computerId } ?? hub.links.first
    }

    private var tree: SidebarTree {
        guard let link else { return SidebarTree() }
        return SidebarTree.build(computerId: link.id, workspaces: link.workspaces?.workspaces ?? [],
                                 groups: link.mirror?.state.groups ?? [], chats: link.chats?.chats ?? [])
    }

    var body: some View {
        let tree = tree
        VStack(spacing: 0) {
            header
            List {
                placeholder.listRowBackground(Color.clear)
                ForEach(tree.workspaces) { ws in
                    Section(isExpanded: workspaceExpanded(ws.id)) {
                        ForEach(ws.projects) { project in projectNode(project) }
                    } header: {
                        Text(ws.workspace.displayName)
                    }
                }
                if !tree.others.isEmpty {
                    Section("其他会话") {
                        ForEach(tree.others) { session in sessionRow(session) }
                    }
                }
            }
            .listStyle(.sidebar)
            .scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 34)
            .refreshable { await hub.refreshAll() }
            .onChange(of: tree.workspaces.flatMap(\.projects).map(\.id), initial: true) { _, _ in seed(tree) }
            IPadSidebarFooter(hub: hub, bench: $bench, link: link, status: status, actions: actions)
        }
        .background(Color(uiColor: .secondarySystemBackground).ignoresSafeArea())
    }

    // MARK: - 头部

    private var header: some View {
        HStack(spacing: 4) {
            Text("CC-Panes").font(.headline)
            Spacer()
            Button(action: actions.palette) {
                Image(systemName: "magnifyingglass").frame(width: 34, height: 34)
            }
            .accessibilityLabel("命令面板（⌘K）")
            .hoverEffect(.highlight)
            Button { withAnimation(.snappy) { bench.sidebarVisible = false } } label: {
                Image(systemName: "sidebar.left").frame(width: 34, height: 34)
            }
            .accessibilityLabel("隐藏侧栏（⌘\\）")
            .hoverEffect(.highlight)
        }
        .font(.body.weight(.medium))
        .padding(.leading, 18)
        .padding(.trailing, 8)
        .frame(height: 44)
    }

    @ViewBuilder private var placeholder: some View {
        if let link {
            if let issue = link.issue {
                LinkIssueRow(name: hub.name(link.id), message: issue.message, symbol: issue.symbol)
            } else if link.status == .connecting || (link.status.isOnline && link.workspaces?.loaded != true) {
                HStack { ProgressView(); Text("正在加载工作区…").foregroundStyle(.secondary) }
            } else if link.workspaces?.workspaces.isEmpty == true, link.mirror?.state.isEmpty != false {
                Text("这台电脑还没有工作空间").foregroundStyle(.secondary)
            }
        } else {
            Button("添加电脑", systemImage: "plus") { router.sheet = .computers }
        }
    }

    // MARK: - 树

    private func projectNode(_ project: SidebarProject) -> some View {
        DisclosureGroup(isExpanded: projectExpanded(project.id)) {
            ForEach(project.sessions) { session in sessionRow(session) }
        } label: {
            HStack(spacing: 8) {
                Label(project.project.displayName, systemImage: project.sessions.isEmpty ? "folder" : "folder.fill")
                    .lineLimit(1)
                Spacer(minLength: 4)
                if project.liveCount > 0 {
                    Text("\(project.liveCount)")
                        .font(.caption.weight(.semibold)).monospacedDigit()
                        .foregroundStyle(project.top == .waiting ? Color.orange : .secondary)
                }
                Button { launch(project) } label: {
                    Image(systemName: "plus").font(.subheadline.weight(.semibold)).frame(width: 26, height: 26)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel("在 \(project.project.displayName) 新建会话")
                .disabled(link?.canWrite != true)
            }
            .font(.body.weight(.medium))
            .contextMenu {
                Button("新建会话…", systemImage: "plus") { launch(project) }
                    .disabled(link?.canWrite != true)
                Button("新建 Agent 对话", systemImage: "bubble.left.and.text.bubble.right", action: actions.newChat)
            }
        }
        .listRowBackground(Color.clear)
        .listRowSeparator(.hidden)
    }

    /// 会话行：点按 = 在聚焦分屏打开；聚焦分屏里的那个高亮（自绘：脱离分栏容器后系统 sidebar 选中样式不可用）。
    private func sessionRow(_ session: SidebarSession) -> some View {
        let selected = bench.activeTab.map { session.item.sameTarget(as: $0.item) } ?? false
        return Button { bench.open(session.item) } label: { sessionLabel(session) }
            .buttonStyle(.plain)
            .foregroundStyle(selected ? Color.accentColor : .primary)
            .listRowBackground(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(selected ? Color.accentColor.opacity(0.18) : .clear)
                    .padding(.horizontal, 8)
            )
            .listRowSeparator(.hidden)
            .accessibilityAddTraits(selected ? .isSelected : [])
            .contextMenu {
                Button("在聚焦的分屏打开", systemImage: "rectangle") { bench.open(session.item) }
                Button("在旁边的分屏打开", systemImage: "rectangle.split.2x1") {
                    bench.open(session.item, placement: .beside)
                }
                if supportsMultipleWindows {
                    Button("在新窗口打开", systemImage: "macwindow.badge.plus") {
                        openWindow(id: CCPanesWindow.session, value: session.item)
                    }
                }
            }
    }

    private func sessionLabel(_ session: SidebarSession) -> some View {
        HStack(spacing: 8) {
            PhaseDot(phase: session.phase, size: 7).frame(width: 10)
            Image(systemName: session.isChat ? session.item.symbol : CLIGlyph.symbol(session.tool))
                .foregroundStyle(CLIGlyph.tint(session.tool))
                .frame(width: 18)
            Text(session.title).lineLimit(1).foregroundStyle(.primary)
            Spacer(minLength: 4)
            if session.phase == .waiting {
                Text(session.capsule ?? "等待").font(.caption2.weight(.semibold)).foregroundStyle(.orange)
            }
        }
        .font(.subheadline)
        .opacity(session.phase == .exited ? 0.55 : 1)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityValue(session.capsule ?? session.phase.label)
    }

    private func launch(_ project: SidebarProject) {
        guard let link else { return }
        actions.launch(LaunchTarget(computerId: link.id, workspace: project.workspace, project: project.project))
    }

    private func workspaceExpanded(_ id: String) -> Binding<Bool> {
        Binding { !collapsed.contains(id) } set: { open in
            if open { collapsed.remove(id) } else { collapsed.insert(id) }
        }
    }

    private func projectExpanded(_ id: String) -> Binding<Bool> {
        Binding { expanded.contains(id) } set: { open in
            if open { expanded.insert(id) } else { expanded.remove(id) }
        }
    }

    /// 新出现的项目：有会话就默认展开（只做一次，不覆盖用户的收起）。
    private func seed(_ tree: SidebarTree) {
        for project in tree.workspaces.flatMap(\.projects) where seeded.insert(project.id).inserted {
            if !project.sessions.isEmpty { expanded.insert(project.id) }
        }
    }
}

/// 侧栏触发的界面动作（由工作台根视图实现）。
struct IPadSidebarActions {
    var palette: () -> Void
    var newChat: () -> Void
    var launch: (LaunchTarget) -> Void
    var panel: (IPadPanel) -> Void
}
