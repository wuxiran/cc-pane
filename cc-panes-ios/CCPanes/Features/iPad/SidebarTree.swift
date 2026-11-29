import Foundation

// iPad 侧栏树「工作空间 → 项目 → 会话」的纯数据（一台电脑）。
// 会话来自镜像（桌面布局里的终端 / Agent 对话标签、手机启动的、孤儿）+ 活对话列表里不在布局的 Agent 对话，
// 按规范化项目路径挂到项目下；挂不上的进「其他会话」。

struct SidebarSession: Identifiable, Equatable {
    var item: DeckItem
    var title: String
    var tool: String?
    var phase: SessionPhase
    /// 状态短文案（对话卡的「2 待审批」等）；nil = 用相位文案。
    var capsule: String?

    var id: String { item.id }
    var isChat: Bool { item.kind != .terminal }
}

struct SidebarProject: Identifiable, Equatable {
    var workspace: Workspace
    var project: WorkspaceProject
    var sessions: [SidebarSession]

    var id: String { workspace.id + "/" + project.id }
    /// 还活着的会话数（行尾计数）。
    var liveCount: Int { sessions.filter { $0.phase != .exited }.count }
    var top: SessionPhase? { sessions.map(\.phase).max() }
}

struct SidebarWorkspace: Identifiable, Equatable {
    var workspace: Workspace
    var projects: [SidebarProject]

    var id: String { workspace.id }
    var liveCount: Int { projects.reduce(0) { $0 + $1.liveCount } }
}

struct SidebarTree: Equatable {
    var workspaces: [SidebarWorkspace] = []
    var others: [SidebarSession] = []

    var allSessions: [SidebarSession] { workspaces.flatMap { $0.projects.flatMap(\.sessions) } + others }

    func session(_ id: String) -> SidebarSession? { allSessions.first { $0.id == id } }

    static func build(computerId: String, workspaces: [Workspace], groups: [MirrorGroup],
                      chats: [AcpChatSummary]) -> SidebarTree {
        var seen = Set<String>()
        var sessions: [(path: String?, session: SidebarSession)] = []
        for card in groups.flatMap(\.cards) where seen.insert(card.sessionId).inserted {
            let session = SidebarSession(item: card.deckItem(computerId: computerId), title: card.displayTitle,
                                         tool: card.cliTool, phase: card.phase, capsule: card.chat?.capsuleText)
            sessions.append((card.projectPath, session))
        }
        // 手机 / 移动端新建、不在桌面布局里的 Agent 对话（Bot 对话在通讯录里）
        for chat in chats where !chat.isBot && seen.insert(chat.chatId).inserted {
            let mirror = MirrorChat(chatId: chat.chatId, engineId: chat.engineId, liveness: .live, status: chat.status,
                                    pendingPermissions: chat.pendingPermissions ?? 0)
            let route = ChatRoute(chatId: chat.chatId, title: chat.displayTitle, engineId: chat.engineId,
                                  computerId: computerId)
            let session = SidebarSession(item: DeckItem(chat: route), title: chat.displayTitle, tool: chat.engineId,
                                         phase: SessionPhase(chatSessionInfo(mirror, updatedAt: chat.updatedAt)),
                                         capsule: mirror.capsuleText)
            sessions.append((chat.cwd, session))
        }

        var byPath: [String: [SidebarSession]] = [:]
        var tree = SidebarTree()
        var projectPaths = Set<String>()
        for ws in workspaces { for p in ws.projects { projectPaths.insert(normalizeProjectPath(p.path)) } }
        for (path, session) in sessions {
            let key = path.map(normalizeProjectPath) ?? ""
            if !key.isEmpty, projectPaths.contains(key) {
                byPath[key, default: []].append(session)
            } else {
                tree.others.append(session)
            }
        }
        // 同一路径可能挂在多个工作空间下：会话只算在第一个出现的项目里
        var claimed = Set<String>()
        for ws in workspaces where !ws.projects.isEmpty {
            let projects = ws.projects.map { project -> SidebarProject in
                let key = normalizeProjectPath(project.path)
                let owned = claimed.insert(key).inserted ? byPath[key] ?? [] : []
                return SidebarProject(workspace: ws, project: project, sessions: owned)
            }
            if ws.isHidden, projects.allSatisfy({ $0.sessions.isEmpty }) { continue }
            tree.workspaces.append(SidebarWorkspace(workspace: ws, projects: projects))
        }
        return tree
    }
}
