package com.ccpanes.android.tabs

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BackHand
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.HowToReg
import androidx.compose.material.icons.filled.Upgrade
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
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
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ccpanes.android.ComputerLink
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.home.HomeTopBar
import com.ccpanes.android.home.issue
import com.ccpanes.android.mirror.ComputerChip
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.LinkIssue
import com.ccpanes.android.mirror.LinkIssueRow
import com.ccpanes.android.mirror.UnavailableView
import com.ccpanes.android.tabschedules.availableTabSchedules
import com.ccpanes.android.tabschedules.scheduleTarget
import com.ccpanes.android.tabschedules.TabScheduleMark
import com.ccpanes.android.tabschedules.TabScheduleMenuItem
import com.ccpanes.android.tabschedules.TabSchedulesSheet
import com.ccpanes.chat.AcpHistoryEntry
import com.ccpanes.chat.ChatRoute
import com.ccpanes.core.AcpChatPhase
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.AcpEngineStyle
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.dateFromMillis
import com.ccpanes.core.design.CLIGlyph
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.SectionLabel
import com.ccpanes.core.pathBasename
import com.ccpanes.core.shortRelative
import com.ccpanes.local.LocalChatListItem
import com.ccpanes.local.LocalEnvironment
import com.ccpanes.local.ui.LocalChatRow
import java.time.Instant
import kotlinx.coroutines.launch

private class ChatEntry(val computerId: String, val computer: String, val chat: AcpChatSummary) {
    val id: String get() = "$computerId|${chat.chatId}"
}

private class HistoryItem(val computerId: String, val computer: String, val entry: AcpHistoryEntry) {
    val id: String get() = "$computerId|${entry.acpSessionId}"
}

/** 「进行中」里一行：远程对话或本机对话，按更新时间混排。 */
private sealed interface ActiveRow {
    val id: String
    val date: Instant

    class Remote(val entry: ChatEntry) : ActiveRow {
        override val id: String get() = entry.id
        override val date: Instant get() = dateFromMillis(entry.chat.updatedAt) ?: Instant.MIN
    }

    class Local(val item: LocalChatListItem) : ActiveRow {
        override val id: String get() = "${LocalChatListItem.computerId}|${item.id}"
        override val date: Instant get() = item.updatedAt
    }
}

/** 本机对话的路由（伪电脑「本机 Android」）。 */
fun localChatRoute(item: LocalChatListItem): ChatRoute = ChatRoute(
    chatId = item.id, title = item.title, engineId = LocalEnvironment.engineId, computerId = LocalChatListItem.computerId,
)

fun ChatRoute.isLocal(): Boolean = computerId == LocalChatListItem.computerId

/** 某台电脑上对话不可用的原因（连不上 / 未运行 / 版本较旧）。 */
private fun chatIssue(link: ComputerLink): LinkIssue? {
    link.issue?.let { return it }
    if (link.chatsUnsupported) return LinkIssue("版本较旧，暂不支持对话", Icons.Filled.Upgrade)
    link.chats?.error?.let { return LinkIssue(it, Icons.Filled.Warning) }
    return null
}

