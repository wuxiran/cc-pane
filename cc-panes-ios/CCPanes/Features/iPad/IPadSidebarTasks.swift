import SwiftUI

/// 「任务」模式（桌面 TaskBoardView.tsx）：不分工作空间，按「轮到谁动」分三段：
/// 等你处理（始终显示）/ 进行中（可折叠，默认展开）/ 已结束（可折叠，默认收起，卡片弱化）。
struct SidebarTaskBoard: View {
    let tree: SidebarTree
    let workspaces: [Workspace]
    let recent: [RecentProject]
    let context: SidebarContext
    let now: Date
    @State private var workingOpen = true
    @State private var settledOpen = false

    var body: some View {
        let groups = TaskBoardGroups.build(tree.rows)
        VStack(alignment: .leading, spacing: 12) {
            newTaskButton
            if groups.total == 0 {
                Text("暂无运行中的任务").font(.caption).foregroundStyle(.tertiary).padding(.horizontal, 8)
            } else {
                group("等你处理", count: groups.needsYou.count, open: .constant(true), collapsible: false) {
                    if groups.needsYou.isEmpty {
                        Text("没有待处理的任务").font(.caption).foregroundStyle(.tertiary)
                            .padding(.horizontal, 8).padding(.vertical, 4)
                    } else {
                        ForEach(groups.needsYou) { card($0) }
                    }
                }
                if !groups.working.isEmpty {
                    group("进行中", count: groups.working.count, open: $workingOpen) {
                        ForEach(groups.working) { card($0) }
                    }
                }
                if !groups.settled.isEmpty {
                    group("已结束", count: groups.settled.count, open: $settledOpen) {
                        ForEach(groups.settled) { card($0) }
                    }
                }
            }
        }
    }

    // MARK: - 新任务（主按钮 = 启动器；⌄ = 最近启动过的项目）

    private var newTaskButton: some View {
        HStack(spacing: 0) {
            Button(action: context.actions.newSession) {
                Label("新任务", systemImage: "square.and.pencil")
                    .font(.subheadline).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 8).frame(height: 32)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .hoverEffect(.highlight)
            Menu {
                if recent.isEmpty {
                    Button("打开启动器…", action: context.actions.newSession)
                } else {
                    ForEach(recent) { item in
                        Button(item.project.displayName, systemImage: "folder") {
                            context.actions.launch(LaunchTarget(computerId: context.computerId,
                                                                workspace: item.workspace, project: item.project))
                        }
                    }
                }
            } label: {
                Image(systemName: "chevron.down").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                    .frame(width: 30, height: 32)
            }
            .accessibilityLabel("选择项目与打开方式")
        }
        .disabled(!context.canWrite)
    }

    // MARK: - 组与卡

    private func group<Content: View>(_ title: String, count: Int, open: Binding<Bool>, collapsible: Bool = true,
                                      @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Button { if collapsible { withAnimation(.snappy(duration: 0.2)) { open.wrappedValue.toggle() } } } label: {
                HStack(spacing: 6) {
                    Text(title).font(.caption.weight(.medium))
                    Spacer()
                    Text("\(count)").font(.caption).monospacedDigit()
                    if collapsible {
                        Image(systemName: open.wrappedValue ? "chevron.down" : "chevron.right")
                            .font(.caption2.weight(.semibold))
                    }
                }
                .foregroundStyle(.tertiary)
                .padding(.horizontal, 8).padding(.vertical, 4)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!collapsible)
            if open.wrappedValue { content() }
        }
    }

    private func card(_ item: TaskItem) -> some View {
        SidebarSessionRow(row: item.row, context: context, status: glyph(item), time: item.since, now: now,
                          dimmed: item.kind == .settled) {
            Menu {
                Button("打开启动器…") { launchHere(item.row) }
            } label: {
                Label("在此项目新开", systemImage: "square.and.pencil")
            }
            .disabled(!context.canWrite || launchTarget(item.row) == nil)
            Divider()
        }
    }

    private func glyph(_ item: TaskItem) -> SidebarStatusGlyph? {
        switch item.kind {
        case .error: SidebarStatusGlyph(shape: .triangle, filled: true, color: .red, label: item.kind.label)
        case .waiting: SidebarStatusGlyph(shape: .diamond, filled: true, color: .orange, label: item.kind.label)
        case .working, .settled: item.row.status.map { SidebarStatusGlyph(status: $0) }
        }
    }

    private func launchTarget(_ row: SidebarRow) -> LaunchTarget? {
        guard let path = row.projectPath else { return nil }
        let key = normalizeProjectPath(path)
        let owner = workspaces.first { $0.id == row.workspaceId } ?? workspaces.first { ws in
            ws.projects.contains { normalizeProjectPath($0.path) == key }
        }
        guard let owner else { return nil }
        let project = owner.projects.first { normalizeProjectPath($0.path) == key }
            ?? WorkspaceProject(id: "cwd:" + path, path: path, alias: row.projectName)
        return LaunchTarget(computerId: context.computerId, workspace: owner, project: project)
    }

    private func launchHere(_ row: SidebarRow) {
        if let target = launchTarget(row) { context.actions.launch(target) }
    }
}
