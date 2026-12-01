package com.ccpanes.chat.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.Message
import androidx.compose.material.icons.filled.Checklist
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.SmartToy
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.chat.AcpOrigin
import com.ccpanes.chat.AcpPlanEntry
import com.ccpanes.chat.AcpTerminalOutput
import com.ccpanes.chat.ChatColumn
import com.ccpanes.chat.ChatImage
import com.ccpanes.chat.ChatItem
import com.ccpanes.chat.ChatItemKind
import com.ccpanes.chat.ChatRowGroup

/** 一组渲染行。子 agent 产出的条目缩进 + 左侧细线，暗示归属。 */
@Composable
fun ChatGroupView(group: ChatRowGroup, terminals: Map<String, AcpTerminalOutput>, modifier: Modifier = Modifier) {
    val content: @Composable () -> Unit = {
        when (group) {
            is ChatRowGroup.Single -> ChatItemView(group.item, terminals)
            is ChatRowGroup.Tools -> ToolActivityCard(group.items, terminals)
        }
    }
    if (group.parentToolCallId == null) {
        Box(modifier.fillMaxWidth()) { content() }
    } else {
        Row(modifier.fillMaxWidth().height(IntrinsicSize.Min)) {
            Box(Modifier.width(1.dp).fillMaxHeight().background(CT.border))
            Box(Modifier.padding(start = 13.dp).weight(1f)) { content() }
        }
    }
}

/** 一条对话条目的渲染分派。 */
@Composable
fun ChatItemView(item: ChatItem, terminals: Map<String, AcpTerminalOutput>, modifier: Modifier = Modifier) {
    when (val kind = item.kind) {
        is ChatItemKind.User -> UserBubble(
            text = kind.text,
            modifier = modifier,
            pending = item.promptPending && (!item.echoRemaining.isNullOrEmpty() || item.images.isNotEmpty()),
            failure = item.promptError,
            origin = item.origin.takeIf { it != "mobile" },
            images = item.images,
        )
        is ChatItemKind.Assistant -> MarkdownView(kind.text, modifier.fillMaxWidth())
        is ChatItemKind.Thought -> ThoughtRow(kind.text, kind.done, modifier)
        is ChatItemKind.ToolCall -> ToolActivityCard(listOf(item), terminals, modifier)
        is ChatItemKind.Plan -> PlanCard(kind.entries, modifier)
        is ChatItemKind.Image -> NoticeRow("图片 ${kind.mimeType}", modifier, icon = Icons.Filled.Image)
        is ChatItemKind.Notice -> NoticeRow(kind.text, modifier)
    }
}

/**
 * 用户消息（桌面 agent-chat-user-message）：右对齐、message-bg 底、圆角 24、15sp（窄 14）。
 *
 * @param pending 本机发送、还没得到服务端确认（半透明 +「发送中…」）。
 * @param failure 发送失败原因（本机 POST 报错）；草稿留在输入框里可重发。
 * @param origin 非本机发出的消息标注来源（电脑 / Bot / 其他设备）。
 * @param images 附带的图片：缩略图，点开放大；历史里省略了字节的显示占位。
 */
@Composable
fun UserBubble(
    text: String,
    modifier: Modifier = Modifier,
    pending: Boolean = false,
    failure: String? = null,
    origin: String? = null,
    images: List<ChatImage> = emptyList(),
) {
    val metrics = LocalChatMetrics.current
    val columnWidth = LocalChatColumnWidth.current
    val maxWidth = if (columnWidth > 0) ChatColumn.bubbleMaxWidth(columnWidth, metrics.userBubbleRatio).dp else null
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
        if (maxWidth == null) Spacer(Modifier.width(56.dp))
        Column(
            if (maxWidth != null) Modifier.widthIn(max = maxWidth) else Modifier.weight(1f, fill = false),
            horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (images.isNotEmpty()) ChatImageStrip(images, Modifier.alpha(if (pending) 0.6f else 1f))
            if (text.isNotEmpty()) {
                SelectionContainer {
                    Text(
                        text,
                        fontSize = metrics.proseSize.sp, lineHeight = (metrics.proseSize + if (metrics.narrow) 8 else 10).sp,
                        color = CT.textPrimary,
                        modifier = Modifier
                            .alpha(if (pending) 0.6f else 1f)
                            .background(CT.messageBg, RoundedCornerShape(24.dp))
                            .padding(horizontal = if (metrics.narrow) 14.dp else 20.dp, vertical = if (metrics.narrow) 10.dp else 12.dp),
                    )
                }
            }
            when {
                failure != null -> Row(
                    Modifier.semantics(mergeDescendants = true) { contentDescription = "发送失败，$failure。内容仍在输入框，可重新发送" },
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Icon(Icons.Filled.Error, contentDescription = null, tint = CT.danger, modifier = Modifier.size(13.dp).padding(top = 1.dp))
                    Text("发送失败：$failure", style = CT.font(CT.caption), color = CT.danger, textAlign = TextAlign.End)
                }
                pending -> Text("发送中…", style = CT.font(CT.caption), color = CT.textTertiary)
                origin != null -> Row(
                    Modifier.padding(end = 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(3.dp), verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(originIcon(origin), contentDescription = null, tint = CT.textTertiary, modifier = Modifier.size(11.dp))
                    Text("来自${AcpOrigin.label(origin)}", style = CT.font(CT.micro), color = CT.textTertiary)
                }
            }
        }
    }
}