/**
 * 「对话」tab：全部在线电脑的活会话（待审批分组置顶）+ 本机对话 + 历史续接 + 新建（选电脑）。
 * 多台电脑时每行带电脑芯片；对话页绑定在它所在的电脑上。
 *
 * @param onOpen 打开一个对话（远程或本机，见 [ChatRoute.isLocal]）。
 * @param onResume 点历史续接。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatTabView(
    hub: ConnectionHub,
    local: LocalEnvironment,
    onOpen: (ChatRoute) -> Unit,
    onResume: (AcpHistoryEntry, String) -> Unit,
    modifier: Modifier = Modifier,
    actions: @Composable RowScope.() -> Unit = {},
) {
    val scope = rememberCoroutineScope()
    var refreshing by remember { mutableStateOf(false) }
    var scheduling by remember { mutableStateOf<ChatRoute?>(null) }
    val links = hub.links
    val multi = links.size > 1
    val entries = links.flatMap { link -> link.chats?.chats.orEmpty().map { ChatEntry(link.id, hub.name(link.id), it) } }
        .sortedByDescending { it.chat.updatedAt ?: 0 }
    val history = links.flatMap { link -> link.chats?.visibleHistory.orEmpty().map { HistoryItem(link.id, hub.name(link.id), it) } }
        .sortedByDescending { it.entry.updatedAt ?: 0 }
    val localItems = local.chats.listItems
    val attention = entries.filter { (it.chat.pendingPermissions ?: 0) > 0 }
    val active: List<ActiveRow> = (entries.filter { (it.chat.pendingPermissions ?: 0) == 0 }.map { ActiveRow.Remote(it) } +
        localItems.map { ActiveRow.Local(it) }).sortedByDescending { it.date }
    val issues = links.mapNotNull { link -> chatIssue(link)?.let { hub.name(link.id) to it } }

    Scaffold(modifier = modifier, containerColor = DK.canvas, topBar = { HomeTopBar("对话", actions = actions) }) { padding ->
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
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(top = 4.dp, bottom = 24.dp)) {
                if (issues.isNotEmpty()) {
                    item(key = "issues") {
                        Column(Modifier.padding(horizontal = DK.gutter + 4.dp, vertical = 6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            for ((name, issue) in issues) LinkIssueRow(name, issue.message, icon = issue.icon)
                        }
                    }
                }
                if (attention.isNotEmpty()) {
                    header("attention") {
                        SectionLabel("需要你处理", icon = Icons.Filled.BackHand, trailing = "${attention.size}", tint = DK.colors.orange)
                    }
                    cardRows(attention, key = { "a|${it.id}" }) { entry, shape ->
                        ChatCardRow(
                            shape, onClick = { onOpen(route(hub, entry)) },
                            onSchedules = onSchedules(hub, entry) { scheduling = it },
                        ) {
                            ChatSummaryRow(
                                entry.chat, hub.link(entry.computerId)?.chats?.engines.orEmpty(), entry.computer.takeIf { multi },
                                scheduled = isScheduled(hub, entry),
                            )
                        }
                    }
                }
                if (active.isNotEmpty()) {
                    header("active") { SectionLabel("进行中", icon = Icons.Filled.Forum, trailing = "${active.size}") }
                    cardRows(active, key = { "r|${it.id}" }) { row, shape ->
                        when (row) {
                            is ActiveRow.Remote -> ChatCardRow(
                                shape, onClick = { onOpen(route(hub, row.entry)) },
                                onSchedules = onSchedules(hub, row.entry) { scheduling = it },
                            ) {
                                ChatSummaryRow(
                                    row.entry.chat, hub.link(row.entry.computerId)?.chats?.engines.orEmpty(),
                                    row.entry.computer.takeIf { multi }, scheduled = isScheduled(hub, row.entry),
                                )
                            }
                            is ActiveRow.Local -> ChatCardRow(
                                shape, onClick = { onOpen(localChatRoute(row.item)) }, onDelete = { local.chats.delete(row.item.id) },
                            ) { LocalChatRow(row.item) }
                        }
                    }
                }
                if (history.isNotEmpty()) {
                    header("history") { SectionLabel("历史 · 点按续接", icon = Icons.Filled.History) }
                    cardRows(history, key = { "h|${it.id}" }) { item, shape ->
                        ChatCardRow(
                            shape, enabled = hub.link(item.computerId)?.canWrite == true,
                            onClick = { onResume(item.entry, item.computerId) },
                        ) {
                            HistoryRow(item.entry, hub.link(item.computerId)?.chats?.engines.orEmpty(), item.computer.takeIf { multi })
                        }
                    }
                }
            }
            // 空态 / 首次加载
            val loaded = links.any { it.chats?.loaded == true } ||
                links.all { !it.status.isOnline && it.status != ComputerLink.Status.Connecting }
            if (!loaded && localItems.isEmpty()) {
                Box(Modifier.fillMaxSize(), Alignment.Center) { CircularProgressIndicator() }
            } else if (entries.isEmpty() && history.isEmpty() && localItems.isEmpty() && (loaded || links.isEmpty())) {
                UnavailableView(
                    "还没有对话", Icons.Filled.Forum,
                    description = if (links.isEmpty()) {
                        "点右上角新建，用本机模型在${BuildTarget.deviceNoun}上直接对话"
                    } else {
                        "点右上角新建：在电脑上选引擎和项目，或用本机模型在${BuildTarget.deviceNoun}上直接对话"
                    },
                )
            }
        }
    }

    scheduling?.let { route ->
        val link = hub.link(route.computerId)
        if (link == null) scheduling = null else TabSchedulesSheet(link, link.scheduleTarget(route), onDismiss = { scheduling = null })
    }
}

private fun isScheduled(hub: ConnectionHub, entry: ChatEntry): Boolean {
    val link = hub.link(entry.computerId) ?: return false
    return link.availableTabSchedules?.active(link.scheduleTarget(route(hub, entry)))?.isNotEmpty() == true
}

/** 这台电脑支持定时任务才有入口。 */
private fun onSchedules(hub: ConnectionHub, entry: ChatEntry, open: (ChatRoute) -> Unit): (() -> Unit)? {
    if (hub.link(entry.computerId)?.availableTabSchedules == null) return null
    return { open(route(hub, entry).copy(computerId = entry.computerId)) }
}

