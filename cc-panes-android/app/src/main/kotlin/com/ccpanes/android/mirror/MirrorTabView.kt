package com.ccpanes.android.mirror

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.DesktopAccessDisabled
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.launch.MacPrivacyHintRow
import com.ccpanes.android.tabschedules.TabScheduleText
import com.ccpanes.android.tabschedules.TabScheduleMenuItem
import com.ccpanes.android.tabschedules.TabSchedulesModel
import com.ccpanes.android.tabschedules.TabSchedulesSheet
import com.ccpanes.android.tabschedules.TabScheduleTarget
import com.ccpanes.core.APIError
import com.ccpanes.core.DeviceInfo
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.MacPrivacyHint
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.MirrorComputer
import com.ccpanes.core.MirrorGroup
import com.ccpanes.core.MirrorHeader
import com.ccpanes.core.MirrorModel
import com.ccpanes.core.MirrorScope
import com.ccpanes.core.ResolvedMirrorScope
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.cardRow
import com.ccpanes.core.mirrorHeader
import com.ccpanes.core.resolveMirrorScope
import java.time.Instant
import kotlin.coroutines.cancellation.CancellationException
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * 「终端」tab 读的一台电脑（iOS `ComputerLink` 里这一页用到的部分；外壳每次重组时从 hub 的 link 映射出来）。
 * 传入**全部**保持连接的电脑（含离线的：要出状态提示行）。
 *
 * @param name `hub.name(link.id)`。
 * @param status 状态点 / 离线文案（`link.status` 的映射）。
 * @param isConnecting 正在连接（空态显示转圈而不是「没有会话」）。
 * @param route 线路文案（`HomeStatus.routeLabel(link.via)`）。
 * @param issue 列表顶部的状态提示行（`link.issue`）；null = 正常。
 * @param mirror 该电脑的镜像模型（未连上为 null）。
 * @param canWrite 可否关闭会话（`link.canWrite`）。
 * @param info `/api/device/info`（macOS 完全磁盘访问提示用）。
 * @param schedules 标签定时任务；电脑端不支持为 null（不出入口）。
 */
data class MirrorTabComputer(
    val id: String,
    val name: String,
    val status: LinkDot?,
    val isOnline: Boolean,
    val isConnecting: Boolean = false,
    val route: String? = null,
    val issue: LinkIssue? = null,
    val mirror: MirrorModel? = null,
    val canWrite: Boolean = false,
    val info: DeviceInfo? = null,
    val schedules: TabSchedulesModel? = null,
)

/** 「终端」tab 的界面状态（范围 + 选择器开关）。外壳想跨 tab 切换保留就自己持有一份传进来。 */
class MirrorTabState(scope: MirrorScope = MirrorScope(), showPicker: Boolean = false) {
    var scope by mutableStateOf(scope)
    var showPicker by mutableStateOf(showPicker)
}

/**
 * 全部电脑的镜像（含 mock 虚拟电脑）；多电脑时组带上电脑名，组 id 带电脑前缀不冲突。
 * 纯映射（读的是模型的快照状态），供 [MirrorTabView] 与外壳共用。
 */
fun mirrorComputers(computers: List<MirrorTabComputer>, extras: List<MirrorComputer> = emptyList()): List<MirrorComputer> {
    val multi = computers.size + extras.size > 1
    val real = computers.map { link ->
        val state = link.mirror?.state
        val groups = state?.groups.orEmpty().map { it.copy(computerId = link.id, computerName = if (multi) link.name else null) }
        MirrorComputer(link.id, link.name, groups, link.isOnline, link.route, state?.savedAt)
    }
    return real + extras.map { extra ->
        extra.copy(groups = extra.groups.map { it.copy(computerId = extra.id, computerName = extra.name) })
    }
}

private const val allPage = "__all__"

