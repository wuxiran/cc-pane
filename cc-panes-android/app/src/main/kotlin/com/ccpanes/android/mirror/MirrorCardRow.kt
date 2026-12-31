package com.ccpanes.android.mirror

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChatBubble
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.android.tabschedules.TabScheduleMark
import com.ccpanes.core.AcpEngineStyle
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.SessionPhase
import com.ccpanes.core.dateFromMillis
import com.ccpanes.core.design.CLIGlyph
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.PhaseCapsule
import com.ccpanes.core.design.cardSurface
import com.ccpanes.core.nonEmpty
import com.ccpanes.core.shortRelative

/**
 * 会话卡：CLI 徽标 + 标题 + 相位胶囊；你最后说的话；元信息「项目 · 工具 · 时间」；降噪后的最近输出。
 * 等待输入的卡加橙色描边，已退出的卡降低不透明度。`scheduled` = 有还会触发的定时，标一个小时钟。
 */
@Composable
fun MirrorCardRow(card: MirrorCard, preview: String?, modifier: Modifier = Modifier, scheduled: Boolean = false) {
    val waiting = card.phase == SessionPhase.Waiting
    Column(
        modifier
            .alpha(if (card.phase == SessionPhase.Exited) 0.6f else 1f)
            .cardSurface(stroke = if (waiting) DK.colors.orange.copy(alpha = 0.8f) else null)
            .semantics(mergeDescendants = true) {},
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Box {
                CLIGlyph(card.cliTool, size = 36.dp)
                PaneBadge(card, Modifier.align(Alignment.BottomEnd).offset(x = 5.dp, y = 5.dp))
                ChatBadge(card, Modifier.align(Alignment.TopEnd).offset(x = 5.dp, y = (-5).dp))
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(card.displayTitle, style = IosText.headline, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                card.lastPromptLine?.let {
                    Text(it, color = DK.colors.secondary, style = IosText.footnote, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Text(
                    mirrorCardMeta(card), color = DK.colors.secondary, style = IosText.caption,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
            if (scheduled) TabScheduleMark()
            PhaseCapsule(card.phase, text = mirrorCardCapsuleText(card))
        }
        if (preview != null) {
            Text(
                preview,
                color = if (waiting) MaterialTheme.colorScheme.onSurface else DK.colors.secondary,
                style = IosText.footnote, maxLines = 2, overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .fillMaxWidth()
                    .background(if (waiting) DK.colors.orange.copy(alpha = 0.1f) else DK.inset, RoundedCornerShape(10.dp))
                    .padding(horizontal = 10.dp, vertical = 8.dp),
            )
        }
    }
}

/** 窗格序号角标（对应顶部布局地图里的数字）。 */
@Composable
private fun PaneBadge(card: MirrorCard, modifier: Modifier) {
    val pane = card.paneOrdinal ?: return
    Box(
        modifier
            .size(16.dp)
            .background(DK.card, CircleShape)
            .border(1.dp, DK.colors.gray.copy(alpha = 0.4f), CircleShape)
            .semantics { contentDescription = "窗格 $pane" },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            "$pane",
            style = TextStyle(fontSize = 10.sp, lineHeight = 10.sp, fontWeight = FontWeight.Bold, fontFeatureSettings = "tnum"),
        )
    }
}

/** Agent 对话卡：右上角气泡角标，与终端卡区分。 */
@Composable
private fun ChatBadge(card: MirrorCard, modifier: Modifier) {
    if (!card.isAgentChat) return
    Box(
        modifier
            .size(16.dp)
            .background(MaterialTheme.colorScheme.primary, CircleShape)
            .border(1.5.dp, DK.card, CircleShape),
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.Filled.ChatBubble, contentDescription = "Agent 对话", tint = Color.White, modifier = Modifier.size(9.dp))
    }
}

/** 胶囊文案：对话卡用对话态；运行中的终端显示当前工具名。 */
fun mirrorCardCapsuleText(card: MirrorCard): String? {
    card.chat?.let { return it.capsuleText }
    val tool = card.info.currentToolName
    if (card.phase == SessionPhase.Running && !tool.isNullOrEmpty()) return tool
    return null
}

/** 元信息行：「（孤儿原因）·（对话）· 项目 · 工具 / 引擎 · 时间」。 */
fun mirrorCardMeta(card: MirrorCard, now: java.time.Instant = java.time.Instant.now()): String {
    val parts = mutableListOf<String>()
    card.orphanReason?.let { parts += it }
    if (card.isAgentChat) parts += "对话"
    val project = card.projectName
    if (!project.isNullOrEmpty() && project != card.displayTitle) parts += project
    parts += if (card.isAgentChat) {
        nonEmpty(card.cliTool)?.let { AcpEngineStyle.label(it) } ?: "未选引擎"
    } else {
        card.cliTool?.takeIf { it.isNotEmpty() && it != "none" }?.let(::cliDisplayName) ?: "Shell"
    }
    shortRelative(dateFromMillis(card.info.lastOutputAt ?: card.info.updatedAt), now)?.let { parts += it }
    return parts.joinToString(" · ")
}