private fun route(hub: ConnectionHub, entry: ChatEntry): ChatRoute =
    hub.link(entry.computerId)?.chats?.route(entry.chat)
        ?: ChatRoute(entry.chat.chatId, entry.chat.displayTitle, entry.chat.engineId, entry.computerId)

private fun LazyListScope.header(key: String, content: @Composable () -> Unit) {
    item(key = "header|$key") {
        Box(Modifier.fillMaxWidth().padding(horizontal = DK.gutter + 4.dp).padding(top = 14.dp, bottom = 7.dp)) { content() }
    }
}

/** 一组行拼成一张分组卡（首行上圆角、末行下圆角，行间分隔线）。 */
private fun <T> LazyListScope.cardRows(items: List<T>, key: (T) -> String, row: @Composable (T, Shape) -> Unit) {
    items.forEachIndexed { index, item ->
        item(key = key(item)) {
            val r = DK.cardRadius
            val first = index == 0
            val last = index == items.lastIndex
            val shape = RoundedCornerShape(
                topStart = if (first) r else 0.dp, topEnd = if (first) r else 0.dp,
                bottomStart = if (last) r else 0.dp, bottomEnd = if (last) r else 0.dp,
            )
            Column(Modifier.animateItem().padding(horizontal = DK.gutter)) {
                if (!first) {
                    HorizontalDivider(
                        Modifier.background(DK.card).padding(start = 68.dp), thickness = 0.5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                }
                row(item, shape)
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ChatCardRow(
    shape: Shape,
    onClick: () -> Unit,
    enabled: Boolean = true,
    onDelete: (() -> Unit)? = null,
    onSchedules: (() -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    Box {
        Box(
            Modifier
                .fillMaxWidth()
                .clip(shape)
                .background(DK.card)
                .then(
                    if (onDelete != null || onSchedules != null) {
                        Modifier.combinedClickable(
                            onClick = onClick, onLongClick = { menu = true },
                            onLongClickLabel = if (onSchedules == null) "删除" else "更多操作",
                        )
                    } else {
                        Modifier.clickable(enabled = enabled, onClick = onClick)
                    },
                )
                .alpha(if (enabled) 1f else 0.5f)
                .padding(horizontal = 16.dp, vertical = 10.dp),
        ) { content() }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            if (onSchedules != null) {
                TabScheduleMenuItem {
                    menu = false
                    onSchedules()
                }
            }
            if (onDelete != null) {
                DropdownMenuItem(
                    text = { Text("删除", color = DK.colors.red) },
                    onClick = {
                        menu = false
                        onDelete()
                    },
                )
            }
        }
    }
}

@Composable
fun EngineIcon(engineId: String, modifier: Modifier = Modifier, size: Dp = 40.dp) {
    CLIGlyph(engineId, modifier, size = size)
}

/** 活对话行：引擎图标（带相位点）+ 标题 / 时间 + 你最后说的话 + 来源 · 引擎 · 目录 + 待审批 / 生成中。 */
@Composable
fun ChatSummaryRow(
    chat: AcpChatSummary,
    engines: List<AcpEngineInfo>,
    computer: String?,
    modifier: Modifier = Modifier,
    scheduled: Boolean = false,
) {
    val phase = AcpChatPhase.of(chat.status)
    val pending = chat.pendingPermissions ?: 0
    val phaseColor = when {
        pending > 0 -> DK.colors.orange
        phase == AcpChatPhase.Generating -> DK.colors.blue
        phase == AcpChatPhase.Ready -> DK.colors.green
        phase == AcpChatPhase.Starting -> DK.colors.orange
        else -> DK.colors.gray
    }
    val subtitle = buildList {
        add(AcpEngineStyle.label(chat.engineId, engines))
        chat.cwd?.let { add(pathBasename(it)) }
        if (phase != AcpChatPhase.Generating && phase != AcpChatPhase.Ready) add(phase.label)
    }.joinToString(" · ")
    Row(
        modifier.fillMaxWidth().padding(vertical = 2.dp).semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            EngineIcon(chat.engineId)
            Box(
                Modifier.align(Alignment.BottomEnd).offset(3.dp, 3.dp).size(11.dp)
                    .background(phaseColor, CircleShape).border(2.dp, DK.card, CircleShape),
            )
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    chat.displayTitle, style = IosText.body.copy(fontWeight = FontWeight.SemiBold),
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                if (scheduled) TabScheduleMark()
                shortRelative(dateFromMillis(chat.updatedAt))?.let {
                    Text(it, color = DK.colors.secondary, style = IosText.caption, maxLines = 1, softWrap = false)
                }
            }
            chat.lastPromptLine?.let {
                Text(it, color = DK.colors.secondary, style = IosText.footnote, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                if (computer != null) ComputerChip(computer)
                Icon(
                    when {
                        chat.isBot -> Icons.Filled.HowToReg
                        chat.isMobile -> DK.deviceIcon
                        else -> Icons.Filled.Computer
                    },
                    contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(12.dp),
                )
                Text(
                    subtitle, color = DK.colors.secondary, style = IosText.caption, maxLines = 1,
                    overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                if (pending > 0) {
                    Text(
                        "$pending 待审批", color = Color.White, maxLines = 1, softWrap = false,
                        style = IosText.caption2.copy(fontWeight = FontWeight.Bold),
                        modifier = Modifier.background(DK.colors.orange, CircleShape).padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                } else if (phase == AcpChatPhase.Generating) {
                    Text("生成中", color = DK.colors.blue, style = IosText.caption.copy(fontWeight = FontWeight.SemiBold), maxLines = 1)
                }
            }
        }
    }
}

/** 历史行（点按续接）。 */
@Composable
fun HistoryRow(entry: AcpHistoryEntry, engines: List<AcpEngineInfo>, computer: String?, modifier: Modifier = Modifier) {
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        EngineIcon(entry.engineId, Modifier.alpha(0.55f))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    entry.title.ifEmpty { "未命名对话" }, style = IosText.body, maxLines = 1,
                    overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.size(4.dp))
                shortRelative(entry.updatedDate)?.let {
                    Text(it, color = DK.colors.secondary, style = IosText.caption, maxLines = 1, softWrap = false)
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                if (computer != null) ComputerChip(computer)
                Text(
                    "${AcpEngineStyle.label(entry.engineId, engines)} · ${pathBasename(entry.cwd)}",
                    color = DK.colors.secondary, style = IosText.caption, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
