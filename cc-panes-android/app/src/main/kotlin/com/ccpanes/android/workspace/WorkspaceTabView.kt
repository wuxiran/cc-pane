package com.ccpanes.android.workspace

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AddCircle
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.VisibilityOff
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.ComputerLink
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.HomeDestination
import com.ccpanes.android.HomeRouter
import com.ccpanes.android.HomeStatus
import com.ccpanes.android.HomeTab
import com.ccpanes.android.TerminalRoute
import com.ccpanes.android.home.HomeTopBar
import com.ccpanes.android.home.issue
import com.ccpanes.android.launch.LaunchSheet
import com.ccpanes.android.launch.ProjectMonogram
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.LinkIssueRow
import com.ccpanes.android.mirror.LinkStatusDot
import com.ccpanes.android.mirror.UnavailableView
import com.ccpanes.android.mirror.chatRoute
import com.ccpanes.android.mirror.cliDisplayName
import com.ccpanes.android.mirror.terminalRoute
import com.ccpanes.android.mirror.tertiaryText
import com.ccpanes.android.settings.dot
import com.ccpanes.core.APIError
import com.ccpanes.core.CliTool
import com.ccpanes.core.LaunchTarget
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.RecentProject
import com.ccpanes.core.SessionPhase
import com.ccpanes.core.Workspace
import com.ccpanes.core.WorkspaceProject
import com.ccpanes.core.abbreviatePath
import com.ccpanes.core.design.CLIGlyph
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.PhaseCapsule
import com.ccpanes.core.design.PhaseDot
import com.ccpanes.core.design.SectionLabel
import com.ccpanes.core.design.color
import com.ccpanes.core.design.pressableCard
import com.ccpanes.core.normalizeProjectPath
import com.ccpanes.core.shortRelative
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.launch

/** 「工作区」tab 跨 tab 切换要保留的界面状态（展开的工作空间）。 */
class WorkspaceTabState {
    var expanded by mutableStateOf<Set<String>>(emptySet())
    var seeded by mutableStateOf<Set<String>>(emptySet())
    var launching by mutableStateOf<LaunchTarget?>(null)
}

private fun key(computerId: String, workspaceId: String) = "$computerId|$workspaceId"

/** 规范化项目路径 → 该项目在这台电脑上的活会话卡（电脑布局 + 手机远程 + 孤儿）。 */
private fun sessions(link: ComputerLink): Map<String, List<MirrorCard>> {
    val map = LinkedHashMap<String, MutableList<MirrorCard>>()
    for (group in link.mirror?.state?.groups.orEmpty()) {
        for (card in group.cards) {
            val path = card.projectPath?.takeIf { it.isNotEmpty() } ?: continue
            map.getOrPut(normalizeProjectPath(path)) { mutableListOf() } += card
        }
    }
    return map
}

