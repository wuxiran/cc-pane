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
    func requireRequest() throws -> LaunchRequest {
        guard let request else { throw LaunchUnavailableError() }
        return request
    }

    /// 可作为落点的项目（SSH 项目不在本机启动）。
    var localProjects: [WorkspaceProject] { workspace.projects.filter { $0.ssh == nil } }
}
