package com.ccpanes.core

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.time.Instant
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch

/**
 * 「工作区」tab：工作空间树 + 启动历史（启动 sheet 的「最近启动」）。进入加载一次，下拉刷新。
 *
 * @param scope [requestReload] 所在的作用域。
 * @param mock 调试：用内置样例工作空间（与镜像样例同一批项目路径），不访问接口。
 */
class WorkspacesModel(
    private val scope: CoroutineScope,
    private val api: APIClient,
    private val mock: Boolean = false,
) {
    var workspaces by mutableStateOf<List<Workspace>>(emptyList())
        private set
    var history by mutableStateOf<List<LaunchRecord>>(emptyList())
        private set
    /**
     * 会话索引（标题 / 最近进展 / 最后活动时间）：工作区首页「继续」与「全部历史」的数据。
     * 旧版电脑端没有这个接口时保持为空，页面只是不显示这两块。
     */
    var index by mutableStateOf<List<SessionIndexEntry>>(emptyList())
        private set
    var loaded by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set

    /** 最近一轮拉取的结果（连接健康度信号）。 */
    var lastOutcome by mutableStateOf(RefreshOutcome.Skipped)
        private set

    val metrics: WorkspaceMetrics get() = WorkspaceMetrics(workspaces)

    suspend fun reload() {
        if (mock) {
            workspaces = sorted(MirrorFixture.workspaces())
            index = MirrorFixture.sessionIndex()
            loaded = true
            lastOutcome = RefreshOutcome.Ok
            return
        }
        val (list, records, entries) = coroutineScope {
            val list = async { capture { api.workspaces() } }
            val records = async { capture { api.launchHistory(limit = 100) } }
            val entries = async { capture { api.sessionIndex(limit = 200) } }
            Triple(list.await(), records.await(), entries.await())
        }
        list.fold(
            onSuccess = {
                workspaces = sorted(it)
                error = null
                lastOutcome = RefreshOutcome.Ok
            },
            onFailure = {
                lastOutcome = RefreshOutcome.of(it)
                if (workspaces.isEmpty()) error = it.message ?: it.toString()
            },
        )
        records.getOrNull()?.let { history = it }
        entries.getOrNull()?.let { index = it }
        loaded = true
    }

    /** [reload] 的非挂起入口。 */
    fun requestReload(): Job = scope.launch { reload() }

    /** 某项目最近可恢复的启动记录（最多 5 条）。 */
    fun resumable(target: LaunchTarget): List<LaunchRecord> = target.request?.let { resumable(it.cwd) }.orEmpty()

    fun resumable(path: String): List<LaunchRecord> {
        val key = normalizeProjectPath(path)
        return history.asSequence()
            .filter { it.canResume && normalizeProjectPath(it.projectPath.orEmpty()) == key }
            .take(5)
            .toList()
    }

    /** 最近启动过的项目（按启动时间倒序、同项目去重），仅限仍在工作空间里的项目。 */
    fun recentProjects(limit: Int = 8): List<RecentProject> {
        val index = mutableMapOf<String, Pair<Workspace, WorkspaceProject>>()
        for (ws in workspaces) {
            for (project in ws.projects) index.putIfAbsent(normalizeProjectPath(project.path), ws to project)
        }
        val seen = mutableSetOf<String>()
        val result = mutableListOf<RecentProject>()
        for (record in history) {
            val key = normalizeProjectPath(record.projectPath.orEmpty())
            val (ws, project) = index[key] ?: continue
            if (!seen.add(key)) continue
            result += RecentProject(ws, project, record)
            if (result.size >= limit) break
        }
        return result
    }

    companion object {
        /** 置顶在前，其余按显示名；已归档的不展示（Flutter 版未过滤归档）。 */
        fun sorted(list: List<Workspace>): List<Workspace> =
            list.filter { it.archivedAt == null }
                .sortedWith(compareByDescending<Workspace> { it.isPinned }.thenBy(LocalizedStandardOrder) { it.displayName })
    }
}

data class WorkspaceMetrics(
    val workspaces: Int,
    val projects: Int,
    val pinned: Int,
    val hidden: Int,
) {
    constructor(list: List<Workspace>) : this(
        workspaces = list.size,
        projects = list.sumOf { it.projects.size },
        pinned = list.count { it.isPinned },
        hidden = list.count { it.isHidden },
    )
}

data class RecentProject(
    val workspace: Workspace,
    val project: WorkspaceProject,
    val record: LaunchRecord,
) {
    val id: String get() = workspace.id + "/" + project.id
    val launchedAt: Instant? get() = record.launchedAt?.let(::parseLooseISO8601)
}
