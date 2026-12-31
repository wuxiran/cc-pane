package com.ccpanes.android.workspace

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AddCircle
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.FolderOff
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.SearchOff
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ccpanes.android.ComputerLink
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.HomeDestination
import com.ccpanes.android.HomeRouter
import com.ccpanes.android.HomeTab
import com.ccpanes.android.tabschedules.availableTabSchedules
import com.ccpanes.android.tabschedules.TabSchedule
import com.ccpanes.android.tabschedules.TabScheduleMark
import com.ccpanes.android.tabschedules.TabScheduleMenuItem
import com.ccpanes.android.tabschedules.TabSchedulesSheet
import com.ccpanes.android.tabschedules.TabScheduleTarget
import com.ccpanes.android.TerminalRoute
import com.ccpanes.android.home.HomeTopBar
import com.ccpanes.android.home.issue
import com.ccpanes.android.launch.LaunchSheet
import com.ccpanes.android.launch.ProjectMonogram
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.LinkIssueRow
import com.ccpanes.android.mirror.SearchField
import com.ccpanes.android.mirror.UnavailableView
import com.ccpanes.android.mirror.chatRoute
import com.ccpanes.android.mirror.cliDisplayName
import com.ccpanes.android.mirror.terminalRoute
import com.ccpanes.android.mirror.tertiaryText
import com.ccpanes.android.ui.PageTopBar
import com.ccpanes.core.APIError
import com.ccpanes.core.CliTool
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.LaunchRequest
import com.ccpanes.core.LaunchTarget
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.SessionPhase
import com.ccpanes.core.Workspace
import com.ccpanes.core.WorkspaceProject
import com.ccpanes.core.abbreviatePath
import com.ccpanes.core.dateFromMillis
import com.ccpanes.core.design.CLIGlyph
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.PhaseDot
import com.ccpanes.core.design.color
import com.ccpanes.core.normalizeProjectPath
import com.ccpanes.core.shortRelative
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.launch

/** 「工作区」tab 本栏导航：某个工作空间、全部历史（可限定到一个工作空间）。终端页推到根导航栈。 */
sealed interface WorkspaceRoute {
    data class Detail(val computerId: String, val workspaceId: String) : WorkspaceRoute
    data class History(val computerId: String? = null, val workspaceId: String? = null) : WorkspaceRoute
}

/** 「工作区」tab 跨 tab 切换要保留的界面状态（本栏导航、筛选词、启动 sheet）。 */
class WorkspaceTabState {
    val path = mutableStateListOf<WorkspaceRoute>()
    var query by mutableStateOf("")
    var launching by mutableStateOf<LaunchTarget?>(null)
    /** 正在续接的会话行 id（期间其他会话行禁用）。 */
    var resuming by mutableStateOf<String?>(null)
    /** 调试落点（`workspaceOpen`）只应用一次。 */
    var debugOpened = false
}

private const val CONTINUE_LIMIT = 4
private const val SEARCH_LIMIT = 12
private const val SORT_KEY = "workspaceSort"

/** 规范化项目路径 → 该项目在这台电脑上的活会话卡（电脑布局 + 手机远程 + 孤儿）。 */
private fun sessions(link: ComputerLink): Map<String, List<MirrorCard>> {
    val map = LinkedHashMap<String, MutableList<MirrorCard>>()
    for (card in cards(link)) {
        val path = card.projectPath?.takeIf { it.isNotEmpty() } ?: continue
        map.getOrPut(normalizeProjectPath(path)) { mutableListOf() } += card
    }
    return map
}

private fun cards(link: ComputerLink): List<MirrorCard> = link.mirror?.state?.groups.orEmpty().flatMap { it.cards }

private fun rows(link: ComputerLink): List<SessionRow> {
    val model = link.workspaces ?: return emptyList()
    return WorkspaceHome.rows(link.id, model.index, model.history, cards(link))
}

/** 全部在线电脑的会话行，按最后活动时间倒序。 */
private fun allRows(hub: ConnectionHub): List<SessionRow> = hub.links.flatMap(::rows).sortedByDescending { it.time }

private fun visibleWorkspaces(link: ComputerLink): List<Workspace> =
    link.workspaces?.workspaces.orEmpty().filter { it.projects.isNotEmpty() || it.trimmedPath != null }

private fun workspacePhases(workspace: Workspace, live: Map<String, List<MirrorCard>>): List<SessionPhase> {
    val keys = workspace.projects.map { normalizeProjectPath(it.path) }.toMutableSet()
    workspace.trimmedPath?.let { keys += normalizeProjectPath(it) }
    return keys.flatMap { live[it].orEmpty() }.map { it.phase }.filter { it != SessionPhase.Exited }
}

