package com.ccpanes.contacts

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowCircleUp
import androidx.compose.material.icons.filled.ChatBubbleOutline
import androidx.compose.material.icons.filled.DesktopAccessDisabled
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.KeyOff
import androidx.compose.material.icons.filled.SearchOff
import androidx.compose.material.icons.filled.WarningAmber
import androidx.compose.material.icons.filled.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.core.AcpEngineStyle
import com.ccpanes.core.dateFromMillis
import com.ccpanes.core.design.CLIGlyph
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.PhaseCapsule
import com.ccpanes.core.shortRelative
import java.time.Instant
import kotlinx.coroutines.launch

/**
 * 「通讯录」tab 的内容：地址簿里所有电脑上的 Bot（docs/112 §5.5），按电脑分组，当前电脑在前。
 * 点按 = 与 Bot 对话（连到 Bot 所在电脑）；长按 = 预览卡 + 菜单（发消息 / 查看详情）。
 *
 * 只画列表本身（含下拉刷新与空状态）；标题栏、导航栈、轮询与 hub 连接由 `:app` 负责。
 *
 * @param onOpenChat 打开与该 Bot 的对话（点行时已先记为已读）。
 * @param onOpenDetail 打开 Bot 详情。
 * @param onRefresh 下拉刷新（iOS 是 `hub.refreshAll()`）；返回即收起刷新指示。
 * @param query 搜索词；空 = 全部（iOS 的搜索框已并入统一搜索 tab）。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ContactsTabView(
    model: ContactsModel,
    onOpenChat: (BotContact) -> Unit,
    onOpenDetail: (BotContact) -> Unit,
    onRefresh: suspend () -> Unit,
    modifier: Modifier = Modifier,
    query: String = "",
    contentPadding: PaddingValues = PaddingValues(vertical = 8.dp),
) {
    val sections = model.sections(query)
    val scope = rememberCoroutineScope()
    var refreshing by remember { mutableStateOf(false) }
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
        modifier = modifier.fillMaxSize().background(DK.canvas),
    ) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = contentPadding) {
            items(sections, key = { it.id }) { section ->
                Box(Modifier.fillMaxWidth().animateItem(), contentAlignment = Alignment.TopCenter) {
                    ContactSectionView(section, model, onOpenChat, onOpenDetail)
                }
            }
        }
        when {
            !model.loaded && model.totalBots == 0 -> CircularProgressIndicator(Modifier.align(Alignment.Center))
            model.nodes.isEmpty() -> ContactsUnavailable(
                Icons.Filled.DesktopWindows, "还没有电脑", description = "点右上角电脑按钮配对后，这里会列出每台电脑上的 Bot",
            )
            query.isNotEmpty() && sections.isEmpty() -> ContactsUnavailable(
                Icons.Filled.SearchOff, "没有“$query”的结果", description = "请检查拼写或尝试新的搜索。",
            )
        }
    }
}

@Composable
private fun ContactSectionView(
    section: ContactSection,
    model: ContactsModel,
    onOpenChat: (BotContact) -> Unit,
    onOpenDetail: (BotContact) -> Unit,
) {
    val status = section.directory.status
    val online = status.isOnline
    val message = status.message
    Column(Modifier.widthIn(max = READABLE_WIDTH).fillMaxWidth().padding(horizontal = DK.gutter).padding(bottom = 14.dp)) {
        NodeSectionHeader(section.node, section.directory, Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 7.dp))
        val hint = message == null && section.contacts.isEmpty() && online
        // 加载中且还没有 Bot：只留分组头
        if (message != null || hint || section.contacts.isNotEmpty()) GroupCard {
            if (message != null) {
                NodeStatusRow(status, section.node.lastSeen, message)
            } else if (hint) {
                Text(
                    "这台电脑还没有 Bot，可在电脑端「联系人」里创建",
                    fontSize = 13.sp, color = DK.colors.secondary,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                )
            }
            section.contacts.forEachIndexed { index, contact ->
                if (index > 0 || message != null) RowDivider()
                ContactRowItem(
                    contact = contact,
                    node = section.node,
                    online = online,
                    unread = model.isUnread(contact),
                    onClick = {
                        model.markSeen(contact)
                        onOpenChat(contact)
                    },
                    onMessage = { onOpenChat(contact) },
                    onDetail = { onOpenDetail(contact) },
                )
            }
        }
    }
}

/** 一行 + 长按菜单（预览卡、发消息、查看详情）。电脑离线时点按无效，但长按仍可看详情。 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ContactRowItem(
    contact: BotContact,
    node: ContactNode,
    online: Boolean,
    unread: Boolean,
    onClick: () -> Unit,
    onMessage: () -> Unit,
    onDetail: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    Box {
        ContactRow(
            contact, online, unread,
            Modifier
                .combinedClickable(
                    role = Role.Button,
                    onClickLabel = if (online) "发消息" else null,
                    onLongClickLabel = "更多操作",
                    onLongClick = { menu = true },
                    onClick = { if (online) onClick() },
                )
                .padding(horizontal = 16.dp, vertical = 10.dp),
        )
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            BotPreviewCard(contact, node, online)
            HorizontalDivider()
            DropdownMenuItem(
                text = { Text("发消息") },
                leadingIcon = { Icon(Icons.Filled.ChatBubbleOutline, contentDescription = null) },
                enabled = online,
                onClick = {
                    menu = false
                    onMessage()
                },
            )
            DropdownMenuItem(
                text = { Text("查看详情") },
                leadingIcon = { Icon(Icons.Filled.Info, contentDescription = null) },
                onClick = {
                    menu = false
                    onDetail()
                },
            )
        }
    }
}

// region Rows

@Composable
fun ContactRow(contact: BotContact, online: Boolean, unread: Boolean, modifier: Modifier = Modifier) {
    val presence = BotPresence.of(contact, online)
    Row(
        modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) { contentDescription = "${contact.name}，${presence.label}" }
            .alpha(if (online) 1f else 0.55f),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BotAvatar(contact, size = 44.dp, presence = presence)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        contact.name, fontSize = 17.sp, fontWeight = FontWeight.SemiBold,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                    )
                    PolicyBadge(contact.remotePolicy, compact = true)
                }
                ContactRowTrailing(contact, presence, unread)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    CLIGlyph.icon(contact.engineId), contentDescription = null,
                    tint = CLIGlyph.tint(contact.engineId, DK.colors), modifier = Modifier.size(13.dp),
                )
                Text(contactSubtitle(contact, presence), fontSize = 12.sp, color = DK.colors.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun ContactRowTrailing(contact: BotContact, presence: BotPresence, unread: Boolean) {
    val ago = shortRelative(dateFromMillis(contact.updatedAt))
    when {
        contact.pendingPermissions > 0 -> Text(
            "${contact.pendingPermissions} 待审批",
            fontSize = 11.sp, lineHeight = 13.sp, fontWeight = FontWeight.Bold, color = Color.White, maxLines = 1, softWrap = false,
            modifier = Modifier.background(DK.colors.orange, CircleShape).padding(horizontal = 7.dp, vertical = 2.dp),
        )
        presence == BotPresence.Busy -> Text("工作中", style = DK.caption, color = DK.colors.blue, maxLines = 1, softWrap = false)
        unread -> Box(
            Modifier.size(9.dp).background(MaterialTheme.colorScheme.primary, CircleShape).semantics { contentDescription = "有新消息" },
        )
        ago != null -> Text(ago, fontSize = 12.sp, color = DK.colors.secondary, maxLines = 1, softWrap = false)
    }
}

/** 行副标题：引擎名 · 人设摘要（没有人设且不在线时写状态）。 */
internal fun contactSubtitle(contact: BotContact, presence: BotPresence): String {
    val parts = mutableListOf(AcpEngineStyle.label(contact.engineId))
    val persona = contact.personaSummary
    if (!persona.isNullOrEmpty()) parts += persona else if (presence != BotPresence.Online) parts += presence.label
    return parts.joinToString(" · ")
}

