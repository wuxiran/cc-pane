package com.ccpanes.core

/**
 * 新建会话的目标：默认在**工作空间**上启动（与桌面侧栏工作空间行「打开终端 / Claude Code / Codex CLI」同口径），
 * 项目是可选的落点。
 */
data class LaunchTarget(
    val computerId: String = "",
    val workspace: Workspace,
    /** null = 在工作空间上启动。 */
    val project: WorkspaceProject? = null,
) {
    val id: String get() = computerId + "|" + workspace.id + "/" + (project?.id ?: "")

    /** 标题：项目名，工作空间启动时为工作空间名。 */
    val title: String get() = project?.displayName ?: workspace.displayName

    /** 选中的项目改为另一个（null = 回到工作空间）。 */
    fun with(project: WorkspaceProject?): LaunchTarget = copy(project = project)

    /** 发给 POST /api/sessions 的参数；工作空间既无路径又无本地项目时为 null（不能启动）。 */
    val request: LaunchRequest?
        get() {
            if (project != null) {
                return LaunchRequest(project.path, workspace.name, workspace.trimmedPath, project.displayName)
            }
            val cwd = workspaceCwd(workspace) ?: return null
            return LaunchRequest(cwd, workspace.name, workspace.trimmedPath, workspace.displayName)
        }

    @Throws(LaunchUnavailableError::class)
    fun requireRequest(): LaunchRequest = request ?: throw LaunchUnavailableError()

    /** 可作为落点的项目（SSH 项目不在本机启动）。 */
    val localProjects: List<WorkspaceProject> get() = workspace.projects.filter { it.ssh == null }

    // Agent 对话的落点（与终端同一套：工作空间优先、项目覆盖）

    /**
     * 新建 Agent 对话的 cwd（POST /api/acp/chats 只要求 cwd 是已存在的绝对目录）：
     * 选了项目 → 项目目录；否则工作空间路径 > 第一个本地项目。
     */
    val chatCwd: String? get() = request?.cwd

    companion object {
        /** 工作空间启动的 cwd：工作空间路径 > 第一个本地项目（桌面 `resolveWorkspaceLaunchOptions` 的本机口径）。 */
        fun workspaceCwd(workspace: Workspace): String? =
            workspace.trimmedPath ?: workspace.projects.firstOrNull { it.ssh == null }?.path

        /** 对话可选的工作空间：未归档、能算出 cwd。Agent Chat 常驻工作空间排最前（它是默认落点）。 */
        fun chatWorkspaces(workspaces: List<Workspace>): List<Workspace> {
            val usable = workspaces.filter { it.archivedAt == null && workspaceCwd(it) != null }
            return usable.filter { it.isAgentChat } + usable.filter { !it.isAgentChat }
        }

        /**
         * 没指定工作空间时的默认落点（桌面 `residentAgentChatCwd`）：
         * Agent Chat 常驻工作空间 → 默认工作空间 → 第一个能启动的工作空间。
         */
        fun defaultChatWorkspace(workspaces: List<Workspace>): Workspace? {
            val usable = chatWorkspaces(workspaces)
            return usable.firstOrNull { it.isAgentChat } ?: usable.firstOrNull { it.isDefault } ?: usable.firstOrNull()
        }
    }
}

/** 一次启动的落点与归属：cwd → `projectPath`，工作空间名 / 路径与桌面同样带上。 */
data class LaunchRequest(
    val cwd: String,
    val workspaceName: String?,
    val workspacePath: String? = null,
    val title: String = pathBasename(cwd),
) {
    constructor(project: WorkspaceProject, workspaceName: String?, workspacePath: String? = null) :
        this(project.path, workspaceName, workspacePath, project.displayName)
}

/** 工作空间既没有路径也没有本地项目：桌面端同样拒绝本机启动（`local_path_missing`）。 */
class LaunchUnavailableError :
    Exception("该工作空间没有设置路径，也没有本地项目，无法启动。请在电脑端设置工作空间路径或选择项目。")