/**
 * 「工作区」tab：先回答「我要接着干哪件事」，再回答「我要去哪个工作空间」。
 * 首页 = 筛选框 + 「继续」（最近的会话：标题 / 最近进展 / 状态，点一下续接）+ 工作空间列表（一行一个，
 * 默认按最近使用排序）。点工作空间进去才看它的会话与项目；「全部历史」按天分组、可按工作空间筛选。
 * 启动仍走启动 sheet / 一键启动，启动在项目所在的电脑上。
 *
 * @param onOpenTerminal 启动 / 打开会话后进终端页。
 * @param launchSheetProject 调试 `launchSheet <项目名>`：数据到达后打开该项目的启动 sheet（只打开不启动）。
 * @param workspaceOpen 调试 `workspaceOpen history|<工作空间名>`：直接落在全部历史 / 某个工作空间里。
 */
@Composable
fun WorkspaceTabView(
    hub: ConnectionHub,
    router: HomeRouter,
    state: WorkspaceTabState,
    store: KeyValueStore,
    onOpenTerminal: (TerminalRoute) -> Unit,
    modifier: Modifier = Modifier,
    launchSheetProject: String? = null,
    workspaceOpen: String? = null,
    actions: @Composable RowScope.() -> Unit = {},
) {
    val scope = rememberCoroutineScope()
    var quickError by remember { mutableStateOf<String?>(null) }
    var scheduling by remember { mutableStateOf<SessionRow?>(null) }
    var sort by remember { mutableStateOf(WorkspaceSort.of(store.string(SORT_KEY))) }

    fun openCard(card: MirrorCard, computerId: String) {
        // 桌面布局里的 Agent 对话：去「对话」打开同一个 chatId；终端卡进终端页
        val chat = card.chatRoute(computerId)
        if (chat != null) router.open(HomeDestination.Chat(chat)) else onOpenTerminal(card.terminalRoute(computerId))
    }

    fun quickLaunch(target: LaunchTarget, tool: CliTool) {
        scope.launch {
            val mirror = hub.link(target.computerId)?.mirror ?: return@launch
            try {
                val request = target.requireRequest()
                val id = mirror.launch(request, tool)
                onOpenTerminal(TerminalRoute(sessionId = id, title = request.title, computerId = target.computerId))
            } catch (e: CancellationException) {
                throw e
            } catch (_: APIError.Forbidden) {
                quickError = "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
            } catch (e: Exception) {
                quickError = e.message ?: e.toString()
            }
        }
    }

    /** 点一条会话：还活着就进去；已结束的在原目录里用原来的 CLI 续接。 */
    fun open(row: SessionRow) {
        row.live?.let {
            openCard(it, row.computerId)
            return
        }
        val link = hub.link(row.computerId)
        val mirror = link?.mirror
        if (link == null || mirror == null) {
            quickError = "这台电脑现在不在线。"
            return
        }
        val tool = row.resumableTool
        if (tool == null) {
            quickError = "这个会话用的是 ${cliDisplayName(row.entry.cliTool)}，手机上还不能直接续接。"
            return
        }
        if (!link.canWrite) {
            quickError = "远程只读模式：电脑端未允许远程写入，无法续接会话。"
            return
        }
        if (state.resuming != null) return
        state.resuming = row.id
        val workspace = link.workspaces?.workspaces.orEmpty().firstOrNull { WorkspaceHome.belongs(row, it) }
        val request = LaunchRequest(
            cwd = row.entry.cwd, workspaceName = workspace?.name ?: row.entry.workspaceName,
            workspacePath = workspace?.trimmedPath, title = row.title,
        )
        scope.launch {
            try {
                val id = mirror.launch(request, tool, resumeId = row.entry.sessionId)
                onOpenTerminal(TerminalRoute(sessionId = id, title = row.title, computerId = row.computerId))
            } catch (e: CancellationException) {
                throw e
            } catch (_: APIError.Forbidden) {
                quickError = "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
            } catch (e: Exception) {
                quickError = e.message ?: e.toString()
            } finally {
                state.resuming = null
            }
        }
    }

    val actionsSet = WorkspaceActions(
        onLaunch = { state.launching = it },
        onQuick = ::quickLaunch,
        onOpen = ::open,
        onPush = { state.path += it },
        schedulesOf = { row ->
            row.live?.let { card -> hub.link(row.computerId)?.availableTabSchedules?.active(TabScheduleTarget.of(card)) }
        },
        onSchedules = { scheduling = it },
    )

    // 统一搜索点了一个项目：进它所在的工作空间并打开启动 sheet
    val loadedCounts = hub.links.map { it.workspaces?.workspaces?.size ?: 0 }
    val pending = router.pending
    LaunchedEffect(pending, loadedCounts) {
        val destination = pending as? HomeDestination.Project ?: return@LaunchedEffect
        val ws = hub.link(destination.computerId)?.workspaces?.workspaces?.firstOrNull { it.id == destination.workspaceId }
        val project = ws?.projects?.firstOrNull { it.id == destination.projectId } ?: return@LaunchedEffect
        if (router.take(HomeTab.Workspace) == null) return@LaunchedEffect
        state.path.clear()
        state.path += WorkspaceRoute.Detail(destination.computerId, ws.id)
        state.launching = LaunchTarget(destination.computerId, ws, project)
    }

    // 调试落点：`workspaceOpen` 进全部历史 / 某个工作空间；`launchSheet` 打开某项目的启动 sheet（只打开不启动）
    LaunchedEffect(loadedCounts) {
        if (!state.debugOpened && workspaceOpen != null && hub.links.any { it.workspaces?.loaded == true }) {
            if (workspaceOpen == "history") {
                state.debugOpened = true
                state.path += WorkspaceRoute.History()
            } else {
                for (link in hub.links) {
                    val ws = link.workspaces?.workspaces?.firstOrNull { it.displayName == workspaceOpen } ?: continue
                    state.debugOpened = true
                    state.path += WorkspaceRoute.Detail(link.id, ws.id)
                    break
                }
            }
        }
        if (state.launching != null || launchSheetProject == null) return@LaunchedEffect
        for (link in hub.links) {
            val ws = link.workspaces?.workspaces?.firstOrNull { w -> w.projects.any { it.displayName == launchSheetProject } } ?: continue
            val project = ws.projects.first { it.displayName == launchSheetProject }
            state.launching = LaunchTarget(link.id, ws, project)
            break
        }
    }

    BackHandler(enabled = state.path.isNotEmpty()) { state.path.removeAt(state.path.lastIndex) }
    val back = { if (state.path.isNotEmpty()) state.path.removeAt(state.path.lastIndex) }

    when (val route = state.path.lastOrNull()) {
        null -> HomePage(hub, state, sort, { sort = it; store.set(SORT_KEY, it.rawValue) }, actionsSet, modifier, actions)
        is WorkspaceRoute.Detail -> {
            val link = hub.link(route.computerId)
            val workspace = link?.workspaces?.workspaces?.firstOrNull { it.id == route.workspaceId }
            if (link == null || workspace == null) {
                Scaffold(modifier, containerColor = DK.canvas, topBar = { PageTopBar("工作空间", onBack = back) }) { padding ->
                    UnavailableView("这个工作空间不在了", Icons.Filled.FolderOff, Modifier.padding(padding))
                }
            } else {
                DetailPage(hub, link, workspace, state, actionsSet, back, modifier)
            }
        }
        is WorkspaceRoute.History -> HistoryPage(hub, route, state, actionsSet, back, modifier)
    }

    state.launching?.let { target ->
        val link = hub.link(target.computerId)
        val workspaces = link?.workspaces
        val mirror = link?.mirror
        if (link == null || workspaces == null || mirror == null) {
            state.launching = null
        } else {
            val live = sessions(link)
            LaunchSheet(
                target = target,
                records = { workspaces.resumable(it) },
                canWrite = link.canWrite,
                onLaunch = { chosen, tool, resumeId ->
                    val request = chosen.requireRequest()
                    val id = mirror.launch(request, tool, resumeId)
                    state.launching = null
                    onOpenTerminal(TerminalRoute(sessionId = id, title = request.title, computerId = link.id))
                },
                onDismiss = { state.launching = null },
                running = { t -> t.request?.let { live[normalizeProjectPath(it.cwd)] }.orEmpty() },
                previews = mirror.previews,
                onOpen = { card ->
                    state.launching = null
                    openCard(card, link.id)
                },
            )
        }
    }

    scheduling?.let { row ->
        val link = hub.link(row.computerId)
        val card = row.live
        if (link == null || card == null) {
            scheduling = null
        } else {
            TabSchedulesSheet(link, TabScheduleTarget.of(card), onDismiss = { scheduling = null })
        }
    }

    quickError?.let { message ->
        AlertDialog(
            onDismissRequest = { quickError = null },
            title = { Text("没能打开") },
            text = { Text(message) },
            confirmButton = { TextButton(onClick = { quickError = null }) { Text("好") } },
        )
    }
}