/** 分组头：在线点 + 电脑名 + 「当前」+ 线路（局域网 / Tailscale）+ Bot 数。 */
@Composable
fun NodeSectionHeader(node: ContactNode, directory: NodeDirectory, modifier: Modifier = Modifier) {
    val secondary = DK.colors.secondary
    val accent = MaterialTheme.colorScheme.primary
    Row(
        modifier.fillMaxWidth().semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            if (directory.status == NodeStatus.Loading) {
                CircularProgressIndicator(Modifier.size(8.dp), strokeWidth = 1.5.dp, color = secondary)
            } else {
                val dot = when (directory.status) {
                    NodeStatus.Online -> DK.colors.green
                    NodeStatus.HostUnavailable, NodeStatus.TokenRejected -> DK.colors.orange
                    else -> DK.colors.gray
                }
                Box(Modifier.size(8.dp).background(dot, CircleShape))
            }
            Icon(Icons.Filled.DesktopWindows, contentDescription = null, tint = secondary, modifier = Modifier.size(14.dp))
            Text(node.name, style = DK.footnote, color = secondary, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            if (node.isCurrent) {
                Text(
                    "当前", fontSize = 11.sp, lineHeight = 13.sp, fontWeight = FontWeight.Bold, color = accent, maxLines = 1, softWrap = false,
                    modifier = Modifier.background(accent.copy(alpha = 0.14f), CircleShape).padding(horizontal = 5.dp, vertical = 1.dp),
                )
            }
            val via = directory.via
            if (via != null && directory.status.isOnline) {
                Text(via.label, style = DK.footnote, color = secondary.copy(alpha = secondary.alpha * 0.5f), maxLines = 1, softWrap = false)
            }
        }
        if (directory.status.isOnline) {
            Text("${directory.bots.size}", style = DK.footnote.copy(fontFeatureSettings = "tnum"), color = secondary)
        }
    }
}

