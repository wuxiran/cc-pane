package com.ccpanes.chat.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Language
import androidx.compose.material.icons.filled.Place
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.chat.AcpTerminalOutput
import com.ccpanes.chat.AcpToolCall
import com.ccpanes.chat.ChatItem
import com.ccpanes.chat.ChatItemKind
import com.ccpanes.chat.DiffLine
import com.ccpanes.chat.ToolContentPiece
import com.ccpanes.chat.compactText

/** 工具组摘要计数。 */
data class ToolGroupSummary(val total: Int, val running: Int, val failed: Int) {
    companion object {
        fun of(calls: List<AcpToolCall>): ToolGroupSummary = ToolGroupSummary(
            total = calls.size,
            running = calls.count { it.status == null || it.status == "pending" || it.status == "in_progress" },
            failed = calls.count { it.status == "failed" },
        )
    }
}

/**
 * 工具活动（桌面 ToolCallGroup）：单个调用直接是一张工具卡；连续 ≥2 个折叠成
 * 「调用了 N 个工具 · 进行中 x · 失败 y」，有调用在跑时自动展开、全部结束后自动折叠；用户手动切换过就尊重用户。
 */
@Composable
fun ToolActivityCard(items: List<ChatItem>, terminals: Map<String, AcpTerminalOutput>, modifier: Modifier = Modifier) {
    val calls = items.mapNotNull { item -> (item.kind as? ChatItemKind.ToolCall)?.let { item.id to it.call } }
    if (calls.size == 1) {
        ToolCallRow(calls[0].second, terminals, modifier)
        return
    }
    val fold = LocalChatToolFold.current
    var userChoice by remember { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(fold) { if (fold.seq > 0) userChoice = fold.expanded }
    val summary = ToolGroupSummary.of(calls.map { it.second })
    val expanded = userChoice ?: (summary.running > 0)
    Column(modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 32.dp)
                .clickable(remember { MutableInteractionSource() }, indication = null, role = Role.Button) { userChoice = !expanded }
                .semantics { stateDescription = if (expanded) "已展开" else "已折叠" },
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            CompositionLocalProvider(LocalContentColor provides CT.iconInactive) {
                ChatChevron(expanded)
                if (summary.running > 0) ChatSpinner(color = CT.iconInactive) else Icon(Icons.Filled.Build, null, Modifier.size(13.dp))
            }
            Text("调用了 ${summary.total} 个工具", style = CT.font(CT.small), color = CT.textSecondary, maxLines = 1)
            Spacer(Modifier.weight(1f))
            if (summary.running > 0) Text("进行中 ${summary.running}", style = CT.font(CT.small), color = CT.warning)
            if (summary.failed > 0) Text("失败 ${summary.failed}", style = CT.font(CT.small), color = CT.danger)
        }
        AnimatedVisibility(expanded) {
            Row(Modifier.padding(start = 7.dp).height(IntrinsicSize.Min)) {
                Box(Modifier.width(1.dp).fillMaxHeight().background(CT.border))
                Column(Modifier.padding(start = 16.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    for ((id, call) in calls) {
                        androidx.compose.runtime.key(id) { ToolCallRow(call, terminals) }
                    }
                }
            }
        }
    }
}

/**
 * 单张工具卡（桌面 ToolCallCard）：无边框透明底，头 = chevron + 类别图标 + 标题 12sp + 状态；
 * 展开区左缩进 + 左侧 1dp 细线，入参 / 输出 / diff / 终端输出为 11sp 等宽小块。
 */
@Composable
fun ToolCallRow(call: AcpToolCall, terminals: Map<String, AcpTerminalOutput>, modifier: Modifier = Modifier) {
    val fold = LocalChatToolFold.current
    var expanded by remember { mutableStateOf(false) }
    LaunchedEffect(fold) { if (fold.seq > 0) expanded = fold.expanded }
    val pieces = remember(call.content) { call.renderedContent }
    val hasBody = call.rawInput != null || pieces.isNotEmpty() || call.locations.isNotEmpty()
    Column(modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 32.dp)
                .clickable(remember { MutableInteractionSource() }, indication = null, enabled = hasBody, role = Role.Button) {
                    expanded = !expanded
                }
                .semantics(mergeDescendants = true) { stateDescription = AcpToolCall.statusLabel(call.status) },
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            CompositionLocalProvider(LocalContentColor provides CT.iconInactive) {
                if (hasBody) ChatChevron(expanded) else Spacer(Modifier.width(14.dp))
                Icon(kindIcon(call.kind), contentDescription = null, modifier = Modifier.size(14.dp))
            }
            Text(
                call.displayTitle, style = CT.font(CT.small), color = CT.textSecondary,
                maxLines = 1, overflow = TextOverflow.MiddleEllipsis, modifier = Modifier.weight(1f),
            )
            ToolStatusIcon(call.status)
        }
        AnimatedVisibility(expanded && hasBody) {
            Row(Modifier.padding(start = 7.dp, bottom = 6.dp).height(IntrinsicSize.Min)) {
                Box(Modifier.width(1.dp).fillMaxHeight().background(CT.border))
                ToolCallDetails(call, pieces, terminals, Modifier.padding(start = 16.dp, top = 4.dp, bottom = 4.dp))
            }
        }
    }
}