private class WorkspaceActions(
    val onLaunch: (LaunchTarget) -> Unit,
    val onQuick: (LaunchTarget, CliTool) -> Unit,
    val onOpen: (SessionRow) -> Unit,
    val onPush: (WorkspaceRoute) -> Unit,
    /** 这条会话还会触发的定时；null = 会话没在跑或电脑端不支持（不出入口）。 */
    val schedulesOf: (SessionRow) -> List<TabSchedule>?,
    val onSchedules: (SessionRow) -> Unit,
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Refreshable(hub: ConnectionHub, modifier: Modifier, content: @Composable () -> Unit) {
    val scope = rememberCoroutineScope()
    var refreshing by remember { mutableStateOf(false) }
    PullToRefreshBox(
        isRefreshing = refreshing,
        onRefresh = {
            scope.launch {
                refreshing = true
                try {
                    hub.refreshAll()
                } finally {
                    refreshing = false
                }
            }
        },
        modifier = modifier,
    ) { content() }
}

// region Home

@Composable
private fun HomePage(
    hub: ConnectionHub,
    state: WorkspaceTabState,
    sort: WorkspaceSort,
    onSort: (WorkspaceSort) -> Unit,
    actions: WorkspaceActions,
    modifier: Modifier,
    topActions: @Composable RowScope.() -> Unit,
) {
    val q = WorkspaceHome.normalizedQuery(state.query)
    val all = allRows(hub)
    val shown = if (q.isEmpty()) all.take(CONTINUE_LIMIT) else all.filter { WorkspaceHome.matches(it, q) }.take(SEARCH_LIMIT)
    val multi = hub.links.size > 1

    Scaffold(modifier = modifier, containerColor = DK.canvas, topBar = { HomeTopBar("工作区", actions = topActions) }) { padding ->
        Refreshable(hub, Modifier.fillMaxSize().padding(padding)) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 24.dp)) {
                item(key = "search") {
                    SearchField(
                        state.query, { state.query = it }, "找工作空间、项目或会话",
                        Modifier.fillMaxWidth().padding(horizontal = DK.gutter).padding(top = 2.dp, bottom = 6.dp),
                    )
                }
                for (link in hub.links) {
                    item(key = "notice|${link.id}") { LinkNotice(hub, link) }
                }
                if (shown.isNotEmpty()) {
                    item(key = "continue-head") {
                        SectionHeader(if (q.isEmpty()) "继续" else "会话") {
                            if (q.isEmpty()) {
                                TextButton(onClick = { actions.onPush(WorkspaceRoute.History()) }) { Text("全部历史", style = IosText.subheadline) }
                            }
                        }
                    }
                    grouped(shown, key = { "s|${it.id}" }) { row ->
                        SessionRowView(
                            row, computer = if (multi) hub.name(row.computerId) else null,
                            busy = state.resuming == row.id, enabled = state.resuming == null,
                            actions = actions,
                        )
                    }
                }
                for (link in hub.links) workspaceList(hub, link, q, sort, onSort, multi, actions)
                if (q.isNotEmpty()) for (link in hub.links) projectHits(link, q, actions)
            }
            HomeEmptyState(hub, q)
        }
    }
}

