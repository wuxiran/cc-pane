package com.ccpanes.android.mirror

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Cancel
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.core.design.DK
import java.time.Instant

// 本层（定时任务 / 启动 / 搜索 / 终端 tab）共用的小件。iOS 里它们散在 HomeComponents / HomeChrome / SettingsView，
// 外壳（各 tab 视图）直接复用这里的，不要再各写一份。

/** iOS 文字样式的对应字号（Dynamic Type 默认档）。 */
object IosText {
    val title2 = TextStyle(fontSize = 22.sp, lineHeight = 28.sp)
    val title3 = TextStyle(fontSize = 20.sp, lineHeight = 25.sp)
    val headline = TextStyle(fontSize = 17.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold)
    val body = TextStyle(fontSize = 17.sp, lineHeight = 22.sp)
    val subheadline = TextStyle(fontSize = 15.sp, lineHeight = 20.sp)
    val footnote = TextStyle(fontSize = 13.sp, lineHeight = 18.sp)
    val caption = TextStyle(fontSize = 12.sp, lineHeight = 16.sp)
    val caption2 = TextStyle(fontSize = 11.sp, lineHeight = 13.sp)
}

/** iOS `tertiaryLabel`：比次要文字再淡一档。 */
val tertiaryText: Color
    @Composable get() = DK.colors.secondary.copy(alpha = 0.3f)

/** iOS `separator`。 */
val separatorColor: Color
    @Composable get() = MaterialTheme.colorScheme.outline

/** CLI 名称显示：claude → Claude、codex → Codex，其余原样。 */
fun cliDisplayName(raw: String): String = when (raw.lowercase()) {
    "claude" -> "Claude"
    "codex" -> "Codex"
    else -> raw
}

/** 「同步于 N 秒前」。 */
fun syncAgoText(saved: Instant?, now: Instant = Instant.now()): String {
    saved ?: return "电脑镜像"
    val seconds = now.epochSecond - saved.epochSecond
    return when {
        seconds < 10 -> "同步于 刚刚"
        seconds < 60 -> "同步于 $seconds 秒前"
        seconds < 3600 -> "同步于 ${seconds / 60} 分钟前"
        else -> "同步于 ${seconds / 3600} 小时前"
    }
}

/** 图标 + 文字的半透明胶囊（项目「电脑在跑 / 手机打开」、工作空间 pills、陈旧提示）。 */
@Composable
fun StatusPill(text: String, modifier: Modifier = Modifier, icon: ImageVector? = null, color: Color = DK.colors.secondary) {
    Row(
        modifier.background(color.copy(alpha = 0.15f), CircleShape).padding(horizontal = 7.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(12.dp))
        Text(text, color = color, style = IosText.caption2.copy(fontWeight = FontWeight.SemiBold), maxLines = 1)
    }
}

/** 电脑芯片（多电脑时行内标注所属电脑）。 */
@Composable
fun ComputerChip(name: String, modifier: Modifier = Modifier, online: Boolean = true) {
    val color = if (online) DK.colors.secondary else DK.colors.orange
    Row(
        modifier
            .widthIn(max = 130.dp)
            .background(DK.colors.gray.copy(alpha = 0.12f), CircleShape)
            .padding(horizontal = 6.dp, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Filled.Computer, contentDescription = null, tint = color, modifier = Modifier.size(11.dp))
        Text(
            name, color = color, style = IosText.caption2.copy(fontWeight = FontWeight.Medium),
            maxLines = 1, overflow = TextOverflow.MiddleEllipsis,
        )
    }
}

/** 某台电脑的状态说明（列表里一台电脑不可用时的一行）。iOS `ComputerLink.issue` 的结果由外壳算好传入。 */
data class LinkIssue(val message: String, val icon: ImageVector = Icons.Filled.WifiOff)