/**
 * 「工作区」tab：按电脑分组（多台时）→ 最近启动（横滑卡）+ 可折叠的工作空间分组 → 项目行。
 * 工作空间首行「在工作空间启动」/ 长按工作空间头 = 在工作空间上启动（工作空间路径作 cwd，与电脑端一致）；
 * 点项目 → 启动 sheet（落点默认该项目，可改回工作空间）；行尾「+」/ 长按 = 一键启动，启动在项目所在的电脑上。
 *
 * @param onOpenTerminal 启动 / 打开会话后进终端页。
 * @param launchSheetProject 调试 `launchSheet <项目名>`：数据到达后打开该项目的启动 sheet（只打开不启动）。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WorkspaceTabView(
    hub: ConnectionHub,
    router: HomeRouter,
    state: WorkspaceTabState,
    onOpenTerminal: (TerminalRoute) -> Unit,
    modifier: Modifier = Modifier,
    launchSheetProject: String? = null,
    actions: @Composable RowScope.() -> Unit = {},
) {
    val scope = rememberCoroutineScope()
    var quickError by remember { mutableStateOf<String?>(null) }
    var refreshing by remember { mutableStateOf(false) }
    val links = hub.links
    val multi = links.size > 1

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

    // 每台电脑首次拿到数据：置顶 / 有活会话 / 最近启动过的工作空间默认展开；都没有则展开前两个。
    val loadedCounts = links.map { it.workspaces?.workspaces?.size ?: 0 }
    LaunchedEffect(loadedCounts) {
        for (link in links) {
            if (link.id in state.seeded) continue
            val model = link.workspaces ?: continue
            val list = model.workspaces
            if (list.isEmpty()) continue
            state.seeded += link.id
            val recentIds = model.recentProjects(limit = 4).map { it.workspace.id }.toSet()
            val live = sessions(link)
            var open = list.filter { ws ->
                ws.isPinned || ws.id in recentIds || ws.projects.any { normalizeProjectPath(it.path) in live }
            }.map { it.id }.toSet()
            if (open.isEmpty()) open = list.filter { it.projects.isNotEmpty() }.take(2).map { it.id }.toSet()
            state.expanded += open.map { key(link.id, it) }
            if (state.launching == null && launchSheetProject != null) {
                val ws = list.firstOrNull { w -> w.projects.any { it.displayName == launchSheetProject } }
                val project = ws?.projects?.firstOrNull { it.displayName == launchSheetProject }
                if (ws != null && project != null) state.launching = LaunchTarget(link.id, ws, project)
            }
        }
    }

    // 统一搜索点了一个项目：展开它所在的工作空间并打开启动 sheet
    val pending = router.pending
    LaunchedEffect(pending, loadedCounts) {
        val destination = pending as? HomeDestination.Project ?: return@LaunchedEffect
        val ws = hub.link(destination.computerId)?.workspaces?.workspaces?.firstOrNull { it.id == destination.workspaceId }
        val project = ws?.projects?.firstOrNull { it.id == destination.projectId } ?: return@LaunchedEffect
        if (router.take(HomeTab.Workspace) == null) return@LaunchedEffect
        state.expanded += key(destination.computerId, ws.id)
        state.launching = LaunchTarget(destination.computerId, ws, project)
    }

    Scaffold(modifier = modifier, containerColor = DK.canvas, topBar = { HomeTopBar("工作区", actions = actions) }) { padding ->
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
            modifier = Modifier.fillMaxSize().padding(padding),
        ) {
            LazyColumn(
                Modifier.fillMaxSize(), contentPadding = PaddingValues(top = 4.dp, bottom = 24.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                for (link in links) {
                    computerBlock(
                        hub, link, multi, state,
                        onLaunch = { state.launching = it },
                        onQuick = ::quickLaunch,
                    )
                }
            }
            EmptyState(hub)
        }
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
                    // 桌面布局里的 Agent 对话：去「对话」打开同一个 chatId
                    val chat = card.chatRoute(link.id)
                    if (chat != null) router.open(HomeDestination.Chat(chat)) else onOpenTerminal(card.terminalRoute(link.id))
                },
            )
        }
    }

    quickError?.let { message ->
        AlertDialog(
            onDismissRequest = { quickError = null },
            title = { Text("启动失败") },
            text = { Text(message) },
            confirmButton = { TextButton(onClick = { quickError = null }) { Text("好") } },
        )
    }
}

@Composable
private fun EmptyState(hub: ConnectionHub) {
    val models = hub.links.mapNotNull { it.workspaces }
    if (models.isEmpty() || models.none { it.loaded }) {
        if (hub.links.any { it.status == ComputerLink.Status.Connecting || it.status.isOnline }) {
            Box(Modifier.fillMaxSize(), Alignment.Center) { CircularProgressIndicator() }
        } else if (hub.links.isEmpty()) {
            UnavailableView("还没有电脑", Icons.Filled.Computer, description = "点右上角电脑按钮配对后，这里会列出电脑上的工作空间")
        }
    } else if (models.all { it.workspaces.isEmpty() && it.error == null }) {
        UnavailableView("桌面端还没有工作空间", Icons.Filled.Folder, description = "在电脑端 CC-Panes 新建工作空间并添加项目")
    }
}

private val rowModifier = Modifier.padding(horizontal = DK.gutter)

/** 分组卡片里第几行的形状（首行上圆角、末行下圆角）。 */
private fun rowShape(first: Boolean, last: Boolean): Shape {
    val r = DK.cardRadius
    return RoundedCornerShape(
        topStart = if (first) r else 0.dp, topEnd = if (first) r else 0.dp,
        bottomStart = if (last) r else 0.dp, bottomEnd = if (last) r else 0.dp,
    )
}