private fun originIcon(origin: String): ImageVector = when (origin) {
    "desktop" -> Icons.Filled.DesktopWindows
    "bot" -> Icons.Filled.SmartToy
    "im" -> Icons.AutoMirrored.Filled.Message
    else -> Icons.Filled.Smartphone
}

/** 折叠行的小三角。 */
@Composable
internal fun ChatChevron(expanded: Boolean, modifier: Modifier = Modifier) {
    Icon(
        if (expanded) Icons.Filled.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight,
        contentDescription = null, modifier = modifier.size(14.dp),
    )
}

/** 思考块（桌面 ThoughtBlock）：折叠成一行状态，流式中自动展开、收口后自动折叠；用户手动切换过就尊重用户。 */
@Composable
fun ThoughtRow(text: String, done: Boolean, modifier: Modifier = Modifier) {
    var userChoice by remember { mutableStateOf<Boolean?>(null) }
    val expanded = userChoice ?: !done
    val tertiary = CT.textTertiary
    Column(modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 32.dp)
                .clickable(remember { MutableInteractionSource() }, indication = null, role = Role.Button) { userChoice = !expanded }
                .semantics { stateDescription = if (expanded) "已展开" else "已折叠" },
            horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            androidx.compose.runtime.CompositionLocalProvider(androidx.compose.material3.LocalContentColor provides tertiary) {
                ChatChevron(expanded)
                if (done) Icon(Icons.Filled.Psychology, contentDescription = null, modifier = Modifier.size(14.dp)) else ChatSpinner()
                Text(if (done) "思考过程" else "正在思考…", style = CT.font(CT.small), maxLines = 1)
            }
        }
        AnimatedVisibility(expanded) {
            Row(Modifier.padding(start = 7.dp).height(IntrinsicSize.Min)) {
                Box(Modifier.width(1.dp).fillMaxHeight().background(CT.border))
                SelectionContainer {
                    Text(
                        text,
                        style = CT.font(CT.small).copy(fontStyle = FontStyle.Italic, lineHeight = 18.sp), color = tertiary,
                        modifier = Modifier
                            .heightIn(max = 288.dp)
                            .verticalScroll(rememberScrollState())
                            .fillMaxWidth()
                            .padding(start = 12.dp, top = 8.dp, bottom = 8.dp),
                    )
                }
            }
        }
    }
}

/** 系统提示（桌面 notice）：居中 11sp icon-inactive，不抢正文视线。 */
@Composable
fun NoticeRow(text: String, modifier: Modifier = Modifier, icon: ImageVector = Icons.Filled.Info) {
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
        Icon(icon, contentDescription = null, tint = CT.iconInactive, modifier = Modifier.padding(top = 2.dp, end = 4.dp).size(11.dp))
        Text(
            text, style = CT.font(CT.caption), color = CT.iconInactive, textAlign = TextAlign.Center,
            modifier = Modifier.weight(1f, fill = false),
        )
    }
}

/** 计划卡（桌面 plan：overlay 底、圆角 8、12sp 条目 ✓ ▸ ○）。 */
@Composable
fun PlanCard(entries: List<AcpPlanEntry>, modifier: Modifier = Modifier) {
    val done = entries.count { it.status == "completed" }
    val shape = RoundedCornerShape(8.dp)
    Column(
        modifier
            .fillMaxWidth()
            .shadow(1.dp, shape)
            .background(CT.overlay, shape)
            .chatBorder(CT.border, 8.dp)
            .padding(horizontal = 10.dp, vertical = 7.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.Checklist, contentDescription = null, tint = CT.iconInactive, modifier = Modifier.size(14.dp))
            Text("计划", style = CT.font(CT.small, FontWeight.Medium), color = CT.iconInactive)
            Spacer(Modifier.weight(1f))
            Text("$done/${entries.size}", style = CT.font(CT.caption).copy(fontFeatureSettings = "tnum"), color = CT.iconInactive)
        }
        for (entry in entries) {
            val completed = entry.status == "completed"
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    if (completed) "✓" else if (entry.status == "in_progress") "▸" else "○",
                    style = CT.font(CT.small),
                    color = if (completed) CT.success else if (entry.status == "in_progress") CT.warning else CT.iconInactive,
                )
                Text(
                    entry.content,
                    style = CT.font(CT.small).copy(textDecoration = if (completed) TextDecoration.LineThrough else null),
                    color = if (completed) CT.iconInactive else CT.textPrimary,
                )
            }
        }
    }
}