@Composable
private fun LinkNotice(hub: ConnectionHub, link: ComputerLink) {
    val issue = link.issue
    val error = link.workspaces?.error
    Box(Modifier.padding(horizontal = DK.gutter + 4.dp)) {
        when {
            issue != null -> LinkIssueRow(hub.name(link.id), issue.message, Modifier.padding(vertical = 4.dp), issue.icon)
            error != null -> Notice(error, Icons.Filled.Warning, DK.colors.red)
            link.status.isOnline && !link.canWrite ->
                Notice("只读模式：电脑端未允许远程写入，无法新建或续接会话", Icons.Filled.Lock, DK.colors.secondary)
        }
    }
}

@Composable
private fun Notice(text: String, icon: ImageVector, color: Color) {
    Row(Modifier.padding(vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(16.dp))
        Text(text, color = color, style = IosText.footnote)
    }
}

private fun LazyListScope.workspaceList(
    hub: ConnectionHub,
    link: ComputerLink,
    q: String,
    sort: WorkspaceSort,
    onSort: (WorkspaceSort) -> Unit,
    multi: Boolean,
    actions: WorkspaceActions,
) {
    val live = sessions(link)
    val visible = visibleWorkspaces(link)
    val used = WorkspaceHome.lastUsed(visible, rows(link), link.workspaces?.history.orEmpty())
    val list = WorkspaceHome.ordered(visible, used, sort).filter { WorkspaceHome.matches(it, q) }
    if (list.isEmpty()) return
    item(key = "ws-head|${link.id}") {
        SectionHeader(if (multi) hub.name(link.id) else "工作空间", count = list.size) {
            if (q.isEmpty()) SortMenu(sort, onSort)
        }
    }
    grouped(list, key = { "ws|${link.id}|${it.id}" }) { workspace ->
        WorkspaceRowView(
            workspace, used[workspace.id], workspacePhases(workspace, live),
            target = LaunchTarget(link.id, workspace), canWrite = link.canWrite, actions = actions,
            onClick = { actions.onPush(WorkspaceRoute.Detail(link.id, workspace.id)) },
        )
    }
    val hidden = link.workspaces?.workspaces.orEmpty().size - visible.size
    if (q.isEmpty() && hidden > 0) {
        item(key = "ws-foot|${link.id}") { Footer("另有 $hidden 个空工作空间未显示；在电脑端添加项目后出现在这里。") }
    }
}