@Composable
fun LinkIssueRow(name: String, message: String, modifier: Modifier = Modifier, icon: ImageVector = Icons.Filled.WifiOff) {
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, contentDescription = null, tint = DK.colors.orange, modifier = Modifier.size(16.dp))
        Text("$name：$message", color = DK.colors.secondary, style = IosText.footnote)
    }
}

/**
 * 电脑连接状态的展示口径（iOS `ComputerLink.Status` 里界面用到的部分）：外壳把自己的状态映射成它。
 * null = 已暂停（灰点）。
 */
data class LinkDot(val tone: Tone, val label: String) {
    enum class Tone { Connecting, Online, Offline, Warning, Paused }

    companion object {
        val online = LinkDot(Tone.Online, "在线")
        val offline = LinkDot(Tone.Offline, "离线")
        val connecting = LinkDot(Tone.Connecting, "连接中")

        /** 令牌失效 / 需要登录。 */
        fun warning(label: String) = LinkDot(Tone.Warning, label)
    }
}

/** 状态点：连接中转圈，在线绿、离线 / 失败红、令牌失效 / 需登录橙、暂停灰。 */
@Composable
fun LinkStatusDot(status: LinkDot?, modifier: Modifier = Modifier) {
    val label = status?.label ?: "已暂停"
    Box(modifier.size(10.dp).semantics { contentDescription = label }, contentAlignment = Alignment.Center) {
        if (status?.tone == LinkDot.Tone.Connecting) {
            CircularProgressIndicator(Modifier.size(10.dp), strokeWidth = 1.5.dp)
        } else {
            val color = when (status?.tone) {
                LinkDot.Tone.Online -> DK.colors.green
                LinkDot.Tone.Offline -> DK.colors.red
                LinkDot.Tone.Warning -> DK.colors.orange
                else -> DK.colors.gray
            }
            Box(Modifier.size(10.dp).background(color, CircleShape))
        }
    }
}

/** iOS `ContentUnavailableView`：居中的图标 + 标题 + 说明。 */
@Composable
fun UnavailableView(title: String, icon: ImageVector, modifier: Modifier = Modifier, description: String? = null) {
    Box(modifier.fillMaxWidth().then(Modifier.fillMaxHeight()).padding(32.dp), contentAlignment = Alignment.Center) {
        Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(icon, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(48.dp))
            Text(title, style = IosText.title3.copy(fontWeight = FontWeight.Bold), textAlign = TextAlign.Center)
            if (description != null) {
                Text(description, color = DK.colors.secondary, style = IosText.subheadline, textAlign = TextAlign.Center)
            }
        }
    }
}

/** iOS 搜索框的对应：凹陷底圆角条 + 放大镜 + 清除按钮。 */
@Composable
fun SearchField(
    query: String,
    onQueryChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
) {
    val textColor = MaterialTheme.colorScheme.onSurface
    androidx.compose.foundation.text.BasicTextField(
        value = query,
        onValueChange = onQueryChange,
        singleLine = true,
        textStyle = IosText.body.copy(color = textColor),
        cursorBrush = androidx.compose.ui.graphics.SolidColor(MaterialTheme.colorScheme.primary),
        keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(
            imeAction = androidx.compose.ui.text.input.ImeAction.Search,
        ),
        modifier = modifier,
        decorationBox = { inner ->
            Row(
                Modifier
                    .background(DK.inset, androidx.compose.foundation.shape.RoundedCornerShape(10.dp))
                    .padding(horizontal = 8.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Filled.Search, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(18.dp))
                Box(Modifier.weight(1f)) {
                    if (query.isEmpty()) Text(placeholder, color = DK.colors.secondary, style = IosText.body, maxLines = 1)
                    inner()
                }
                if (query.isNotEmpty()) {
                    Icon(
                        Icons.Filled.Cancel, contentDescription = "清除", tint = DK.colors.secondary,
                        modifier = Modifier.size(18.dp).clickable { onQueryChange("") },
                    )
                }
            }
        },
    )
}
