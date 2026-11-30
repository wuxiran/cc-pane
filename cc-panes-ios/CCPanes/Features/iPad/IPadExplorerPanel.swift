import SwiftUI

/// 侧栏面板的「工作空间」视图（桌面 ExplorerView.tsx）：
/// 顶部「空间 | 任务」等宽切换 + 搜索（= 命令面板 ⌘K）；空间 = 工作空间分区 +「最近」；任务 = 任务面板。
struct IPadExplorerPanel: View {
    let hub: ConnectionHub
    let link: ComputerLink?
    let tree: SidebarTree
    let data: SidebarDataModel
    let context: SidebarContext
    @Environment(HomeRouter.self) private var router
    @AppStorage("ipad.sidebar.mode") private var modeRaw = ExplorerMode.workspaces.rawValue

    enum ExplorerMode: String, CaseIterable {
        case workspaces, tasks
        var title: String { self == .workspaces ? "空间" : "任务" }
    }

    private var mode: ExplorerMode { ExplorerMode(rawValue: modeRaw) ?? .workspaces }
    private var workspaces: [Workspace] { link?.workspaces?.workspaces ?? [] }

    var body: some View {
        VStack(spacing: 0) {
            topRow
            ScrollView {
                TimelineView(.periodic(from: .now, by: 30)) { timeline in
                    VStack(alignment: .leading, spacing: 0) {
                        placeholder
                        switch mode {
                        case .workspaces:
                            SidebarWorkspaceSection(tree: tree, data: data, context: context, now: timeline.date)
                            SidebarRecentSection(data: data, workspaces: workspaces, context: context)
                        case .tasks:
                            SidebarTaskBoard(tree: tree, workspaces: workspaces,
                                             recent: link?.workspaces?.recentProjects() ?? [],
                                             context: context, now: timeline.date)
                                .padding(.top, 4)
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.bottom, 16)
                }
            }
            .scrollIndicators(.hidden)
            .refreshable { await hub.refreshAll() }
        }
    }

    /// 三段布局：左右两侧等宽（右 = 搜索按钮，左 = 同宽占位），分段控件在面板宽度内水平居中。
    private var topRow: some View {
        HStack(spacing: 8) {
            Color.clear.frame(width: Self.sideSlot, height: 34).accessibilityHidden(true)
            Spacer(minLength: 0)
            Picker("侧栏视图", selection: $modeRaw) {
                ForEach(ExplorerMode.allCases, id: \.rawValue) { Text($0.title).tag($0.rawValue) }
            }
            .pickerStyle(.segmented)
            .frame(width: 150)
            Spacer(minLength: 0)
            Button(action: context.actions.palette) {
                Image(systemName: "magnifyingglass").font(.body.weight(.medium)).frame(width: Self.sideSlot, height: 34)
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .hoverEffect(.highlight)
            .accessibilityLabel("搜索（⌘K）")
        }
        .padding(.horizontal, 8)
        .padding(.top, 8)
        .padding(.bottom, 4)
    }

    private static let sideSlot: CGFloat = 34

    /// 连接状态（iPad 特有：桌面就是那台电脑，没有这一层）。
    @ViewBuilder private var placeholder: some View {
        if let link {
            if let issue = link.issue {
                LinkIssueRow(name: hub.name(link.id), message: issue.message, symbol: issue.symbol)
                    .padding(.vertical, 6)
            } else if link.status == .connecting || (link.status.isOnline && link.workspaces?.loaded != true) {
                HStack { ProgressView(); Text("正在加载工作区…").foregroundStyle(.secondary) }
                    .font(.footnote).padding(8)
            }
        } else {
            Button("添加电脑", systemImage: "plus") { router.sheet = .computers }
                .padding(8)
        }
    }
}