private fun LazyListScope.computerBlock(
    hub: ConnectionHub,
    link: ComputerLink,
    multi: Boolean,
    state: WorkspaceTabState,
    onLaunch: (LaunchTarget) -> Unit,
    onQuick: (LaunchTarget, CliTool) -> Unit,
) {
    val live = sessions(link)
    val all = link.workspaces?.workspaces.orEmpty()
    val workspaces = all.filter { it.projects.isNotEmpty() || it.trimmedPath != null }
    val name = hub.name(link.id)
    val issue = link.issue
    val readOnly = link.status.isOnline && !link.canWrite

    item(key = "head|${link.id}") {
        Column(rowModifier.fillMaxWidth().padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (multi) {
                ComputerHeader(
                    name, link, projects = workspaces.sumOf { it.projects.size }, live = link.mirror?.state?.sessionCount ?: 0,
                )
            }
            val error = link.workspaces?.error
            when {
                issue != null -> LinkIssueRow(name, issue.message, Modifier.padding(horizontal = 4.dp), issue.icon)
                !multi && error != null -> Notice(error, Icons.Filled.Warning, DK.colors.red)
                readOnly -> Notice(
                    if (multi) "只读：电脑端未允许远程写入，无法新建会话" else "只读模式：电脑端未允许远程写入，无法新建会话",
                    Icons.Filled.Lock, DK.colors.secondary,
                )
            }
        }
    }

    val recents = link.workspaces?.recentProjects().orEmpty()
    if (recents.isNotEmpty()) {
        item(key = "recent|${link.id}") {
            Column(Modifier.fillMaxWidth().padding(top = 10.dp)) {
                SectionLabel("最近启动", Modifier.padding(horizontal = DK.gutter + 4.dp).padding(bottom = 7.dp), icon = Icons.Filled.History)
                RecentStrip(recents, live) { onLaunch(LaunchTarget(link.id, it.workspace, it.project)) }
            }
        }
    }

    for (workspace in workspaces) {
        val id = key(link.id, workspace.id)
        val isOpen = id in state.expanded
        val target = LaunchTarget(link.id, workspace)
        item(key = "ws|$id") {
            Box(rowModifier.padding(top = 14.dp)) {
                WorkspaceHeader(
                    workspace, isOpen,
                    liveCount = workspace.projects.sumOf { live[normalizeProjectPath(it.path)]?.size ?: 0 },
                    onToggle = { state.expanded = if (isOpen) state.expanded - id else state.expanded + id },
                    menu = { dismiss -> QuickItems(target, link.canWrite, dismiss, onQuick, onLaunch) },
                )
            }
        }
        if (isOpen) {
            val last = workspace.projects.isEmpty()
            item(key = "wsrow|$id") {
                LaunchRow(
                    rowModifier.padding(top = 7.dp), rowShape(first = true, last = last), target, link.canWrite, onLaunch, onQuick,
                    enabled = target.request != null,
                ) {
                    Icon(Icons.Filled.Layers, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(22.dp))
                    Text("在工作空间启动", style = IosText.subheadline.copy(fontWeight = FontWeight.Medium), modifier = Modifier.weight(1f))
                }
            }
            workspace.projects.forEachIndexed { index, project ->
                item(key = "proj|$id|${project.id}") {
                    val projectTarget = LaunchTarget(link.id, workspace, project)
                    Column(rowModifier) {
                        HorizontalDivider(
                            Modifier.background(DK.card).padding(start = 62.dp), thickness = 0.5.dp,
                            color = MaterialTheme.colorScheme.outlineVariant,
                        )
                        LaunchRow(
                            Modifier, rowShape(first = false, last = index == workspace.projects.lastIndex),
                            projectTarget, link.canWrite, onLaunch, onQuick,
                        ) { ProjectRow(project, live[normalizeProjectPath(project.path)].orEmpty()) }
                    }
                }
            }
        }
    }

    val emptyCount = all.size - workspaces.size
    if (emptyCount > 0) {
        item(key = "empty|${link.id}") {
            Text(
                "另有 $emptyCount 个空工作空间未显示；在电脑端添加项目后出现在这里。",
                color = DK.colors.secondary, style = IosText.footnote,
                modifier = rowModifier.fillMaxWidth().padding(horizontal = 16.dp).padding(top = 12.dp),
            )
        }
    }
}