/**
 * 「终端」tab：全部在线电脑的布局镜像。标题即范围切换器（点按弹出布局 / 电脑选择器），
 * 内容区左右翻页在当前范围的布局间切换（首页「全部」）；按 pane 顺序排卡，点卡接管终端。
 * 自带顶栏；终端页 / 对话页的导航由外壳在 [onOpen] 里做。
 *
 * @param onOpen 点卡：终端卡 → [MirrorRoute.Terminal]，Agent 对话卡 → [MirrorRoute.Chat]。
 * @param onRefresh 下拉刷新（`hub.refreshAll()`）。
 * @param store 选择器视角、隐私提示「知道了」的持久化。
 * @param extraComputers `mockMirror` 下追加的虚拟电脑（`MirrorFixture.extraComputers()` 映射成 [MirrorComputer]）。
 * @param preferredLayoutName 调试 `mirrorLayout <布局名>`：未主动选择时默认选中该布局。
 * @param pickerQuery / pickerExpanded 调试 `layoutPickerQuery` / `layoutPickerDetent large`。
 * @param actions 顶栏右侧的外壳按钮（各 tab 统一的电脑按钮）。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MirrorTabView(
    computers: List<MirrorTabComputer>,
    onOpen: (MirrorRoute) -> Unit,
    onRefresh: suspend () -> Unit,
    store: KeyValueStore,
    modifier: Modifier = Modifier,
    state: MirrorTabState = remember { MirrorTabState() },
    extraComputers: List<MirrorComputer> = emptyList(),
    preferredLayoutName: String? = null,
    pickerQuery: String = "",
    pickerExpanded: Boolean = false,
    actions: @Composable RowScope.() -> Unit = {},
) {
    val coroutines = rememberCoroutineScope()
    var pendingKill by remember { mutableStateOf<Pair<MirrorCard, String>?>(null) }
    var killError by remember { mutableStateOf<String?>(null) }
    var scheduling by remember { mutableStateOf<Pair<MirrorCard, String>?>(null) }

    val mirrored = mirrorComputers(computers, extraComputers)
    val resolved = resolveMirrorScope(state.scope, mirrored, preferredLayoutName)
    // 范围内的电脑连接（出错提示 / 空态判断用）
    val scopedLinks = computers.filter { resolved.computerId == null || it.id == resolved.computerId }
    val linkOf = { id: String -> computers.firstOrNull { it.id == id } }
    val staleId = resolved.layout?.computerId?.takeIf { it.isNotEmpty() } ?: resolved.computerId
    val stale = staleId?.let(linkOf)?.mirror?.state?.stale == true

    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = {
            CenterAlignedTopAppBar(
                title = { HeaderButton(resolved, mirrorHeader(resolved, mirrored)) { state.showPicker = true } },
                actions = {
                    if (stale) StatusPill("数据陈旧", icon = Icons.Filled.History, color = DK.colors.orange)
                    actions()
                },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = DK.canvas, scrolledContainerColor = DK.canvas),
            )
        },
    ) { padding ->
        Box(Modifier.padding(padding).fillMaxSize()) {
            val ids = resolved.pageIds
            val page: @Composable (String?) -> Unit = { id ->
                MirrorPage(
                    pageId = id, resolved = resolved, scopedLinks = scopedLinks, linkOf = linkOf, store = store,
                    onRefresh = onRefresh, onOpen = onOpen,
                    onSelectLayout = { state.scope = state.scope.paging(it) },
                    onKill = { card, computerId -> pendingKill = card to computerId },
                    onSchedules = { card, computerId -> scheduling = card to computerId },
                )
            }
            if (ids.size > 1) {
                // 多页时用分页容器（左右滑切布局，纵向滚动归各页列表处理）
                val currentIndex = ids.indexOf(resolved.layout?.id).coerceAtLeast(0)
                val pagerState = rememberPagerState(initialPage = currentIndex) { ids.size }
                val latestIds by rememberUpdatedState(ids)
                val latestLayoutId by rememberUpdatedState(resolved.layout?.id)
                LaunchedEffect(currentIndex, ids.size) {
                    if (pagerState.currentPage != currentIndex) pagerState.animateScrollToPage(currentIndex)
                }
                LaunchedEffect(pagerState) {
                    snapshotFlow { pagerState.settledPage }.collect { settled ->
                        if (settled < latestIds.size && latestIds[settled] != latestLayoutId) {
                            state.scope = state.scope.paging(latestIds[settled])
                        }
                    }
                }
                HorizontalPager(
                    state = pagerState,
                    modifier = Modifier.fillMaxSize(),
                    key = { index -> if (index < ids.size) ids[index] ?: allPage else "page-$index" },
                ) { index -> page(ids.getOrNull(index)) }
            } else {
                page(ids.firstOrNull())
            }

            // 空态
            if (resolved.groups.isEmpty()) {
                val loaded = scopedLinks.any { it.mirror?.loaded == true } || scopedLinks.all { !it.isOnline && !it.isConnecting }
                if (!loaded) {
                    CircularProgressIndicator(Modifier.align(Alignment.Center))
                } else {
                    val snapshot = scopedLinks.any { it.mirror?.state?.snapshotAvailable == true }
                    // 页面顶部可能有连接问题行 / 隐私提示卡：空态放在下半屏，免得叠在它们上面
                    UnavailableView(
                        if (snapshot) "电脑当前没有在跑的会话" else "电脑未运行或未打开 CC-Panes 前端",
                        Icons.Filled.DesktopAccessDisabled,
                        modifier = Modifier.align(Alignment.BottomCenter).fillMaxHeight(0.55f),
                        description = "到「工作区」点按项目即可启动一个",
                    )
                }
            }
        }
    }

    if (state.showPicker) {
        LayoutPickerSheet(
            computers = mirrored, resolved = resolved, current = state.scope,
            status = { id -> linkOf(id)?.status },
            onSelect = { state.scope = it },
            onDismiss = { state.showPicker = false },
            store = store, initialQuery = pickerQuery, expandFully = pickerExpanded,
        )
    }

    scheduling?.let { (card, computerId) ->
        val link = linkOf(computerId)
        val schedules = link?.schedules
        if (schedules == null) {
            scheduling = null
        } else {
            TabSchedulesSheet(schedules, TabScheduleTarget.of(card), link.canWrite, onDismiss = { scheduling = null })
        }
    }
    pendingKill?.let { (card, computerId) ->
        val schedules = linkOf(computerId)?.schedules
        // 列表可能是十几秒前的：弹框时再拉一次
        LaunchedEffect(schedules) { schedules?.reload() }
        val warning = TabScheduleTarget.of(card).let { target -> schedules?.let { TabScheduleText.endWarning(target, it.active(target)) } }
        AlertDialog(
            onDismissRequest = { pendingKill = null },
            title = { Text("关闭会话？") },
            text = {
                Text(
                    listOfNotNull("将终止「${card.displayTitle}」及其整棵进程树。", warning).joinToString("\n\n"),
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    pendingKill = null
                    val mirror = linkOf(computerId)?.mirror ?: return@TextButton
                    coroutines.launch {
                        try {
                            mirror.kill(card.sessionId)
                        } catch (e: CancellationException) {
                            throw e
                        } catch (_: APIError.Forbidden) {
                            killError = "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
                        } catch (e: Exception) {
                            killError = e.message ?: e.toString()
                        }
                    }
                }) { Text("关闭会话", color = DK.colors.red) }
            },
            dismissButton = { TextButton(onClick = { pendingKill = null }) { Text("取消") } },
        )
    }
    killError?.let { message ->
        AlertDialog(
            onDismissRequest = { killError = null },
            title = { Text("关闭失败") },
            text = { Text(message) },
            confirmButton = { TextButton(onClick = { killError = null }) { Text("好") } },
        )
    }
}

private sealed interface PageRow {
    val key: String

    data class Issue(val name: String, val issue: LinkIssue, override val key: String) : PageRow
    data class Hint(val link: MirrorTabComputer) : PageRow {
        override val key get() = "hint:" + link.id
    }

    data class Strip(val group: MirrorGroup) : PageRow {
        override val key get() = "strip:" + group.id
    }

    data class Header(val group: MirrorGroup) : PageRow {
        override val key get() = "header:" + group.id
    }

    data class Card(val card: MirrorCard, val computerId: String) : PageRow {
        override val key get() = "card:" + computerId + "|" + card.id
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MirrorPage(
    pageId: String?,
    resolved: ResolvedMirrorScope,
    scopedLinks: List<MirrorTabComputer>,
    linkOf: (String) -> MirrorTabComputer?,
    store: KeyValueStore,
    onRefresh: suspend () -> Unit,
    onOpen: (MirrorRoute) -> Unit,
    onSelectLayout: (String) -> Unit,
    onKill: (MirrorCard, String) -> Unit,
    onSchedules: (MirrorCard, String) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val listState = rememberLazyListState()
    var refreshing by remember { mutableStateOf(false) }

    val rows = buildList {
        for (link in scopedLinks) {
            val mirrorError = link.mirror?.error
            if (link.issue != null) {
                add(PageRow.Issue(link.name, link.issue, "issue:" + link.id))
            } else if (mirrorError != null) {
                add(PageRow.Issue(link.name, LinkIssue(mirrorError, Icons.Filled.Warning), "issue:" + link.id))
            }
            if (MacPrivacyHint.needsHint(link.info)) add(PageRow.Hint(link))
        }
        val group = pageId?.let { id -> resolved.groups.firstOrNull { it.id == id } }
        if (group != null) {
            if (layoutStripIsUseful(group)) add(PageRow.Strip(group))
            group.cards.forEach { add(PageRow.Card(it, group.computerId)) }
        } else if (pageId == null) {
            for (each in resolved.groups) {
                add(PageRow.Header(each))
                each.cards.forEach { add(PageRow.Card(it, each.computerId)) }
            }
        }
    }

    PullToRefreshBox(
        isRefreshing = refreshing,
        onRefresh = {
            scope.launch {
                refreshing = true
                try {
                    onRefresh()
                } finally {
                    refreshing = false
                }
            }
        },
        modifier = Modifier.fillMaxSize(),
    ) {
        LazyColumn(Modifier.fillMaxSize(), state = listState, contentPadding = PaddingValues(bottom = 24.dp)) {
            items(rows, key = { it.key }, contentType = { it::class }) { row ->
                when (row) {
                    is PageRow.Issue -> LinkIssueRow(row.name, row.issue.message, Modifier.cardRow(), row.issue.icon)
                    is PageRow.Hint -> MacPrivacyHintRow(row.link.id, row.link.name, row.link.info, store, Modifier.cardRow())
                    is PageRow.Strip -> LayoutStrip(row.group, Modifier.cardRow(top = 6.dp, bottom = 2.dp)) { ordinal ->
                        val index = rows.indexOfFirst { it is PageRow.Card && it.card.paneOrdinal == ordinal }
                        if (index >= 0) scope.launch { listState.animateScrollToItem(index) }
                    }
                    is PageRow.Header -> SectionHeader(row.group, Modifier.cardRow(top = 14.dp, bottom = 2.dp)) { onSelectLayout(row.group.id) }
                    is PageRow.Card -> {
                        val link = linkOf(row.computerId)
                        CardRow(
                            card = row.card, mirror = link?.mirror,
                            // 对话卡没有终端输出可预览，也不能当 PTY 杀（关桌面标签不归手机管）
                            killable = link?.canWrite == true && !row.card.isAgentChat,
                            onOpen = { onOpen(MirrorRoute.of(row.card, row.computerId)) },
                            onKill = { onKill(row.card, row.computerId) },
                            scheduled = link?.schedules?.active(TabScheduleTarget.of(row.card))?.isNotEmpty() == true,
                            onSchedules = if (link?.schedules != null) ({ onSchedules(row.card, row.computerId) }) else null,
                        )
                    }
                }
            }
        }
    }
}

/** 「全部」页的布局分节头：缩略图 + 名称 + 电脑 + 相位汇总；点按进入该布局页。 */
@Composable
private fun SectionHeader(group: MirrorGroup, modifier: Modifier, onClick: () -> Unit) {
    Row(
        modifier.fillMaxWidth().clickable(onClickLabel = "查看该布局", onClick = onClick),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        LayoutPreview(group, Modifier.size(width = 34.dp, height = 22.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                if (group.isCurrentLayout) {
                    Icon(
                        Icons.Filled.Computer, contentDescription = "桌面当前布局",
                        tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(12.dp),
                    )
                }
                Text(
                    group.title, style = IosText.subheadline.copy(fontWeight = FontWeight.SemiBold),
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
            group.computerName?.let {
                Text(it, color = DK.colors.secondary, style = IosText.caption2, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        PhaseCountsRow(group.counts)
        Icon(Icons.Filled.ChevronRight, contentDescription = null, tint = tertiaryText, modifier = Modifier.size(16.dp))
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun CardRow(
    card: MirrorCard,
    mirror: MirrorModel?,
    killable: Boolean,
    onOpen: () -> Unit,
    onKill: () -> Unit,
    scheduled: Boolean,
    onSchedules: (() -> Unit)?,
) {
    val hasMenu = killable || onSchedules != null
    var menu by remember { mutableStateOf(false) }
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val scale by animateFloatAsState(if (pressed) 0.98f else 1f, tween(150), label = "card-press")

    // 卡片可见时按轮询节拍刷新预览（模型内 15s 节流）
    val tick = (mirror?.tick ?: 0) / 3
    LaunchedEffect(card.sessionId, tick, mirror) {
        if (!card.isAgentChat) mirror?.loadPreview(card.sessionId)
    }

    Box(Modifier.cardRow()) {
        MirrorCardRow(
            card, mirror?.previews?.get(card.sessionId),
            Modifier
                .graphicsLayer {
                    scaleX = scale
                    scaleY = scale
                    alpha = if (pressed) 0.92f else 1f
                }
                .clip(DK.cardShape)
                .combinedClickable(
                    interactionSource = interaction, indication = null,
                    onLongClick = if (hasMenu) ({ menu = true }) else null,
                    onLongClickLabel = if (hasMenu) "更多操作" else null,
                    onClick = onOpen,
                ),
            scheduled = scheduled,
        )
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            if (onSchedules != null) {
                TabScheduleMenuItem {
                    menu = false
                    onSchedules()
                }
            }
            if (killable) {
                DropdownMenuItem(
                    text = { Text("关闭会话", color = DK.colors.red) },
                    leadingIcon = { Icon(Icons.Filled.Close, contentDescription = null, tint = DK.colors.red) },
                    onClick = {
                        menu = false
                        onKill()
                    },
                )
            }
        }
    }
}

/** 标题 = 当前范围（布局名 ▾ + 页码）；副标题 = 电脑 · 会话数 · 同步时间。点按打开选择器。 */
@Composable
private fun HeaderButton(resolved: ResolvedMirrorScope, header: MirrorHeader, onClick: () -> Unit) {
    val now by produceState(Instant.now()) {
        while (true) {
            delay(5.seconds)
            value = Instant.now()
        }
    }
    val page = resolved.pageLabel
    val subtitle = header.savedAt?.let { header.subtitle + " · " + syncAgoText(it, now) } ?: header.subtitle
    Column(
        Modifier
            .widthIn(max = 260.dp)
            .clip(DK.cardShape)
            .clickable(onClick = onClick)
            .padding(horizontal = 8.dp, vertical = 2.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = "切换布局，当前 ${header.title}${page?.let { "，第 $it" } ?: ""}，$subtitle"
            },
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                header.title, style = IosText.headline, maxLines = 1, overflow = TextOverflow.MiddleEllipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            if (page != null) {
                Text(
                    page, color = DK.colors.secondary,
                    style = IosText.caption2.merge(TextStyle(fontFeatureSettings = "tnum")).copy(fontWeight = FontWeight.SemiBold),
                    modifier = Modifier.background(DK.inset, CircleShape).padding(horizontal = 5.dp, vertical = 1.dp),
                )
            }
            Icon(Icons.Filled.ExpandMore, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(14.dp))
        }
        Text(subtitle, color = DK.colors.secondary, style = IosText.caption2, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}
