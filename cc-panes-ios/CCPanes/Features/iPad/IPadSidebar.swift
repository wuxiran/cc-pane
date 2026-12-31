import SwiftUI

/// iPad 工作台左侧 = **活动栏（窄图标列）+ 侧栏面板**，1:1 复刻桌面端（web/components/ActivityBar.tsx + sidebar/ExplorerView.tsx）：
/// - 活动栏：工作空间 / 联系人 / 设备 …… 布局 / 设置；点图标 = 切换面板视图，点当前视图 = 收起面板（活动栏保留）。
/// - 面板（工作空间视图）：「空间 | 任务」切换 + 搜索；空间 = 工作空间树（工作空间 → 运行中的会话卡）+「最近」；
///   任务 = 跨工作空间按「轮到谁动」分组。
/// 平台差异：悬停 → 无；右键 → 长按菜单（只放 iPad 真能执行的动作）；拖拽排序 → 不做（iPad 无写接口）。
struct IPadSidebar: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let status: HomeStatusContext
    let actions: IPadSidebarActions
    @Environment(HomeRouter.self) private var router
    @Environment(\.ipadSidebarPanelWidth) private var panelWidth
    @State private var data = SidebarDataModel()
    @State private var failure: String?
    @State private var scheduling: TabScheduleTarget?

    private var link: ComputerLink? {
        hub.links.first { $0.id == bench.computerId } ?? hub.links.first
    }

    private var tree: SidebarTree {
        guard let link else { return SidebarTree() }
        return SidebarTree.build(computerId: link.id, workspaces: link.workspaces?.workspaces ?? [],
                                 groups: link.mirror?.state.groups ?? [], chats: link.chats?.chats ?? [],
                                 labels: data.labels)
    }

    var body: some View {
        HStack(spacing: 0) {
            IPadActivityBar(hub: hub, bench: $bench, link: link)
            if bench.sidebarPanelOpen {
                Divider().ignoresSafeArea()
                panel
                    .frame(width: panelWidth)
                    .transition(.move(edge: .leading).combined(with: .opacity))
            }
        }
        .background(Color(uiColor: .secondarySystemBackground).ignoresSafeArea())
        .animation(.snappy(duration: 0.22), value: bench.sidebarPanelOpen)
        .task(id: pollKey) {
            guard let link else { return }
            data.reset(for: link.id)
            guard link.status.isOnline else { return }
            await data.poll(api: link.api, chats: link.chats?.service)
        }
        .tabSchedulesSheet($scheduling, hub: hub)
        .alert("操作失败", isPresented: Binding { failure != nil } set: { if !$0 { failure = nil } }) {
            Button("好", role: .cancel) {}
        } message: {
            Text(failure ?? "")
        }
    }

    /// 面板内容随活动栏视图切换（桌面 Sidebar.tsx 按 activeView 条件渲染）。
    @ViewBuilder private var panel: some View {
        switch bench.sidebarView {
        case .explorer:
            IPadExplorerPanel(hub: hub, link: link, tree: tree, data: data, context: context)
        case .contacts:
            ContactsTabView(hub: hub)
                .background(Color(uiColor: .secondarySystemBackground))
        case .devices:
            IPadDevicesPanel(hub: hub, bench: $bench, link: link)
        }
    }

    private var pollKey: String { (link?.id ?? "") + (link?.status.isOnline == true ? "|on" : "|off") }

    // MARK: - 侧栏动作（子视图共用）

    private var context: SidebarContext {
        SidebarContext(
            computerId: link?.id ?? "",
            canWrite: link?.canWrite == true,
            activeItem: bench.activeTab?.item,
            actions: actions,
            open: { item, placement in withAnimation(.snappy(duration: 0.2)) { bench.open(item, placement: placement) } },
            launch: { request, tool, resumeId in await launch(request, tool: tool, resumeId: resumeId) },
            close: { row in await close(row) },
            schedules: { row in link?.activeSchedules(link?.scheduleTarget(row)) ?? 0 },
            openSchedules: link?.schedulesSupported == true ? { row in scheduling = link?.scheduleTarget(row) } : nil,
            closeWarning: { base, row in link?.endWarning(base, for: link?.scheduleTarget(row)) ?? base },
            resumeChat: { entry in
                guard let link else { return }
                router.open(.resume(entry, computerId: link.id))
            },
            mirror: { group in
                guard let link else { return }
                withAnimation(.snappy) { bench.mirror(PaletteRow.mirrorItems(group, computerId: link.id)) }
            }
        )
    }

    /// 直接启动（常用启动项 / 恢复「最近」里的会话）：成功后在聚焦分屏打开。
    private func launch(_ request: LaunchRequest, tool: CliTool, resumeId: String?) async {
        guard let link, let mirror = link.mirror else { return }
        var request = request
        if resumeId == nil, tool != .none {
            request.launchProfileId = await LaunchProfileChoice.validated(link.id, tool.rawValue, .terminal) {
                try? await link.api?.launchProfiles()
            }
        }
        do {
            let id = try await mirror.launch(request, tool: tool, resumeId: resumeId)
            let item = DeckItem(terminal: TerminalRoute(sessionId: id, title: request.title, computerId: link.id))
            withAnimation(.snappy(duration: 0.2)) { bench.open(item) }
        } catch is CancellationError {
        } catch {
            failure = error.localizedDescription
        }
    }

    /// 关闭 = 结束该标签下的全部终端会话（桌面「关闭」同样回收会话）。
    private func close(_ row: SidebarRow) async {
        guard let mirror = link?.mirror else { return }
        do {
            for item in row.items where item.kind == .terminal { try await mirror.kill(item.targetId) }
            for item in row.items { bench.remove(item) }
            await link?.tabSchedules?.reload()
        } catch {
            failure = error.localizedDescription
        }
    }
}

