package com.ccpanes.android.automations

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.separatorColor
import com.ccpanes.android.mirror.tertiaryText
import com.ccpanes.core.design.DK

/**
 * 任务详情（桌面 `AutomationDetail.tsx`）：头部（日程 / 启用开关 / 立即运行 / 编辑）+ 气泡形式的 Prompt
 * + 引擎 / 工作空间 / 目录标签 + 运行历史时间线。
 * 与桌面的差异：没有「删除」——远程端只开放可逆的停用，删除留在电脑端。
 *
 * @param compact 手机把操作放进顶栏，详情头部只留标题与开关。
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AutomationDetailView(
    def: AutomationDef,
    engineLabel: String,
    workspaceName: String,
    runs: List<AutomationRun>,
    onToggleEnabled: (Boolean) -> Unit,
    onRunNow: () -> Unit,
    onEdit: () -> Unit,
    modifier: Modifier = Modifier,
    compact: Boolean = false,
) {
    val schedule = AutomationSchedule.describe(def.schedule)
    val next = if (def.enabled) "下次运行 ${AutomationSchedule.describeNextRun(def.nextRunAt)}" else "已暂停"
    Column(modifier.fillMaxSize().testTag("automation.detail")) {
        // 桌面是 flex-wrap：宽时标题与操作同一行，窄时操作换到第二行
        FlowRow(
            Modifier.fillMaxWidth().padding(start = 24.dp, end = 16.dp, top = 14.dp, bottom = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
            itemVerticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(def.name, style = IosText.title3.copy(fontWeight = FontWeight.SemiBold), maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text("$schedule · $next", color = DK.colors.secondary, style = IosText.subheadline, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("启用", style = IosText.body)
                Switch(def.enabled, onToggleEnabled, modifier = Modifier.testTag("automation.enabled"))
            }
            if (!compact) {
                OutlinedButton(onClick = onRunNow, modifier = Modifier.testTag("automation.runNow")) {
                    Icon(Icons.Filled.PlayArrow, contentDescription = null, modifier = Modifier.size(18.dp))
                    Text("立即运行", modifier = Modifier.padding(start = 4.dp))
                }
                TextButton(onClick = onEdit, modifier = Modifier.testTag("automation.edit")) {
                    Icon(Icons.Filled.Edit, contentDescription = null, modifier = Modifier.size(18.dp))
                    Text("编辑", modifier = Modifier.padding(start = 4.dp))
                }
            }
        }
        HorizontalDivider(thickness = 0.5.dp, color = separatorColor)
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(28.dp),
        ) {
            // Prompt 气泡 + 标签（右对齐）
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                SelectionContainer {
                    Text(
                        def.prompt, style = IosText.body.copy(lineHeight = 26.sp),
                        modifier = Modifier
                            .widthIn(max = 560.dp)
                            .background(DK.inset, RoundedCornerShape(18.dp))
                            .padding(horizontal = 18.dp, vertical = 12.dp),
                    )
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Chip(engineLabel)
                    if (workspaceName.isNotEmpty()) Chip(workspaceName, accent = true)
                    Chip(def.cwd.ifEmpty { "—" }, icon = Icons.Filled.Folder)
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("运行历史", color = DK.colors.secondary, style = IosText.subheadline.copy(fontWeight = FontWeight.Medium))
                if (runs.isEmpty()) {
                    Text(
                        "到点后会在这里出现运行记录；也可以点「立即运行」先试一次。",
                        color = tertiaryText, style = IosText.footnote, textAlign = TextAlign.Center,
                        modifier = Modifier
                            .fillMaxWidth()
                            .dashedBorder(separatorColor, 12.dp)
                            .padding(horizontal = 12.dp, vertical = 18.dp),
                    )
                } else {
                    Column {
                        runs.forEachIndexed { index, run -> RunRow(run, last = index == runs.lastIndex) }
                    }
                }
            }
            Text(
                "远程只能停用任务（随时可再启用）；删除请在电脑端的「定时任务」里操作。",
                color = tertiaryText, style = IosText.footnote,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun RunRow(run: AutomationRun, last: Boolean) {
    Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Column(Modifier.width(10.dp).fillMaxHeight(), horizontalAlignment = Alignment.CenterHorizontally) {
            Box(Modifier.padding(top = 4.dp).size(10.dp).background(run.tone.color, CircleShape))
            if (!last) Box(Modifier.width(1.dp).weight(1f).background(separatorColor))
        }
        Column(Modifier.weight(1f).padding(bottom = if (last) 0.dp else 16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    run.label, style = IosText.footnote.copy(fontWeight = FontWeight.Medium),
                    color = if (run.tone == AutomationRun.Tone.Danger) DK.colors.red else MaterialTheme.colorScheme.onSurface,
                )
                Text(AutomationSchedule.formatMillis(run.startedAt), color = tertiaryText, style = IosText.footnote)
                run.durationSeconds?.let { Text("耗时 $it 秒", color = tertiaryText, style = IosText.footnote) }
                run.stopReason?.let { Text(it, color = DK.colors.secondary, style = IosText.footnote) }
            }
            run.detail?.let { detail ->
                SelectionContainer { Text(detail, color = DK.colors.secondary, style = IosText.footnote) }
            }
        }
    }
}

internal val AutomationRun.Tone.color: Color
    @Composable get() = when (this) {
        AutomationRun.Tone.Success -> DK.colors.green
        AutomationRun.Tone.Danger -> DK.colors.red
        AutomationRun.Tone.Muted -> tertiaryText
    }

/** 胶囊标签。 */
@Composable
private fun Chip(text: String, icon: ImageVector? = null, accent: Boolean = false) {
    val color = if (accent) MaterialTheme.colorScheme.primary else DK.colors.secondary
    Row(
        Modifier.border(1.dp, separatorColor, CircleShape).padding(horizontal = 8.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(11.dp))
        Text(text, color = color, style = IosText.caption, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
    }
}

/** 虚线圆角描边（空态框 / 模板卡）。 */
internal fun Modifier.dashedBorder(color: Color, radius: Dp, dash: Dp = 5.dp): Modifier =
    clip(RoundedCornerShape(radius)).drawBehind {
        val stroke = 1.dp.toPx()
        drawRoundRect(
            color = color,
            topLeft = androidx.compose.ui.geometry.Offset(stroke / 2, stroke / 2),
            size = androidx.compose.ui.geometry.Size(size.width - stroke, size.height - stroke),
            cornerRadius = CornerRadius(radius.toPx()),
            style = Stroke(width = stroke, pathEffect = PathEffect.dashPathEffect(floatArrayOf(dash.toPx(), dash.toPx()))),
        )
    }