@Composable
private fun Notice(text: String, icon: androidx.compose.ui.graphics.vector.ImageVector, color: androidx.compose.ui.graphics.Color) {
    Row(Modifier.padding(horizontal = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(16.dp))
        Text(text, color = color, style = IosText.footnote)
    }
}

/** 可点（打开启动 sheet）/ 可长按（快速启动菜单）的一行，行尾带「+」快速启动。 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun LaunchRow(
    modifier: Modifier,
    shape: Shape,
    target: LaunchTarget,
    canWrite: Boolean,
    onLaunch: (LaunchTarget) -> Unit,
    onQuick: (LaunchTarget, CliTool) -> Unit,
    enabled: Boolean = true,
    content: @Composable RowScope.() -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val quickEnabled = canWrite && target.request != null
    Row(
        modifier
            .fillMaxWidth()
            .clip(shape)
            .background(DK.card)
            .combinedClickable(enabled = enabled, onClick = { onLaunch(target) }, onLongClick = { menu = true }, onLongClickLabel = "快速启动")
            .alpha(if (enabled) 1f else 0.45f)
            .heightIn(min = 52.dp)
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
                    .combinedClickable(enabled = quickEnabled, onClick = { menu = true })
                    .semantics { contentDescription = "快速启动 ${target.title}" },
                Alignment.Center,
            ) {
                Icon(
                    Icons.Filled.AddCircle, contentDescription = null, modifier = Modifier.size(26.dp),
                    tint = if (quickEnabled) MaterialTheme.colorScheme.primary else DK.colors.secondary.copy(alpha = 0.4f),
                )
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                QuickItems(target, canWrite, { menu = false }, onQuick, onLaunch)
            }
        }
    }
}

@Composable
private fun QuickItems(
    target: LaunchTarget,
    canWrite: Boolean,
    dismiss: () -> Unit,
    onQuick: (LaunchTarget, CliTool) -> Unit,
    onLaunch: (LaunchTarget) -> Unit,
) {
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
                onQuick(target, tool)
            },
        )
    }
    HorizontalDivider()
    DropdownMenuItem(
        text = { Text("更多选项…") },
        onClick = {
            dismiss()
            onLaunch(target)
        },
    )
}

/** 多电脑时的电脑分组头：状态点 + 名称 + 线路 + 项目 / 会话数。 */
@Composable
private fun ComputerHeader(name: String, link: ComputerLink, projects: Int, live: Int) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp).semantics(mergeDescendants = true) { heading() },
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        LinkStatusDot(link.status.dot())
        Icon(Icons.Filled.Computer, contentDescription = null, modifier = Modifier.size(16.dp))
        Text(
            name, style = IosText.subheadline.copy(fontWeight = FontWeight.SemiBold), maxLines = 1,
            overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
        )
        if (link.status.isOnline) {
            HomeStatus.routeLabel(link.via)?.let { Text(it, color = tertiaryText, style = IosText.caption) }
        }
        Spacer(Modifier.weight(1f))
        if (live > 0) Text("$live 在跑", color = DK.colors.blue, style = IosText.caption.copy(fontFeatureSettings = "tnum"))
        if (projects > 0) Text("$projects 个项目", color = DK.colors.secondary, style = IosText.caption.copy(fontFeatureSettings = "tnum"))
    }
}