/** 电脑不可用时组内的一行说明（离线 / 令牌失效 / 未运行 / 版本过旧）。 */
@Composable
fun NodeStatusRow(status: NodeStatus, lastSeen: Instant?, message: String, modifier: Modifier = Modifier) {
    val secondary = DK.colors.secondary
    val icon: ImageVector = when (status) {
        NodeStatus.Offline -> Icons.Filled.WifiOff
        NodeStatus.TokenRejected -> Icons.Filled.KeyOff
        NodeStatus.HostUnavailable -> Icons.Filled.DesktopAccessDisabled
        NodeStatus.Unsupported -> Icons.Filled.ArrowCircleUp
        else -> Icons.Filled.WarningAmber
    }
    val tint = when (status) {
        NodeStatus.TokenRejected, NodeStatus.HostUnavailable -> DK.colors.orange
        is NodeStatus.Error -> DK.colors.red
        else -> secondary
    }
    Row(
        modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 11.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(message, fontSize = 13.sp, lineHeight = 18.sp, color = secondary)
            val ago = if (status == NodeStatus.Offline) shortRelative(lastSeen) else null
            if (ago != null) {
                Text("上次在线 $ago", fontSize = 12.sp, color = secondary.copy(alpha = secondary.alpha * 0.5f))
            }
        }
    }
}

/** 长按预览卡。 */
@Composable
fun BotPreviewCard(contact: BotContact, node: ContactNode?, online: Boolean, modifier: Modifier = Modifier) {
    val presence = BotPresence.of(contact, online)
    Column(modifier.width(264.dp).padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            BotAvatar(contact, size = 52.dp, presence = presence)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(contact.name, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
                Text(node?.name.orEmpty(), fontSize = 12.sp, color = DK.colors.secondary)
            }
        }
        contact.personaSummary?.let { Text(it, fontSize = 15.sp) }
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            PhaseCapsule(presence.phase, text = presence.label)
            PolicyBadge(contact.remotePolicy, compact = false)
        }
    }
}

// endregion