/** 筛选时把命中的项目单独列出来，点了直接开启动 sheet（不用先进工作空间）。 */
private fun LazyListScope.projectHits(link: ComputerLink, q: String, actions: WorkspaceActions) {
    val live = sessions(link)
    val hits = visibleWorkspaces(link).flatMap { ws -> ws.projects.filter { WorkspaceHome.matches(it, q) }.map { ws to it } }
    if (hits.isEmpty()) return
    item(key = "hits-head|${link.id}") { SectionHeader("项目") }
    grouped(hits, key = { "hit|${link.id}|${it.first.id}|${it.second.id}" }) { (workspace, project) ->
        LaunchRow(LaunchTarget(link.id, workspace, project), link.canWrite, actions) {
            ProjectRow(project, live[normalizeProjectPath(project.path)].orEmpty(), subtitle = workspace.displayName)
        }
    }
}

@Composable
private fun SortMenu(sort: WorkspaceSort, onSort: (WorkspaceSort) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.clip(RoundedCornerShape(8.dp)).clickable(onClickLabel = "排序") { open = true }.padding(horizontal = 8.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(sort.label, color = MaterialTheme.colorScheme.primary, style = IosText.subheadline)
            Icon(Icons.Filled.ArrowDropDown, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(18.dp))
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            for (option in WorkspaceSort.entries) {
                DropdownMenuItem(
                    text = { Text(option.label, fontWeight = if (option == sort) FontWeight.SemiBold else null) },
                    onClick = {
                        open = false
                        onSort(option)
                    },
                )
            }
        }
    }
}

@Composable
private fun HomeEmptyState(hub: ConnectionHub, q: String) {
    val models = hub.links.mapNotNull { it.workspaces }
    when {
        models.isEmpty() || models.none { it.loaded } -> when {
            hub.links.any { it.status == ComputerLink.Status.Connecting || it.status.isOnline } ->
                Box(Modifier.fillMaxSize(), Alignment.Center) { CircularProgressIndicator() }
            hub.links.isEmpty() ->
                UnavailableView("还没有电脑", Icons.Filled.Computer, description = "点右上角电脑按钮配对后，这里会列出电脑上的工作空间")
        }
        models.all { it.workspaces.isEmpty() && it.error == null } ->
            UnavailableView("桌面端还没有工作空间", Icons.Filled.Folder, description = "在电脑端 CC-Panes 新建工作空间并添加项目")
        q.isNotEmpty() && nothingMatches(hub, q) ->
            UnavailableView("没有找到「$q」", Icons.Filled.SearchOff, description = "换个关键词试试")
    }
}

private fun nothingMatches(hub: ConnectionHub, q: String): Boolean =
    allRows(hub).none { WorkspaceHome.matches(it, q) } &&
        hub.links.none { link -> visibleWorkspaces(link).any { WorkspaceHome.matches(it, q) } }

// endregion

// region Workspace detail

@Composable
private fun DetailPage(
    hub: ConnectionHub,
    link: ComputerLink,
    workspace: Workspace,
    state: WorkspaceTabState,
    actions: WorkspaceActions,
    onBack: () -> Unit,
    modifier: Modifier,
) {
    val live = sessions(link)
    val target = LaunchTarget(link.id, workspace)
    val mine = rows(link).filter { WorkspaceHome.belongs(it, workspace) }
    Scaffold(modifier = modifier, containerColor = DK.canvas, topBar = { PageTopBar(workspace.displayName, onBack = onBack) }) { padding ->
        Refreshable(hub, Modifier.fillMaxSize().padding(padding)) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(top = 8.dp, bottom = 24.dp)) {
                item(key = "new") {
                    Column(Modifier.padding(horizontal = DK.gutter)) {
                        NewSessionButton(target, link.canWrite, actions)
                        workspace.trimmedPath?.let {
                            Text(
                                abbreviatePath(it), color = DK.colors.secondary, style = IosText.footnote, maxLines = 1,
                                overflow = TextOverflow.MiddleEllipsis, modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                            )
                        }
                    }
                }
                if (mine.isNotEmpty()) {
                    item(key = "mine-head") { SectionHeader("这里的会话") }
                    grouped(mine.take(CONTINUE_LIMIT), key = { "s|${it.id}" }) { row ->
                        SessionRowView(
                            row, showPlace = false, busy = state.resuming == row.id, enabled = state.resuming == null,
                            actions = actions,
                        )
                    }
                    if (mine.size > CONTINUE_LIMIT) {
                        item(key = "mine-all") {
                            Box(Modifier.fillMaxWidth(), Alignment.Center) {
                                TextButton(onClick = { actions.onPush(WorkspaceRoute.History(link.id, workspace.id)) }) {
                                    Text("这个工作空间的全部历史（${mine.size}）", style = IosText.subheadline)
                                }
                            }
                        }
                    }
                }
                if (workspace.projects.isNotEmpty()) {
                    item(key = "proj-head") { SectionHeader("项目", count = workspace.projects.size) }
                    grouped(workspace.projects, key = { "p|${it.id}" }) { project ->
                        LaunchRow(LaunchTarget(link.id, workspace, project), link.canWrite, actions) {
                            ProjectRow(project, live[normalizeProjectPath(project.path)].orEmpty())
                        }
                    }
                    item(key = "proj-foot") { Footer("点项目看启动选项；点右侧加号直接新开。") }
                }
            }
        }
    }
}

