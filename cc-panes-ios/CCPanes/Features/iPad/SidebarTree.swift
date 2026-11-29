import Foundation

// iPad 侧栏「工作空间」树的纯数据（一台电脑），逐条对齐桌面 Explorer：
// - 行 = 一个**桌面标签**（分屏的多个 leaf 合成一行，计 ×N），只列有活会话的终端标签与 Agent 对话标签
//   （web/components/sidebar/workspaceTerminals.ts::collectTerminalRows）；
//   iPad 自己启动的会话 / 新建的对话（不在桌面布局里）同样各成一行——它们在 iPad 上就是标签。
// - 归属：标签记录的 workspaceName 精确匹配 > 项目路径反查；都失败丢弃（错误归属比不显示更糟）。
// - 工作空间顺序 = 后端 list_workspaces 排序律；列出口径同 WorkspaceTree（去掉默认 / 空 Agent Chat / 已归档）。
// - 分组：有分组时各组一节 +「未分组」一节；没有分组时平铺（workspaceDnd.ts::partitionWorkspaces）。

/// 侧栏一行会话（= 桌面一个标签）。
struct SidebarRow: Identifiable, Equatable {
    enum Kind: Equatable { case terminal, agentChat }

    /// 桌面标签 id；不在桌面布局里的会话用会话 id。
    var id: String
    var kind: Kind
    /// 标签里的各会话（终端 leaf）；点按打开 `primary`。
    var items: [DeckItem]
    var primary: DeckItem
    var title: String
    var projectName: String
    var projectPath: String?
    var status: DesktopStatus?
    var toolName: String?
    var engines: [String]
    var lastActivity: Date?
    var pinned = false
    var sessionCount: Int { items.count }
    /// CLI 会话 id（复制会话 ID 用）。
    var resumeId: String?
    var workspaceId: String?
}

struct SidebarWorkspaceNode: Identifiable, Equatable {
    var workspace: Workspace
    /// 置顶的在前，其余保持布局序。
    var rows: [SidebarRow]
    var id: String { workspace.id }

    /// 行尾 WSL 徽章（`hasWorkspaceWslPath`）。
    var isWsl: Bool {
        if isWslUncPath(workspace.path) { return true }
        guard let root = workspace.projects.first(where: { $0.ssh == nil }) else { return false }
        return !(root.wslRemotePath ?? "").trimmingCharacters(in: .whitespaces).isEmpty || isWslUncPath(root.path)
    }

    /// 「打开终端」的落点：工作空间路径 > 第一个本地项目（`resolveWorkspaceLaunchOptions` 的本机口径）。
    var launchProject: WorkspaceProject? {
        if let path = nonEmpty(workspace.path?.trimmingCharacters(in: .whitespaces)) {
            return workspace.projects.first { normalizeProjectPath($0.path) == normalizeProjectPath(path) }
                ?? WorkspaceProject(id: "workspace-root:" + workspace.id, path: path, alias: workspace.displayName)
        }
        return workspace.projects.first { $0.ssh == nil }
    }
}

struct SidebarSection: Identifiable, Equatable {
    enum Kind: Equatable { case flat, group(String), ungrouped }
    var kind: Kind
    var workspaces: [SidebarWorkspaceNode]

    var id: String {
        switch kind {
        case .flat: "flat"
        case .group(let name): "group:" + name
        case .ungrouped: SidebarSection.ungroupedKey
        }
    }

    static let ungroupedKey = "__ungrouped__"
}

struct SidebarTree: Equatable {
    var sections: [SidebarSection] = []
    /// 所有能归属到工作空间的行（含没列出的默认工作空间里的；任务视图跨工作空间用）。
    var rows: [SidebarRow] = []
    /// 列出的工作空间数（空态判断）。
    var listedCount: Int { sections.reduce(0) { $0 + $1.workspaces.count } }
    var nodes: [SidebarWorkspaceNode] { sections.flatMap(\.workspaces) }

    static func build(computerId: String, workspaces: [Workspace], groups: [MirrorGroup],
                      chats: [AcpChatSummary], labels: [String: SessionIndexEntry]) -> SidebarTree {
        let rows = buildRows(computerId: computerId, workspaces: workspaces, groups: groups, chats: chats,
                             labels: labels)
        var byWorkspace: [String: [SidebarRow]] = [:]
        for row in rows { if let id = row.workspaceId { byWorkspace[id, default: []].append(row) } }
        let listed = desktopOrder(workspaces).filter { ws in
            !ws.isDefault && (!ws.isAgentChat || !ws.projects.isEmpty) && ws.archivedAt == nil
        }
        let nodes = listed.map { ws in
            SidebarWorkspaceNode(workspace: ws, rows: pinnedFirst(byWorkspace[ws.id] ?? []))
        }
        return SidebarTree(sections: partition(nodes), rows: rows.filter { $0.workspaceId != nil })
    }