/// 侧栏触发的界面动作（由工作台根视图实现）。
struct IPadSidebarActions {
    var palette: () -> Void
    /// 启动器（命令面板「新建会话」模式）。
    var newSession: () -> Void = {}
    /// 新建 Agent 对话；参数 = 落点（nil = 桌面默认落点，用户在 sheet 里选）。
    var newChat: (LaunchTarget?) -> Void
    var launch: (LaunchTarget) -> Void
    var panel: (IPadPanel) -> Void
}

/// 子视图共用的动作集合。
struct SidebarContext {
    var computerId: String
    var canWrite: Bool
    var activeItem: DeckItem?
    var actions: IPadSidebarActions
    var open: (DeckItem, WorkbenchState.Placement) -> Void
    /// 直接启动（落点 · CLI · 恢复 id）。
    var launch: (LaunchRequest, CliTool, String?) async -> Void
    var close: (SidebarRow) async -> Void
    /// 还会触发的定时条数（行上的小钟）。
    var schedules: (SidebarRow) -> Int
    /// 打开定时任务；nil = 电脑端不支持。
    var openSchedules: ((SidebarRow) -> Void)?
    /// 关闭前的说明：原来的话 + 会停下的定时。
    var closeWarning: (String, SidebarRow) -> String
    var resumeChat: (AcpHistoryEntry) -> Void
    var mirror: (MirrorGroup) -> Void

    func isActive(_ row: SidebarRow) -> Bool {
        guard let activeItem else { return false }
        return row.items.contains { $0.sameTarget(as: activeItem) }
    }
}

extension ComputerLink {
    /// 侧栏一行 = 桌面一个标签；分屏标签整行挂在标签上，不指定格。
    func scheduleTarget(_ row: SidebarRow) -> TabScheduleTarget {
        if row.kind == .agentChat {
            return TabScheduleTarget(computerId: id, tabId: row.primary.targetId, sessionId: nil, title: row.title,
                                     kind: .agentChat, projectPath: nonEmpty(row.projectPath), cliTool: row.engines.last)
        }
        let session = row.primary.targetId
        // 不在桌面布局里的会话，行 id 就是会话 id：没有标签可带
        return TabScheduleTarget(computerId: id, tabId: row.id == session ? nil : row.id, sessionId: session, title: row.title,
                                 kind: .terminal, projectPath: nonEmpty(row.projectPath), cliTool: row.engines.last)
    }
}
