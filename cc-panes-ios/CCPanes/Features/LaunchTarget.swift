import Foundation

/// 新建会话的目标：默认在**工作空间**上启动（与桌面侧栏工作空间行「打开终端 / Claude Code / Codex CLI」同口径），
/// 项目是可选的落点。
struct LaunchTarget: Identifiable {
    var computerId: String = ""
    let workspace: Workspace
    /// nil = 在工作空间上启动。
    var project: WorkspaceProject? = nil

    var id: String { computerId + "|" + workspace.id + "/" + (project?.id ?? "") }

    /// 标题：项目名，工作空间启动时为工作空间名。
    var title: String { project?.displayName ?? workspace.displayName }

    /// 选中的项目改为另一个（nil = 回到工作空间）。
    func with(project: WorkspaceProject?) -> LaunchTarget {
        LaunchTarget(computerId: computerId, workspace: workspace, project: project)
    }

    /// 发给 POST /api/sessions 的参数；工作空间既无路径又无本地项目时为 nil（不能启动）。
    var request: LaunchRequest? {
        if let project {
            return LaunchRequest(cwd: project.path, workspaceName: workspace.name,
                                 workspacePath: workspace.trimmedPath, title: project.displayName)
        }
        guard let cwd = Self.workspaceCwd(workspace) else { return nil }
        return LaunchRequest(cwd: cwd, workspaceName: workspace.name, workspacePath: workspace.trimmedPath,
                             title: workspace.displayName)
    }

    /// 工作空间启动的 cwd：工作空间路径 > 第一个本地项目（桌面 `resolveWorkspaceLaunchOptions` 的本机口径）。
    static func workspaceCwd(_ workspace: Workspace) -> String? {
        workspace.trimmedPath ?? workspace.projects.first { $0.ssh == nil }?.path
    }
}

/// 一次启动的落点与归属：cwd → `projectPath`，工作空间名 / 路径与桌面同样带上。
struct LaunchRequest: Equatable, Sendable {
    var cwd: String
    var workspaceName: String?
    var workspacePath: String?
    var title: String
    /// 用哪份运行配置；nil = 新会话按电脑端设置，续接沿用原来那份。
    var launchProfileId: String?

    init(cwd: String, workspaceName: String?, workspacePath: String? = nil, title: String? = nil) {
        self.cwd = cwd
        self.workspaceName = workspaceName
        self.workspacePath = workspacePath
        self.title = title ?? pathBasename(cwd)
    }

    init(project: WorkspaceProject, workspaceName: String?, workspacePath: String? = nil) {
        self.init(cwd: project.path, workspaceName: workspaceName, workspacePath: workspacePath,
                  title: project.displayName)
    }
}

extension Workspace {
    var trimmedPath: String? { nonEmpty(path?.trimmingCharacters(in: .whitespaces)) }
}

/// 工作空间既没有路径也没有本地项目：桌面端同样拒绝本机启动（`local_path_missing`）。
struct LaunchUnavailableError: LocalizedError {
    var errorDescription: String? { "该工作空间没有设置路径，也没有本地项目，无法启动。请在电脑端设置工作空间路径或选择项目。" }
}

extension LaunchTarget {
    /// 新会话带上这台电脑、这个 CLI 上次选的运行配置（先核对还在不在）；续接不带（沿用原来那份）。
    func requireRequest(_ tool: CliTool, resumeId: String? = nil, api: APIClient?) async throws -> LaunchRequest {
        guard var request else { throw LaunchUnavailableError() }
        if resumeId == nil, tool != .none {
            request.launchProfileId = await LaunchProfileChoice.validated(computerId, tool.rawValue, .terminal) {
                try? await api?.launchProfiles()
            }
        }
        return request
    }

    /// 可作为落点的项目（SSH 项目不在本机启动）。
    var localProjects: [WorkspaceProject] { workspace.projects.filter { $0.ssh == nil } }
}

// MARK: - Agent 对话的落点（与终端同一套：工作空间优先、项目覆盖）

extension LaunchTarget {
    /// 新建 Agent 对话的 cwd（POST /api/acp/chats 只要求 cwd 是已存在的绝对目录）：
    /// 选了项目 → 项目目录；否则工作空间路径 > 第一个本地项目。
    var chatCwd: String? { request?.cwd }

    /// 对话可选的工作空间：未归档、能算出 cwd。Agent Chat 常驻工作空间排最前（它是默认落点）。
    static func chatWorkspaces(_ workspaces: [Workspace]) -> [Workspace] {
        let usable = workspaces.filter { $0.archivedAt == nil && workspaceCwd($0) != nil }
        return usable.filter(\.isAgentChat) + usable.filter { !$0.isAgentChat }
    }

    /// 没指定工作空间时的默认落点（桌面 `residentAgentChatCwd`）：
    /// Agent Chat 常驻工作空间 → 默认工作空间 → 第一个能启动的工作空间。
    static func defaultChatWorkspace(_ workspaces: [Workspace]) -> Workspace? {
        let usable = chatWorkspaces(workspaces)
        return usable.first(where: \.isAgentChat) ?? usable.first(where: \.isDefault) ?? usable.first
    }
}

extension Workspace {
    /// 落点选择器里的名字：Agent Chat 常驻工作空间显示「Agent Chat」（桌面 workspaceDisplayLabel）。
    var launchLabel: String { isAgentChat ? (nonEmpty(alias) ?? "Agent Chat") : displayName }
}
