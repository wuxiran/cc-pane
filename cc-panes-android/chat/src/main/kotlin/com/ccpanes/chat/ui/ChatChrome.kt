package com.ccpanes.chat.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.chat.ChatHeaderStatus
import com.ccpanes.chat.ChatPaths
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.AcpEngineStyle
import com.ccpanes.core.design.CLIGlyph

// 对话面板的外框件：会话栏身份区（桌面 ChatSessionHeader 左半）、空会话首屏（桌面 CompactStartPage 问话）、
// 会话已结束条、回合尾部 meta 行、生成中状态行。

@Composable
internal fun ChatHeaderStatus.color(): Color = when (tone) {
    ChatHeaderStatus.Tone.Ok -> CT.success
    ChatHeaderStatus.Tone.Busy -> CT.accent
    ChatHeaderStatus.Tone.Warn -> CT.warning
    ChatHeaderStatus.Tone.Idle -> CT.iconInactive
    ChatHeaderStatus.Tone.Error -> CT.danger
}

/** 小号转圈（iOS `ProgressView().controlSize(.mini)`）。 */
@Composable
fun ChatSpinner(modifier: Modifier = Modifier, size: Dp = 12.dp, color: Color = CT.textTertiary) {
    CircularProgressIndicator(modifier.size(size), color = color, strokeWidth = 1.5.dp)
}

/** 会话栏左侧：引擎图标 · 引擎名（13 medium）· 工作目录 chip · 状态。窄屏收掉目录与状态文案。 */
@Composable
fun ChatSessionHeaderIdentity(
    engineId: String,
    cwd: String?,
    status: ChatHeaderStatus,
    modifier: Modifier = Modifier,
    narrow: Boolean = false,
    engines: List<AcpEngineInfo> = emptyList(),
) {
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(
            CLIGlyph.engineIcon(engineId), contentDescription = null, tint = CT.textSecondary,
            modifier = Modifier.size(16.dp),
        )
        Text(
            AcpEngineStyle.label(engineId, engines),
            style = CT.font(CT.row, FontWeight.Medium), color = CT.textPrimary, maxLines = 1,
        )
        if (!cwd.isNullOrEmpty() && !narrow) {
            Row(
                Modifier.semantics { contentDescription = "工作目录 $cwd" },
                horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Filled.Layers, contentDescription = null, tint = CT.textTertiary, modifier = Modifier.size(11.dp))
                Text(
                    ChatPaths.baseName(cwd), style = CT.font(CT.caption), color = CT.textTertiary,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (status.tone == ChatHeaderStatus.Tone.Busy) {
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                ChatSpinner()
                val text = status.text
                if (!narrow && text != null) Text(text, style = CT.font(CT.small), color = CT.textTertiary, maxLines = 1)
            }
        } else {
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(6.dp).background(status.color(), CircleShape))
                status.text?.let { Text(it, style = CT.font(CT.small), color = CT.textTertiary, maxLines = 1) }
            }
        }
    }
}

/** 会话栏右侧的 ghost 图标按钮外观（桌面 32×32，图标 14）。点击由调用方加。 */
@Composable
fun ChatHeaderIcon(icon: ImageVector, contentDescription: String?, modifier: Modifier = Modifier) {
    Box(modifier.size(40.dp), contentAlignment = Alignment.Center) {
        Icon(icon, contentDescription = contentDescription, tint = CT.textSecondary, modifier = Modifier.size(18.dp))
    }
}

/**
 * 空会话首屏（桌面 CompactStartPage 的问话区）：logo + 「你想在 <项目> 中构建什么？」。
 * @param logo App 图标（`:chat` 没有图片资源，由 `:app` 传入）；不传用引擎徽标。
 */
@Composable
fun ChatStartHero(
    engineId: String,
    cwd: String?,
    modifier: Modifier = Modifier,
    logo: (@Composable () -> Unit)? = null,
) {
    Column(
        modifier.fillMaxWidth().padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (logo != null) logo() else CLIGlyph(tool = engineId, size = 36.dp)
        if (!cwd.isNullOrEmpty()) {
            Text(
                buildAnnotatedString {
                    append("你想在 ")
                    withStyle(SpanStyle(textDecoration = TextDecoration.Underline, color = CT.textPrimary)) {
                        append(ChatPaths.baseName(cwd))
                    }
                    append(" 中构建什么？")
                },
                fontSize = 17.sp, color = CT.textPrimary, textAlign = TextAlign.Center,
                modifier = Modifier.semantics { contentDescription = "你想在 ${ChatPaths.baseName(cwd)} 中构建什么？$cwd" },
            )
        } else {
            Text("${AcpEngineStyle.label(engineId)} 已就绪", fontSize = 17.sp, color = CT.textPrimary)
        }
    }
}

/** 会话已结束（桌面：虚线框 + 「会话已结束」，代替输入区）。 */
@Composable
fun ChatEndedBar(modifier: Modifier = Modifier) {
    val border = CT.border
    Box(
        modifier
            .fillMaxWidth()
            .background(CT.inputBg, RoundedCornerShape(12.dp))
            .drawBehind {
                drawRoundRect(
                    border, cornerRadius = CornerRadius(12.dp.toPx()),
                    style = Stroke(1.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 3.dp.toPx()))),
                )
            }
            .padding(vertical = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text("会话已结束", style = CT.font(CT.small), color = CT.textTertiary)
    }
}

/** 助手回合尾部的 meta 行：复制本轮回复（桌面 `agent-chat-turn-meta`）。 */
@Composable
fun ChatTurnMeta(text: String, modifier: Modifier = Modifier) {
    CopyButton(text = text, label = "复制", iconSize = 14, boxSize = 28, modifier = modifier)
}

/** 生成中状态行（桌面 ChatTurnView：spinner +「正在生成…」12px tertiary）。 */
@Composable
fun GeneratingIndicator(modifier: Modifier = Modifier, text: String = "正在生成…") {
    Row(
        modifier.semantics(mergeDescendants = true) { contentDescription = "生成中" },
        horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        ChatSpinner()
        Text(text, style = CT.font(CT.small), color = CT.textTertiary)
    }
}

/** 1dp 分隔线。 */
@Composable
internal fun ChatDivider(modifier: Modifier = Modifier) {
    Box(modifier.fillMaxWidth().height(1.dp).background(CT.border))
}

/** 给 `border` 用的 1dp 描边 + 圆角。 */
internal fun Modifier.chatBorder(color: Color, radius: Dp): Modifier = border(1.dp, color, RoundedCornerShape(radius))