    /// 置顶在前，同类保持原序（稳定）。
    static func pinnedFirst(_ rows: [SidebarRow]) -> [SidebarRow] {
        rows.filter(\.pinned) + rows.filter { !$0.pinned }
    }

    /// 有分组：各组（按出现顺序）+「未分组」；无分组：平铺一节。
    static func partition(_ nodes: [SidebarWorkspaceNode]) -> [SidebarSection] {
        var order: [String] = []
        var members: [String: [SidebarWorkspaceNode]] = [:]
        var ungrouped: [SidebarWorkspaceNode] = []
        for node in nodes {
            guard let group = normalizedGroup(node.workspace) else { ungrouped.append(node); continue }
            if members[group] == nil { order.append(group) }
            members[group, default: []].append(node)
        }
        guard !order.isEmpty else { return nodes.isEmpty ? [] : [SidebarSection(kind: .flat, workspaces: nodes)] }
        var sections = order.map { SidebarSection(kind: .group($0), workspaces: members[$0] ?? []) }
        if !ungrouped.isEmpty { sections.append(SidebarSection(kind: .ungrouped, workspaces: ungrouped)) }
        return sections
    }

    static func normalizedGroup(_ ws: Workspace) -> String? {
        nonEmpty(ws.group?.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    /// 后端排序律：默认 → Agent Chat → 有分组（组间按组内最小 sort_order，再按组名）→ 未分组
    /// → pinned → sort_order 升序（无值殿后）→ created_at。
    static func desktopOrder(_ list: [Workspace]) -> [Workspace] {
        var groupMin: [String: Int] = [:]
        for ws in list {
            guard let group = normalizedGroup(ws) else { continue }
            groupMin[group] = min(groupMin[group] ?? Int.max, ws.sortOrder ?? Int.max)
        }
        return list.enumerated().sorted { lhs, rhs in
            let a = lhs.element, b = rhs.element
            if a.isDefault != b.isDefault { return a.isDefault }
            if a.isAgentChat != b.isAgentChat { return a.isAgentChat }
            switch (normalizedGroup(a), normalizedGroup(b)) {
            case let (ga?, gb?) where ga != gb:
                let ma = groupMin[ga] ?? Int.max, mb = groupMin[gb] ?? Int.max
                return ma != mb ? ma < mb : ga < gb
            case (.some, nil): return true
            case (nil, .some): return false
            default: break
            }
            if a.isPinned != b.isPinned { return a.isPinned }
            switch (a.sortOrder, b.sortOrder) {
            case let (sa?, sb?) where sa != sb: return sa < sb
            case (.some, nil): return true
            case (nil, .some): return false
            default: break
            }
            let ca = a.createdAt ?? "", cb = b.createdAt ?? ""
            return ca != cb ? ca < cb : lhs.offset < rhs.offset
        }.map(\.element)
    }
}

// MARK: - 行

extension SidebarTree {
    static func buildRows(computerId: String, workspaces: [Workspace], groups: [MirrorGroup],
                          chats: [AcpChatSummary], labels: [String: SessionIndexEntry]) -> [SidebarRow] {
        var rows: [SidebarRow] = []
        var seen = Set<String>()
        var rowIndex: [String: Int] = [:]
        for group in groups where group.kind != .orphan {
            for card in group.cards where seen.insert(card.sessionId).inserted {
                let key = card.tab?.tabId ?? card.sessionId
                if let index = rowIndex[key] {
                    rows[index] = merged(rows[index], card, computerId: computerId, labels: labels)
                    continue
                }
                let workspaceName = card.tab?.workspaceName ?? card.workspaceName
                var row = makeRow(card, computerId: computerId, labels: labels)
                row.workspaceId = resolveWorkspace(name: workspaceName, path: card.projectPath, in: workspaces)
                rowIndex[key] = rows.count
                rows.append(row)
            }
        }
        // iPad / 手机新建、不在桌面布局里的 Agent 对话（Bot 对话在通讯录里）
        for chat in chats where !chat.isBot && seen.insert(chat.chatId).inserted {
            let mirror = MirrorChat(chatId: chat.chatId, engineId: chat.engineId, liveness: .live, status: chat.status,
                                    pendingPermissions: chat.pendingPermissions ?? 0)
            let route = ChatRoute(chatId: chat.chatId, title: chat.displayTitle, engineId: chat.engineId,
                                  computerId: computerId)
            let item = DeckItem(chat: route)
            var row = SidebarRow(id: chat.chatId, kind: .agentChat, items: [item], primary: item,
                                 title: SidebarText.sessionTitle(tabTitle: chat.displayTitle, renamed: false,
                                                                 sessionTitle: chat.title, firstPrompt: nil),
                                 projectName: chat.cwd.map(pathBasename) ?? "", projectPath: chat.cwd,
                                 status: chatStatus(mirror), engines: SidebarText.engineSequence([chat.engineId]),
                                 lastActivity: dateFromMillis(chat.updatedAt))
            row.workspaceId = resolveWorkspace(name: nil, path: chat.cwd, in: workspaces)
            rows.append(row)
        }
        return rows
    }

    /// Agent 对话 → 终端同款状态（agentChatRows.ts::chatStatus）；状态未知（没拉到活列表 / 不在活列表）为 nil。
    static func chatStatus(_ chat: MirrorChat) -> DesktopStatus? {
        guard chat.liveness == .live else { return nil }
        switch chat.phase {
        case .failed: return .error
        case .exited: return .exited
        case .starting: return .initializing
        default: break
        }
        if chat.pendingPermissions > 0 { return .waitingInput }
        return chat.phase == .generating ? .thinking : .idle
    }

    private static func makeRow(_ card: MirrorCard, computerId: String,
                                labels: [String: SessionIndexEntry]) -> SidebarRow {
        let item = card.deckItem(computerId: computerId)
        let label = card.tab?.resumeId.flatMap { labels[$0] }
        let status: DesktopStatus? = card.chat.map(chatStatus)
            ?? DesktopStatus(raw: card.info.status, exited: card.info.exited)
        let sessionTitle = card.chat != nil ? card.title : label?.title
        let title = SidebarText.sessionTitle(tabTitle: card.title, renamed: card.tab?.titleRenamed ?? false,
                                             sessionTitle: card.chat != nil && card.title == "Agent Chat" ? nil : sessionTitle,
                                             firstPrompt: label?.firstPrompt)
        let activity = dateFromMillis(card.info.lastOutputAt) ?? label.flatMap { dateFromMillis($0.mtimeMs) }
        return SidebarRow(id: card.tab?.tabId ?? card.sessionId, kind: card.isAgentChat ? .agentChat : .terminal,
                          items: [item], primary: item, title: title,
                          projectName: card.projectPath.map(pathBasename) ?? card.projectName ?? "",
                          projectPath: card.projectPath, status: status, toolName: card.info.currentToolName,
                          engines: SidebarText.engineSequence([card.cliTool ?? label?.cliTool]),
                          lastActivity: activity, pinned: card.tab?.pinned ?? false, resumeId: card.tab?.resumeId)
    }

    /// 同一标签的下一个 leaf：并入会话、状态取最严重、引擎按最近输出排、聚焦的 leaf 作为点按目标。
    private static func merged(_ row: SidebarRow, _ card: MirrorCard, computerId: String,
                               labels: [String: SessionIndexEntry]) -> SidebarRow {
        var row = row
        let item = card.deckItem(computerId: computerId)
        row.items.append(item)
        if card.isActiveLeaf { row.primary = item }
        let status = DesktopStatus(raw: card.info.status, exited: card.info.exited)
        if let status, row.status.map({ status.severity < $0.severity }) ?? true {
            row.status = status
            row.toolName = card.info.currentToolName
        }
        let at = dateFromMillis(card.info.lastOutputAt)
        if let at, row.lastActivity.map({ at >= $0 }) ?? true {
            row.engines = SidebarText.engineSequence(row.engines + [card.cliTool])
            row.lastActivity = at
        } else {
            row.engines = SidebarText.engineSequence([card.cliTool] + row.engines)
        }
        if row.resumeId == nil { row.resumeId = card.tab?.resumeId }
        if let label = card.tab?.resumeId.flatMap({ labels[$0] }), !(card.tab?.titleRenamed ?? false),
           row.title == SidebarText.oneLine(card.title) {
            row.title = SidebarText.sessionTitle(tabTitle: card.title, renamed: false, sessionTitle: label.title,
                                                 firstPrompt: label.firstPrompt)
        }
        return row
    }

    /// 归属：workspaceName 精确 > 项目路径等价反查（同路径挂多个工作空间时优先同名）；都失败 nil。
    static func resolveWorkspace(name: String?, path: String?, in workspaces: [Workspace]) -> String? {
        if let name = nonEmpty(name), let ws = workspaces.first(where: { $0.name == name }) { return ws.id }
        guard let key = nonEmpty(path.map(normalizeProjectPath)) else { return nil }
        let matches = workspaces.filter { ws in ws.projects.contains { normalizeProjectPath($0.path) == key } }
        return (matches.first { $0.name == name } ?? matches.first)?.id
    }
}

/// `\\wsl$\…` / `\\wsl.localhost\…`（正反斜杠皆可）。
func isWslUncPath(_ path: String?) -> Bool {
    guard let path else { return false }
    let lower = path.replacingOccurrences(of: "\\", with: "/").lowercased()
    return lower.hasPrefix("//wsl$/") || lower.hasPrefix("//wsl.localhost/")
}
