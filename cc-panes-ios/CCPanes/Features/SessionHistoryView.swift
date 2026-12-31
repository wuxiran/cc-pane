import SwiftUI

/// 「全部历史」：终端会话和 Agent 对话按天分组，可按类型 / 工作空间筛选、可搜标题 / 进展 / 首条输入。
/// 还开着的行，左右滑和长按与「会话」首页一样。
struct SessionHistoryView: View {
    struct Scope: Identifiable, Hashable {
        var computerId: String
        var workspace: Workspace
        var id: String { computerId + "|" + workspace.id }
    }

    let hub: ConnectionHub
    let items: [SessionHistoryItem]
    /// 收藏的对话（「只看收藏」时列它们，含电脑索引里已经没有的）；nil = 按收藏标记从 `items` 里挑。
    var favorites: [SessionRow]?
    let workspaces: [Scope]
    let initialWorkspace: String?
    let resuming: String?
    let onOpen: (SessionHistoryItem) -> Void
    @Environment(SessionMarks.self) private var marks
    @State private var query = ""
    @State private var scopeId: String?
    @State private var kind = SessionHistoryItem.Kind.all
    @State private var seeded = false
    @State private var favoritesOnly = false
    @State private var pendingKill: HomeSession?
    @State private var problem: String?
    @State private var scheduling: TabScheduleTarget?

    private var favoriteItems: [SessionHistoryItem] {
        if let favorites { return favorites.sorted { $0.time > $1.time }.map { .session($0) } }
        return items.filter { if case .session(let row) = $0 { FavoriteStore.shared.isFavorite(row) } else { false } }
    }