@Composable
private fun ToolStatusIcon(status: String?) {
    when (status) {
        "in_progress" -> ChatSpinner(color = CT.iconInactive)
        "completed" -> Icon(Icons.Filled.Check, contentDescription = null, tint = CT.success, modifier = Modifier.size(13.dp))
        "failed" -> Icon(Icons.Filled.Close, contentDescription = null, tint = CT.danger, modifier = Modifier.size(13.dp))
        else -> Box(Modifier.padding(horizontal = 3.dp).size(6.dp).background(CT.iconInactive, CircleShape))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ToolCallDetails(
    call: AcpToolCall,
    pieces: List<ToolContentPiece>,
    terminals: Map<String, AcpTerminalOutput>,
    modifier: Modifier = Modifier,
) {
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (call.locations.isNotEmpty()) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                for (location in call.locations) {
                    Row(
                        Modifier.chatBorder(CT.border, 4.dp).padding(horizontal = 6.dp, vertical = 2.dp),
                        horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(Icons.Filled.Place, contentDescription = null, tint = CT.iconInactive, modifier = Modifier.size(10.dp))
                        Text(
                            location, style = CT.mono(CT.caption), color = CT.iconInactive,
                            maxLines = 1, overflow = TextOverflow.StartEllipsis,
                        )
                    }
                }
            }
        }
        val input = call.rawInput
        if (pieces.isEmpty() && input != null) ToolMonospaced(input.compactText, maxLines = 12)
        for (piece in pieces) {
            when (piece) {
                is ToolContentPiece.Text -> ToolMonospaced(piece.text, maxLines = 30)
                is ToolContentPiece.Unknown -> Text(piece.label, style = CT.font(CT.caption), color = CT.textTertiary)
                is ToolContentPiece.Diff -> DiffPreview(piece.path, ToolContentPiece.diffLines(piece.oldText, piece.newText))
                is ToolContentPiece.Terminal -> {
                    val output = terminals[piece.id]
                    if (output != null) {
                        ToolMonospaced(output.output + (output.exitCode?.let { "\n[退出码 $it]" } ?: ""), maxLines = 30)
                    } else {
                        Text("终端 ${piece.id}：等待输出…", style = CT.font(CT.caption), color = CT.textTertiary)
                    }
                }
            }
        }
    }
}

@Composable
private fun ToolMonospaced(text: String, maxLines: Int) {
    SelectionContainer {
        Text(
            text, style = CT.mono(CT.caption), color = CT.textPrimary, maxLines = maxLines, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.fillMaxWidth().background(CT.hover, RoundedCornerShape(4.dp)).padding(horizontal = 8.dp, vertical = 4.dp),
        )
    }
}

private fun kindIcon(kind: String?): ImageVector = when (kind) {
    "read" -> Icons.Filled.Description
    "edit" -> Icons.Filled.Edit
    "delete" -> Icons.Filled.Delete
    "move" -> Icons.AutoMirrored.Filled.ArrowForward
    "search" -> Icons.Filled.Search
    "execute" -> Icons.Filled.Terminal
    "think" -> Icons.Filled.Psychology
    "fetch" -> Icons.Filled.Language
    else -> Icons.Filled.Build
}

/** diff 块（桌面 DiffBlockView 回落形态）：标题条 + 行级 +/- 叠色。 */
@Composable
fun DiffPreview(path: String, lines: List<DiffLine>, modifier: Modifier = Modifier) {
    val shape = RoundedCornerShape(4.dp)
    Column(modifier.fillMaxWidth().clip(shape).chatBorder(CT.border, 4.dp)) {
        Text(
            "diff · $path", style = CT.mono(CT.caption), color = CT.iconInactive,
            maxLines = 1, overflow = TextOverflow.StartEllipsis,
            modifier = Modifier.fillMaxWidth().background(CT.hover).padding(horizontal = 8.dp, vertical = 4.dp),
        )
        Column(Modifier.horizontalScroll(rememberScrollState()).width(IntrinsicSize.Max).padding(vertical = 4.dp)) {
            for (line in lines.take(60)) {
                val tone = when (line.sign) {
                    '+' -> CT.success
                    '-' -> CT.danger
                    else -> null
                }
                Text(
                    "${line.sign} ${line.text}", style = CT.mono(CT.caption), color = tone ?: CT.textSecondary,
                    softWrap = false,
                    modifier = Modifier.fillMaxWidth().background(tone?.let(CT::statusBg) ?: Color.Transparent).padding(horizontal = 8.dp),
                )
            }
        }
    }
}