/** 主按钮「在这个工作空间新开会话」：点按开启动 sheet，长按快速启动菜单。 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun NewSessionButton(target: LaunchTarget, canWrite: Boolean, actions: WorkspaceActions) {
    var menu by remember { mutableStateOf(false) }
    val enabled = canWrite && target.request != null
    val primary = MaterialTheme.colorScheme.primary
    Box {
        Row(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(12.dp))
                .background(if (enabled) primary else DK.colors.secondary.copy(alpha = 0.25f))
                .combinedClickable(
                    enabled = enabled, onClick = { actions.onLaunch(target) }, onLongClick = { menu = true },
                    onLongClickLabel = "快速启动",
                )
                .heightIn(min = 50.dp)
                .padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically,
        ) {
            val content = MaterialTheme.colorScheme.onPrimary
            Icon(Icons.Filled.Add, contentDescription = null, tint = content, modifier = Modifier.size(20.dp))
            Spacer(Modifier.size(6.dp))
            Text("在这个工作空间新开会话", color = content, style = IosText.body.copy(fontWeight = FontWeight.SemiBold))
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) { QuickItems(target, canWrite, { menu = false }, actions) }
    }
}

// endregion

// region History

/** 「全部历史」：按天分组，可按工作空间筛选、可搜标题 / 进展 / 首条输入。 */
@Composable
private fun HistoryPage(
    hub: ConnectionHub,
    route: WorkspaceRoute.History,
    state: WorkspaceTabState,
    actions: WorkspaceActions,
    onBack: () -> Unit,
    modifier: Modifier,
) {
    data class Scope(val computerId: String, val workspace: Workspace) {
        val id: String get() = computerId + "|" + workspace.id
    }
    val scopes = hub.links.filter { route.computerId == null || it.id == route.computerId }
        .flatMap { link -> visibleWorkspaces(link).map { Scope(link.id, it) } }
    var query by remember(route) { mutableStateOf("") }
    var scopeId by remember(route) {
        mutableStateOf(scopes.firstOrNull { it.workspace.id == route.workspaceId && (route.computerId == null || it.computerId == route.computerId) }?.id)
    }
    var menu by remember { mutableStateOf(false) }
    val scope = scopes.firstOrNull { it.id == scopeId }
    val q = WorkspaceHome.normalizedQuery(query)
    val shown = allRows(hub).filter { row ->
        WorkspaceHome.matches(row, q) && (scope == null || (scope.computerId == row.computerId && WorkspaceHome.belongs(row, scope.workspace)))
    }
    val groups = WorkspaceHome.dayGroups(shown)

    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = {
            PageTopBar("全部历史", onBack = onBack) {
                Box {
                    TextButton(onClick = { menu = true }) {
                        Icon(Icons.Filled.FilterList, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.size(4.dp))
                        Text(scope?.workspace?.displayName ?: "全部", maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                        DropdownMenuItem(text = { Text("全部工作空间") }, onClick = { scopeId = null; menu = false })
                        for (s in scopes) {
                            DropdownMenuItem(
                                text = { Text(s.workspace.displayName, fontWeight = if (s.id == scopeId) FontWeight.SemiBold else null) },
                                onClick = { scopeId = s.id; menu = false },
                            )
                        }
                    }
                }
            }
        },
    ) { padding ->
        Box(Modifier.fillMaxSize().padding(padding)) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 24.dp)) {
                item(key = "search") {
                    SearchField(
                        query, { query = it }, "搜标题、进展或第一句话",
                        Modifier.fillMaxWidth().padding(horizontal = DK.gutter).padding(top = 2.dp, bottom = 6.dp),
                    )
                }
                for (group in groups) {
                    item(key = "day|${group.label}") { SectionHeader(group.label, small = true) }
                    grouped(group.rows, key = { "h|${it.id}" }) { row ->
                        SessionRowView(
                            row, showPlace = scope == null, busy = state.resuming == row.id, enabled = state.resuming == null,
                            actions = actions,
                        )
                    }
                }
            }
            if (shown.isEmpty()) {
                if (q.isEmpty()) {
                    UnavailableView("这里还没有会话记录", Icons.Filled.Schedule)
                } else {
                    UnavailableView("没有找到「$query」", Icons.Filled.SearchOff, description = "换个关键词试试")
                }
            }
        }
    }
}