    var body: some View {
        let q = WorkspaceHome.normalizedQuery(query)
        let scope = workspaces.first { $0.id == scopeId }
        let shown = (favoritesOnly ? favoriteItems : items).filter { item in
            item.matches(q) && item.matches(kind: kind)
                && (scope.map { $0.computerId == item.computerId && item.belongs(to: $0.workspace) } ?? true)
        }
        List {
            ForEach(WorkspaceHome.dayGroups(shown)) { group in
                Section(group.label) {
                    ForEach(group.rows) { row($0, showPlace: scope == nil) }
                }
            }
        }
        .listStyle(.insetGrouped)
        .accessibilityIdentifier("session-history")
        .overlay { if shown.isEmpty { emptyState(q) } }
        .navigationTitle("全部历史")
        .navigationBarTitleDisplayMode(.large)
        .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "搜标题、进展或第一句话")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) { filterMenu(scope) }
        }
        .confirmationDialog("关闭会话？", isPresented: Binding(get: { pendingKill != nil }, set: { if !$0 { pendingKill = nil } }),
                            titleVisibility: .visible, presenting: pendingKill) { session in
            Button("关闭会话", role: .destructive) { Task { problem = await hub.kill(session) } }
        } message: { session in
            let base = "将终止「\(session.title)」及其整棵进程树。"
            Text(hub.link(session.computerId)?.endWarning(base, for: session.scheduleTarget) ?? base)
        }
        .tabSchedulesSheet($scheduling, hub: hub)
        .alert("没能完成", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
            Button("好") {}
        } message: {
            Text(problem ?? "")
        }
        .onAppear {
            guard !seeded else { return }
            seeded = true
            scopeId = workspaces.first { $0.workspace.id == initialWorkspace }?.id
        }
    }

    // MARK: - 行

    @ViewBuilder private func row(_ item: SessionHistoryItem, showPlace: Bool) -> some View {
        let button = Button { onOpen(item) } label: { label(item, showPlace: showPlace) }
            .tint(.primary)
            .disabled(resuming != nil)
        switch item {
        case .session(let row):
            if let card = row.live {
                button.modifier(actions(HomeSession(computerId: row.computerId, kind: .card(card), title: row.title,
                                                    state: .idle, pinned: marks.isPinned(row.computerId, card.sessionId)),
                                        favorite: FavoriteConversation(row: row)))
            } else {
                button.modifier(EndedSessionActions(row: row, onResume: canResume(row) ? { onOpen(item) } : nil))
            }
        case .open(let session):
            button.modifier(actions(session))
        case .chat(_, let computerId):
            let writable = hub.link(computerId)?.canWrite == true
            button.disabled(!writable)
                .swipeActions {
                    if writable { Button("续接", systemImage: "arrow.uturn.forward") { onOpen(item) }.tint(.blue) }
                }
        }
    }

    @ViewBuilder private func label(_ item: SessionHistoryItem, showPlace: Bool) -> some View {
        switch item {
        case .session(let row):
            SessionRowView(row: row, showPlace: showPlace, computer: computerName(row.computerId), busy: resuming == item.id,
                           unread: row.live.map { marks.isUnread(row.computerId, $0.sessionId) } ?? false,
                           favorite: FavoriteStore.shared.isFavorite(row))
        case .open(let session):
            HomeSessionRow(session: session, computer: computerName(session.computerId),
                           schedules: scheduleCount(session))
        case .chat(let entry, let computerId):
            HistoryRow(entry: entry, engines: hub.link(computerId)?.chats?.engines ?? [], computer: computerName(computerId))
        }
    }

    private func actions(_ session: HomeSession, favorite: FavoriteConversation? = nil) -> HomeSessionActions {
        let writable = hub.link(session.computerId)?.canWrite == true
        var delete: (() -> Void)?
        if case .local(let item) = session.kind { delete = { LocalEnvironment.shared.chats.delete(item.id) } }
        return HomeSessionActions(session: session, marks: marks,
                                  onKill: writable && session.isTerminal ? { pendingKill = session } : nil,
                                  onDelete: delete, onSchedule: scheduler(session),
                                  schedules: scheduleCount(session), favorite: favorite)
    }

    private func scheduleCount(_ session: HomeSession) -> Int {
        hub.link(session.computerId)?.activeSchedules(session.scheduleTarget) ?? 0
    }

    private func scheduler(_ session: HomeSession) -> (() -> Void)? {
        guard let target = session.scheduleTarget, hub.link(session.computerId)?.schedulesSupported == true else { return nil }
        return { scheduling = target }
    }

    private func canResume(_ row: SessionRow) -> Bool {
        row.resumableTool != nil && hub.link(row.computerId)?.canWrite == true
    }

    private func computerName(_ id: String) -> String? {
        if id == LocalChatListItem.computerId { return "本机" }
        return hub.links.count > 1 ? hub.name(id) : nil
    }

    // MARK: - 筛选 / 空态

    private func filterMenu(_ scope: Scope?) -> some View {
        Menu {
            Toggle(isOn: $favoritesOnly) { Label("只看收藏", systemImage: "star") }
            Picker("类型", selection: $kind) {
                ForEach(SessionHistoryItem.Kind.allCases) { Text($0.label).tag($0) }
            }
            Picker("工作空间", selection: $scopeId) {
                Text("全部工作空间").tag(String?.none)
                ForEach(workspaces) { Text($0.workspace.displayName).tag(Optional($0.id)) }
            }
        } label: {
            Label(favoritesOnly ? "收藏" : (scope?.workspace.displayName ?? "全部"),
                  systemImage: favoritesOnly ? "star.fill"
                      : (scope == nil && kind == .all ? "line.3.horizontal.decrease.circle" : "line.3.horizontal.decrease.circle.fill"))
                .labelStyle(.titleAndIcon)
        }
        .accessibilityIdentifier("history-filter")
    }

    @ViewBuilder private func emptyState(_ q: String) -> some View {
        if !q.isEmpty {
            ContentUnavailableView.search(text: query)
        } else if favoritesOnly {
            ContentUnavailableView("还没有收藏的对话", systemImage: "star", description: Text("在会话上左右滑或长按，选「收藏」"))
        } else {
            ContentUnavailableView("这里还没有会话记录", systemImage: "clock")
        }
    }
}

/// 已结束的终端会话：右滑收藏，左滑续接 / 收藏，长按同样的菜单。
private struct EndedSessionActions: ViewModifier {
    let row: SessionRow
    var onResume: (() -> Void)?

    func body(content: Content) -> some View {
        content
            .swipeActions(edge: .leading) { favorite }
            .swipeActions(edge: .trailing) { resume; favorite }
            .contextMenu {
                resume
                favorite
                Button("复制会话 ID", systemImage: "number.square") { UIPasteboard.general.string = row.entry.sessionId }
            }
    }

    @ViewBuilder private var resume: some View {
        if let onResume { Button("续接", systemImage: "arrow.uturn.forward", action: onResume).tint(.blue) }
    }

    @ViewBuilder private var favorite: some View {
        if let item = FavoriteConversation(row: row) { FavoriteButton(item: item) }
    }
}

/// 「收藏 / 取消收藏」按钮（左右滑与长按菜单共用）。
struct FavoriteButton: View {
    let item: FavoriteConversation

    var body: some View {
        let on = FavoriteStore.shared.contains(item.id)
        Button(on ? "取消收藏" : "收藏", systemImage: on ? "star.slash" : "star") { FavoriteStore.shared.toggle(item) }
            .tint(.yellow)
    }
}