/** 工作空间分组头：名称 + 置顶 / 隐藏标记 + 项目数 + 活会话数 + 折叠箭头。点按折叠 / 展开，长按快速启动。 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun WorkspaceHeader(
    workspace: Workspace,
    expanded: Boolean,
    liveCount: Int,
    onToggle: () -> Unit,
    menu: @Composable (dismiss: () -> Unit) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    val rotation by animateFloatAsState(if (expanded) 90f else 0f, label = "ws-chevron")
    Box {
        Row(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(10.dp))
                .combinedClickable(
                    onClick = onToggle, onLongClick = { open = true },
                    onClickLabel = if (expanded) "折叠" else "展开", onLongClickLabel = "快速启动",
                )
                .padding(horizontal = 4.dp, vertical = 6.dp)
                .semantics { heading() },
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                workspace.displayName, style = IosText.headline, maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = if (workspace.isHidden) DK.colors.secondary else MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.weight(1f, fill = false),
            )
            if (workspace.isPinned) Icon(Icons.Filled.PushPin, contentDescription = "已置顶", tint = DK.colors.orange, modifier = Modifier.size(12.dp))
            if (workspace.isHidden) Icon(Icons.Filled.VisibilityOff, contentDescription = "已隐藏", tint = DK.colors.secondary, modifier = Modifier.size(12.dp))
            Spacer(Modifier.weight(1f))
            if (liveCount > 0) {
                Row(
                    Modifier
                        .background(DK.colors.blue.copy(alpha = 0.12f), CircleShape)
                        .padding(horizontal = 7.dp, vertical = 2.dp)
                        .semantics(mergeDescendants = true) { contentDescription = "$liveCount 个会话在跑" },
                    horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
                ) {
                    PhaseDot(SessionPhase.Running, size = 6.dp)
                    Text("$liveCount 在跑", color = DK.colors.blue, style = IosText.caption.copy(fontWeight = FontWeight.SemiBold))
                }
            }
            Text("${workspace.projects.size} 个项目", color = DK.colors.secondary, style = IosText.caption.copy(fontFeatureSettings = "tnum"))
            Icon(Icons.Filled.ChevronRight, contentDescription = null, tint = tertiaryText, modifier = Modifier.size(18.dp).rotate(rotation))
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) { menu { open = false } }
    }
}

/** 项目行：首字母方块 + 名称 / 路径 + 活会话状态。 */
@Composable
private fun RowScope.ProjectRow(project: WorkspaceProject, live: List<MirrorCard>) {
    ProjectMonogram(project.displayName)
    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(project.displayName, style = IosText.body.copy(fontWeight = FontWeight.Medium), maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(
            abbreviatePath(project.path), color = DK.colors.secondary, style = IosText.caption,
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

/** 最近启动：横滑卡（项目 + CLI + 时间），点按打开启动 sheet。 */
@Composable
private fun RecentStrip(items: List<RecentProject>, sessions: Map<String, List<MirrorCard>>, onSelect: (RecentProject) -> Unit) {
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = DK.gutter, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        for (item in items) {
            val live = sessions[normalizeProjectPath(item.project.path)].orEmpty()
            Column(
                Modifier
                    .width(150.dp)
                    .pressableCard { onSelect(item) }
                    .background(DK.card, DK.cardShape)
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    ProjectMonogram(item.project.displayName, size = 28.dp)
                    Spacer(Modifier.weight(1f))
                    live.maxOfOrNull { it.phase }?.let { top ->
                        PhaseCapsule(top, text = if (live.size > 1) "${live.size}" else null)
                    }
                }
                Text(
                    item.project.displayName, style = IosText.subheadline.copy(fontWeight = FontWeight.SemiBold),
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                Text(recentSubtitle(item), color = DK.colors.secondary, style = IosText.caption, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

private fun recentSubtitle(item: RecentProject): String {
    val ago = shortRelative(item.launchedAt).orEmpty()
    val ws = if (item.workspace.displayName == item.project.displayName) "" else item.workspace.displayName
    return listOf(ws, cliDisplayName(item.record.cliTool.orEmpty()), ago).filter { it.isNotEmpty() }.joinToString(" · ")
}