// endregion

// region Building blocks

/** 分组卡片里第几行的形状（首行上圆角、末行下圆角）。 */
private fun rowShape(first: Boolean, last: Boolean): Shape {
    val r = DK.cardRadius
    return RoundedCornerShape(
        topStart = if (first) r else 0.dp, topEnd = if (first) r else 0.dp,
        bottomStart = if (last) r else 0.dp, bottomEnd = if (last) r else 0.dp,
    )
}

/** 一组行画成一张圆角卡（iOS insetGrouped）：行间细分隔线，左侧缩进到文字起点。 */
private fun <T> LazyListScope.grouped(
    items: List<T>,
    key: (T) -> String,
    dividerInset: Dp = 16.dp,
    content: @Composable (T) -> Unit,
) {
    items.forEachIndexed { index, item ->
        item(key = key(item)) {
            Column(
                Modifier
                    .padding(horizontal = DK.gutter)
                    .clip(rowShape(first = index == 0, last = index == items.lastIndex))
                    .background(DK.card),
            ) {
                if (index > 0) {
                    HorizontalDivider(Modifier.padding(start = dividerInset), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                }
                content(item)
            }
        }
    }
}

/** 分节标题：和「继续 / 工作空间」同级的粗体标题 + 可选个数 + 右侧附件。 */
@Composable
private fun SectionHeader(
    title: String,
    count: Int? = null,
    small: Boolean = false,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    Row(
        Modifier
            .fillMaxWidth()
            .padding(start = DK.gutter + 4.dp, end = DK.gutter - 4.dp, top = if (small) 14.dp else 18.dp, bottom = 4.dp)
            .heightIn(min = 32.dp)
            .semantics(mergeDescendants = true) { heading() },
        horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                title, style = if (small) IosText.subheadline.copy(fontWeight = FontWeight.SemiBold) else IosText.headline,
                color = if (small) DK.colors.secondary else MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            count?.let { Text("$it", color = DK.colors.secondary, style = IosText.headline.copy(fontWeight = FontWeight.Normal, fontFeatureSettings = "tnum")) }
        }
        trailing()
    }
}

@Composable
private fun Footer(text: String) {
    Text(
        text, color = DK.colors.secondary, style = IosText.footnote,
        modifier = Modifier.fillMaxWidth().padding(horizontal = DK.gutter + 16.dp).padding(top = 6.dp),
    )
}

