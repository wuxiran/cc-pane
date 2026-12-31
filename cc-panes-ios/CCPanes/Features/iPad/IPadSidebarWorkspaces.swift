import SwiftUI

/// 「空间」模式上半：工作空间分区（桌面 WorkspaceTree.tsx + WorkspaceItem.tsx + WorkspaceTerminalList.tsx）。
/// 分区头「工作空间」→ 分组头（有分组时）→ 工作空间行（手风琴：同时只展开一个）→ 运行中的会话卡。
struct SidebarWorkspaceSection: View {
    let tree: SidebarTree
    let data: SidebarDataModel
    let context: SidebarContext
    let now: Date
    @AppStorage("ipad.sidebar.workspacesCollapsed") private var sectionCollapsed = false
    @AppStorage("ipad.sidebar.expandedWorkspace") private var expandedId = ""
    @AppStorage("ipad.sidebar.collapsedGroups") private var collapsedGroupsRaw = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            header
            if !sectionCollapsed {
                if tree.listedCount == 0 {
                    emptyState
                } else {
                    ForEach(tree.sections) { section in sectionView(section) }
                }
            }
        }
    }

    // MARK: - 分区头

    private var header: some View {
        Button { withAnimation(.snappy(duration: 0.2)) { sectionCollapsed.toggle() } } label: {
            HStack {
                SidebarSectionTitle(text: "工作空间")
                Spacer()
                Image(systemName: "chevron.down")
                    .font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                    .rotationEffect(.degrees(sectionCollapsed ? -90 : 0))
            }
            .padding(.horizontal, 8)
            .padding(.top, 10)
            .padding(.bottom, 4)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("工作空间")
        .accessibilityValue(sectionCollapsed ? "已收起" : "已展开")
    }

    private var emptyState: some View {
        VStack(spacing: 8) {
            Image(systemName: "folder.badge.questionmark").font(.title2).foregroundStyle(.tertiary)
            Text("暂无工作空间").font(.footnote).foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 24)
    }

    // MARK: - 分组

    private var collapsedGroups: Set<String> {
        Set(collapsedGroupsRaw.split(separator: "\n").map(String.init))
    }

    private func toggleGroup(_ key: String) {
        var set = collapsedGroups
        if set.contains(key) { set.remove(key) } else { set.insert(key) }
        collapsedGroupsRaw = set.sorted().joined(separator: "\n")
    }

    @ViewBuilder private func sectionView(_ section: SidebarSection) -> some View {
        switch section.kind {
        case .flat:
            ForEach(section.workspaces) { node in workspaceView(node) }
        case .group(let name):
            groupView(title: name, key: name, members: section.workspaces)
        case .ungrouped:
            groupView(title: "未分组", key: SidebarSection.ungroupedKey, members: section.workspaces)
        }
    }

    @ViewBuilder private func groupView(title: String, key: String, members: [SidebarWorkspaceNode]) -> some View {
        let collapsed = collapsedGroups.contains(key)
        Button { withAnimation(.snappy(duration: 0.2)) { toggleGroup(key) } } label: {
            HStack(spacing: 6) {
                Image(systemName: collapsed ? "chevron.right" : "chevron.down")
                    .font(.caption2.weight(.semibold)).foregroundStyle(.tertiary).frame(width: 12)
                Text(title).font(.caption.weight(.semibold)).foregroundStyle(.secondary).lineLimit(1)
                Spacer()
                Text("\(members.count)").font(.caption2.weight(.medium)).monospacedDigit().foregroundStyle(.tertiary)
            }
            .padding(.horizontal, 8)
            .frame(height: 30)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .hoverEffect(.highlight)
        .padding(.top, 4)
        .accessibilityLabel("折叠或展开 \(title) 分组")
        .accessibilityValue(collapsed ? "已收起" : "已展开")
        if !collapsed {
            VStack(alignment: .leading, spacing: 2) {
                ForEach(members) { node in workspaceView(node) }
            }
            .padding(.leading, 12)
            .overlay(alignment: .leading) {
                Rectangle().fill(Color(uiColor: .separator)).frame(width: 1).padding(.vertical, 2).padding(.leading, 15)
            }
        }
    }

    // MARK: - 工作空间

    @ViewBuilder private func workspaceView(_ node: SidebarWorkspaceNode) -> some View {
        let expanded = expandedId == node.id
        SidebarWorkspaceRow(node: node, expanded: expanded, providerName: data.providerName(node.workspace.providerId),
                            context: context) {
            withAnimation(.snappy(duration: 0.2)) { expandedId = expanded ? "" : node.id }
        }
        if expanded {
            VStack(alignment: .leading, spacing: 2) {
                if node.rows.isEmpty {
                    emptyTerminals(node)
                } else {
                    ForEach(node.rows) { row in
                        SidebarSessionRow(row: row, context: context, status: row.status.map { SidebarStatusGlyph(status: $0) },
                                          time: row.lastActivity, now: now)
                    }
                }
            }
            .padding(.leading, 26)
            .padding(.bottom, 4)
        }
    }

    private func emptyTerminals(_ node: SidebarWorkspaceNode) -> some View {
        HStack(spacing: 8) {
            Text("暂无运行中的终端").font(.caption).foregroundStyle(.tertiary)
            if let request = LaunchTarget(workspace: node.workspace).request {
                Button("启动终端") { Task { await context.launch(request, .none, nil) } }
                .font(.caption)
                .buttonStyle(.borderless)
                .disabled(!context.canWrite)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
    }
}

/// 工作空间行：箭头 · 图标 · 颜色点 · 名称 · 徽章 …… 运行中会话数。没有会话且未展开时弱化。
struct SidebarWorkspaceRow: View {
    let node: SidebarWorkspaceNode
    let expanded: Bool
    let providerName: String?
    let context: SidebarContext
    let toggle: () -> Void

    private var ws: Workspace { node.workspace }
    private var dimmed: Bool { node.rows.isEmpty && !expanded }

    var body: some View {
        HStack(spacing: 0) {
            rowButton
            SidebarMoreButton(label: "\(ws.displayName) 的更多操作") { menu }
        }
        .contextMenu { menu }
    }

    private var rowButton: some View {
        Button(action: toggle) {
            HStack(spacing: 6) {
                Image(systemName: "chevron.right")
                    .font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                    .rotationEffect(.degrees(expanded ? 90 : 0))
                    .frame(width: 12)
                Image(systemName: icon)
                    .font(.system(size: 15))
                    .foregroundStyle(expanded ? .secondary : .tertiary)
                    .frame(width: 18)
                if let color = ws.color {
                    Circle().fill(SidebarStyle.workspaceColor(color)).frame(width: 8, height: 8)
                        .overlay(Circle().stroke(SidebarStyle.workspaceColor(color).opacity(0.18), lineWidth: 2))
                }
                Text(ws.displayName)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(dimmed ? .tertiary : .primary)
                    .lineLimit(1)
                if node.isWsl { SidebarBadge(text: "WSL", accent: true) }
                if let providerName, ws.defaultEnvironment != "wsl" { SidebarBadge(text: providerName) }
                Spacer(minLength: 4)
                if !node.rows.isEmpty {
                    Text("\(node.rows.count)")
                        .font(.caption.weight(.medium)).monospacedDigit().foregroundStyle(.tertiary)
                        .frame(minWidth: 22)
                }
            }
            .padding(.horizontal, 8)
            .frame(minHeight: 36)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .hoverEffect(.highlight)
        .accessibilityValue(expanded ? "已展开" : "已收起")
    }

    private var icon: String {
        if ws.isDefault { return "house" }
        if ws.isAgentChat { return "cpu" }
        return expanded ? "folder.fill" : "folder"
    }

    // MARK: - 菜单（行尾「⋯」点按 / 长按，同一份；桌面右键：常用启动项 → 新建 Agent 对话 → 更多启动方式 ▸）

    /// 在工作空间上启动（工作空间路径作 cwd，桌面同口径）；启动器里可再选项目。
    private var target: LaunchTarget { LaunchTarget(computerId: context.computerId, workspace: ws) }

    @ViewBuilder private var menu: some View {
        if let request = target.request {
            Group {
                Button("打开终端", systemImage: "terminal") { launch(request, .none) }
                Button(LaunchProfileChoice.quickLabel(.claude, computerId: context.computerId), systemImage: CLIGlyph.symbol("claude")) { launch(request, .claude) }
                Button(LaunchProfileChoice.quickLabel(.codex, computerId: context.computerId), systemImage: CLIGlyph.symbol("codex")) { launch(request, .codex) }
            }
            .disabled(!context.canWrite)
        }
        // 直接在这个工作空间上开（桌面同口径），sheet 里只需选引擎；项目仍可改
        Button("新建 Agent 对话", systemImage: "bubble.left.and.bubble.right") { context.actions.newChat(target) }
        Menu {
            Button("打开启动器…", systemImage: "terminal") { context.actions.launch(target) }
        } label: {
            Label("更多启动方式", systemImage: "arrow.up.forward.app")
        }
        .disabled(!context.canWrite)
    }

    private func launch(_ request: LaunchRequest, _ tool: CliTool) {
        Task { await context.launch(request, tool, nil) }
    }
}
