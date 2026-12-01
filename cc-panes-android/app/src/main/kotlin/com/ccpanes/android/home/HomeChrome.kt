package com.ccpanes.android.home

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BackHand
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.DesktopAccessDisabled
import androidx.compose.material.icons.filled.KeyOff
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.ManageAccounts
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.filled.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.ComputerLink
import com.ccpanes.android.HomeStatus
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.LinkIssue
import com.ccpanes.android.mirror.tertiaryText
import com.ccpanes.core.design.DK

// 首页外壳：底部状态条、各 tab 右上角统一的「电脑」按钮、tab 顶栏。

/** 状态条数据 + 点按动作。 */
class HomeStatusContext(val status: HomeStatus, val tap: () -> Unit)

val HomeStatus.Level.color: Color
    @Composable get() = when (this) {
        HomeStatus.Level.Online -> DK.colors.green
        HomeStatus.Level.Connecting -> DK.colors.gray
        HomeStatus.Level.Warning -> DK.colors.orange
    }

/** 列表里一行提示（null = 正常）。 */
val ComputerLink.issue: LinkIssue?
    get() = when (val status = status) {
        ComputerLink.Status.Connecting -> null
        ComputerLink.Status.Online ->
            if (hostDown) LinkIssue("电脑端 CC-Panes 未运行", Icons.Filled.DesktopAccessDisabled) else null
        ComputerLink.Status.Offline -> LinkIssue("离线，正在重试", Icons.Filled.WifiOff)
        ComputerLink.Status.Unauthorized -> LinkIssue("令牌失效，请重新配对", Icons.Filled.KeyOff)
        ComputerLink.Status.NeedsLogin -> LinkIssue("需要登录", Icons.Filled.ManageAccounts)
        is ComputerLink.Status.Failed -> LinkIssue(status.message, Icons.Filled.Warning)
    }

/** 右上角「电脑」头像：显示器图标 + 连接状态点；点按打开电脑 / 设置面板。 */
@Composable
fun ComputerAvatarButton(level: HomeStatus.Level, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val accent = MaterialTheme.colorScheme.primary
    val levelLabel = level.label
    Box(
        modifier
            .padding(horizontal = 8.dp)
            .size(36.dp)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics {
                contentDescription = "电脑与设置"
                stateDescription = levelLabel
            },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(34.dp).background(accent.copy(alpha = 0.16f), CircleShape), Alignment.Center) {
            Icon(Icons.Filled.Computer, contentDescription = null, tint = accent, modifier = Modifier.size(18.dp))
        }
        Box(
            Modifier
                .align(Alignment.BottomEnd)
                .offset(x = 0.dp, y = 0.dp)
                .size(11.dp)
                .background(level.color, CircleShape)
                .border(2.dp, DK.canvas, CircleShape),
        )
    }
}

/** tab 根页的顶栏：左对齐大标题 + 右侧动作（最右是电脑按钮）。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeTopBar(title: String, modifier: Modifier = Modifier, actions: @Composable RowScope.() -> Unit = {}) {
    TopAppBar(
        title = { Text(title, style = IosText.title2.copy(fontWeight = FontWeight.Bold)) },
        actions = actions,
        colors = TopAppBarDefaults.topAppBarColors(containerColor = DK.canvas, scrolledContainerColor = DK.canvas),
        modifier = modifier,
    )
}

/**
 * 底部状态条（tab 栏上方）：状态点 · 电脑 / 在线台数 · 线路或异常原因 · 待审批胶囊。
 * 点按：异常 → 重连；有待审批 → 跳第一条；否则打开电脑面板。
 */
@Composable
fun HomeStatusBar(context: HomeStatusContext, modifier: Modifier = Modifier) {
    val status = context.status
    val hint = when {
        status.level == HomeStatus.Level.Warning -> "重新连接"
        status.pending > 0 -> "前往第一条待审批"
        else -> "打开电脑列表"
    }
    Box(modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)) {
        HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
        Row(
            Modifier
                .fillMaxWidth()
                .height(44.dp)
                .clickable(onClickLabel = hint, role = Role.Button, onClick = context.tap)
                .padding(horizontal = 16.dp)
                .semantics(mergeDescendants = true) {},
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            StatusDot(status.level)
            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    status.title, style = IosText.subheadline.copy(fontWeight = FontWeight.SemiBold),
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                status.detail?.let {
                    Text(
                        it, style = IosText.subheadline, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        color = if (status.level == HomeStatus.Level.Warning) DK.colors.orange else DK.colors.secondary,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                }
            }
            when {
                status.level == HomeStatus.Level.Warning -> Row(
                    horizontalArrangement = Arrangement.spacedBy(3.dp), verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Filled.Refresh, contentDescription = null, tint = DK.colors.orange, modifier = Modifier.size(14.dp))
                    Text("重连", color = DK.colors.orange, style = IosText.caption.copy(fontWeight = FontWeight.SemiBold))
                }
                status.pending > 0 -> Row(
                    Modifier.background(DK.colors.orange, CircleShape).padding(horizontal = 8.dp, vertical = 3.dp),
                    horizontalArrangement = Arrangement.spacedBy(3.dp), verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Filled.BackHand, contentDescription = null, tint = Color.White, modifier = Modifier.size(12.dp))
                    Text(
                        "${status.pending} 待审批", color = Color.White, maxLines = 1,
                        style = IosText.caption.copy(fontWeight = FontWeight.Bold, fontFeatureSettings = "tnum"),
                    )
                }
                else -> Icon(Icons.Filled.KeyboardArrowUp, contentDescription = null, tint = tertiaryText, modifier = Modifier.size(18.dp))
            }
        }
    }
}

@Composable
private fun StatusDot(level: HomeStatus.Level) {
    Box(Modifier.size(14.dp), Alignment.Center) {
        if (level == HomeStatus.Level.Connecting) {
            CircularProgressIndicator(Modifier.size(10.dp), strokeWidth = 1.5.dp)
        } else {
            Box(Modifier.size(14.dp).background(level.color.copy(alpha = 0.3f), CircleShape))
            Box(Modifier.size(8.dp).background(level.color, CircleShape))
        }
    }
}