/** 一条会话：状态点 + 标题 + 状态词；第二行你最后说的话（没有就是最近进展）；第三行位置 · CLI · 时间。还在跑的长按出菜单（定时任务）。 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SessionRowView(
    row: SessionRow,
    showPlace: Boolean = true,
    computer: String? = null,
    busy: Boolean = false,
    enabled: Boolean = true,
    actions: WorkspaceActions,
) {
    val phase = row.phase
    val schedules = actions.schedulesOf(row)
    var menu by remember { mutableStateOf(false) }
    if (schedules != null) {
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            TabScheduleMenuItem {
                menu = false
                actions.onSchedules(row)
            }
        }
    }
    Column(
        Modifier
            .fillMaxWidth()
            .combinedClickable(
                enabled = enabled, onClick = { actions.onOpen(row) },
                onLongClick = if (schedules != null) ({ menu = true }) else null,
                onLongClickLabel = if (schedules != null) "更多操作" else null,
            )
            .alpha(if (enabled || busy) 1f else 0.6f)
            .padding(horizontal = 16.dp, vertical = 10.dp)
            .semantics(mergeDescendants = true) {},
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            PhaseDot(phase ?: SessionPhase.Exited, size = 8.dp)
            Text(
                row.title, style = IosText.body.copy(fontWeight = FontWeight.SemiBold), maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (!schedules.isNullOrEmpty()) TabScheduleMark()
            if (busy) {
                CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
            } else {
                Text(WorkspaceHome.statusText(row), color = phase?.color ?: DK.colors.secondary, style = IosText.footnote)
            }
        }
        if (row.subtitle.isNotEmpty()) {
            Text(
                row.subtitle, color = DK.colors.secondary, style = IosText.footnote, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 16.dp),
            )
        }
        val meta = listOfNotNull(computer, WorkspaceHome.meta(row, showPlace)).filter { it.isNotEmpty() }.joinToString(" · ")
        Text(
            meta, color = DK.colors.secondary, style = IosText.caption, maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(start = 16.dp),
        )
    }
}

/** 工作空间行：首字母方块 + 名称 / 项目数 · 最近使用 + 活会话数。点按进入，长按快速启动。 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun WorkspaceRowView(
    workspace: Workspace,
    lastUsed: Long?,
    phases: List<SessionPhase>,
    target: LaunchTarget,
    canWrite: Boolean,
    actions: WorkspaceActions,
    onClick: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier
                .fillMaxWidth()
                .combinedClickable(onClick = onClick, onLongClick = { menu = true }, onLongClickLabel = "快速启动")
                .heightIn(min = 60.dp)
                .padding(start = 16.dp, end = 10.dp, top = 8.dp, bottom = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            ProjectMonogram(workspace.displayName, size = 36.dp)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        workspace.displayName, style = IosText.body.copy(fontWeight = FontWeight.SemiBold), maxLines = 1,
                        overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                        color = if (workspace.isHidden) DK.colors.secondary else MaterialTheme.colorScheme.onSurface,
                    )
                    if (workspace.isPinned) {
                        Icon(Icons.Filled.PushPin, contentDescription = "已置顶", tint = DK.colors.orange, modifier = Modifier.size(12.dp))
                    }
                }
                val used = lastUsed?.let { shortRelative(dateFromMillis(it)) } ?: "还没用过"
                Text("${workspace.projects.size} 个项目 · $used", color = DK.colors.secondary, style = IosText.footnote, maxLines = 1)
            }
            phases.maxOrNull()?.let { top ->
                Text(WorkspaceHome.liveSummary(phases), color = top.color, style = IosText.footnote.copy(fontFeatureSettings = "tnum"))
            }
            Icon(Icons.Filled.ChevronRight, contentDescription = null, tint = tertiaryText, modifier = Modifier.size(18.dp))
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) { QuickItems(target, canWrite, { menu = false }, actions) }
    }
}

/** 可点（打开启动 sheet）/ 可长按（快速启动菜单）的项目行，行尾带「+」快速启动。 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun LaunchRow(
    target: LaunchTarget,
    canWrite: Boolean,
    actions: WorkspaceActions,
    content: @Composable RowScope.() -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val quickEnabled = canWrite && target.request != null
    Row(
        Modifier
            .fillMaxWidth()
            .combinedClickable(onClick = { actions.onLaunch(target) }, onLongClick = { menu = true }, onLongClickLabel = "快速启动")
            .heightIn(min = 56.dp)
            .padding(start = 16.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        content()
        Box {
            Box(
                Modifier
                    .size(44.dp)
                    .clip(CircleShape)
                    .clickable(enabled = quickEnabled) { menu = true }
                    .semantics { contentDescription = "快速启动 ${target.title}" },
                Alignment.Center,
            ) {
                Icon(
                    Icons.Filled.AddCircle, contentDescription = null, modifier = Modifier.size(26.dp),
                    tint = if (quickEnabled) MaterialTheme.colorScheme.primary else DK.colors.secondary.copy(alpha = 0.4f),
                )
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) { QuickItems(target, canWrite, { menu = false }, actions) }
        }
    }
}

@Composable
private fun QuickItems(target: LaunchTarget, canWrite: Boolean, dismiss: () -> Unit, actions: WorkspaceActions) {
    Text(
        "在 ${target.title} 启动", color = DK.colors.secondary, style = IosText.footnote,
        modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
    )
    for (tool in CliTool.entries) {
        DropdownMenuItem(
            text = { Text(tool.label) },
            leadingIcon = { CLIGlyph(tool.rawValue.takeIf { tool != CliTool.None }, size = 24.dp) },
            enabled = canWrite && target.request != null,
            onClick = {
                dismiss()
                actions.onQuick(target, tool)
            },
        )
    }
    HorizontalDivider()
    DropdownMenuItem(
        text = { Text("更多选项…") },
        onClick = {
            dismiss()
            actions.onLaunch(target)
        },
    )
}

/** 项目行：首字母方块 + 名称 / 路径（筛选结果里换成工作空间名）+ 活会话状态。 */
@Composable
private fun RowScope.ProjectRow(project: WorkspaceProject, live: List<MirrorCard>, subtitle: String? = null) {
    ProjectMonogram(project.displayName)
    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(project.displayName, style = IosText.body.copy(fontWeight = FontWeight.Medium), maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(
            subtitle ?: abbreviatePath(project.path), color = DK.colors.secondary, style = IosText.caption,
            maxLines = 1, overflow = TextOverflow.MiddleEllipsis,
        )
    }
    live.maxOfOrNull { it.phase }?.let { top ->
        Row(
            Modifier.semantics(mergeDescendants = true) { contentDescription = "${live.size} 个会话，${top.label}" },
            horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            PhaseDot(top, size = 7.dp)
            Text(
                if (live.size > 1) "${live.size}" else top.label, color = top.color,
                style = IosText.caption.copy(fontWeight = FontWeight.SemiBold, fontFeatureSettings = "tnum"),
            )
        }
    }
}

// endregion
