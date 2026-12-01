package com.ccpanes.chat.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material.icons.filled.SmartToy
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.chat.AcpHistoryEntry
import com.ccpanes.core.AcpChatPhase
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.AcpEngineStyle
import com.ccpanes.core.dateFromMillis
import com.ccpanes.core.design.CLIGlyph
import com.ccpanes.core.design.DK
import com.ccpanes.core.pathBasename
import com.ccpanes.core.shortRelative

// 「对话」tab / 新建对话页里只依赖对话模型的部件。列表的拼装（多台电脑合并、本机对话混排、导航、
// 选电脑 / 工作空间）需要 ConnectionHub，放在 `:app`；这里的行组件只接收普通参数。

/** 引擎徽标（品牌色圆角方块 + 图标）。 */
@Composable
fun EngineIcon(engineId: String, modifier: Modifier = Modifier, size: Dp = 40.dp) {
    CLIGlyph(tool = engineId, modifier = modifier, size = size)
}

/** 多电脑时标注所在电脑的小芯片。 */
@Composable
fun ChatComputerChip(name: String, modifier: Modifier = Modifier) {
    Text(
        name, fontSize = 11.sp, fontWeight = FontWeight.Medium, color = DK.colors.secondary, maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier.background(DK.inset, RoundedCornerShape(5.dp)).padding(horizontal = 5.dp, vertical = 1.dp),
    )
}

/**
 * 活会话一行：引擎徽标（右下角相位点）· 标题 · 相对时间；第二行来源图标 · 「引擎 · 目录 · 相位」· 待审批角标 / 生成中。
 * @param computer 多电脑时标注所在电脑；单台时传 null。
 */
@Composable
fun ChatSummaryRow(
    chat: AcpChatSummary,
    engines: List<AcpEngineInfo>,
    modifier: Modifier = Modifier,
    computer: String? = null,
) {
    val colors = DK.colors
    val phase = AcpChatPhase.of(chat.status)
    val pending = chat.pendingPermissions ?: 0
    val phaseColor = when {
        pending > 0 -> colors.orange
        phase == AcpChatPhase.Generating -> colors.blue
        phase == AcpChatPhase.Ready -> colors.green
        phase == AcpChatPhase.Starting -> colors.orange
        else -> colors.gray
    }
    val subtitle = buildList {
        add(AcpEngineStyle.label(chat.engineId, engines))
        chat.cwd?.let { add(pathBasename(it)) }
        if (phase != AcpChatPhase.Generating && phase != AcpChatPhase.Ready) add(phase.label)
    }.joinToString(" · ")
    val secondary = colors.secondary
    Row(
        modifier.fillMaxWidth().padding(vertical = 2.dp).semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            EngineIcon(chat.engineId)
            Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .offset(3.dp, 3.dp)
                    .size(10.dp)
                    .background(phaseColor, CircleShape)
                    .border(2.dp, DK.card, CircleShape),
            )
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    chat.displayTitle, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                shortRelative(dateFromMillis(chat.updatedAt))?.let { Text(it, fontSize = 12.sp, color = secondary, maxLines = 1) }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                if (computer != null) ChatComputerChip(computer)
                Icon(
                    when {
                        chat.isBot -> Icons.Filled.SmartToy
                        chat.isMobile -> Icons.Filled.Smartphone
                        else -> Icons.Filled.DesktopWindows
                    },
                    contentDescription = null, tint = secondary, modifier = Modifier.size(12.dp),
                )
                Text(subtitle, fontSize = 12.sp, color = secondary, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                if (pending > 0) {
                    Text(
                        "$pending 待审批", fontSize = 11.sp, fontWeight = FontWeight.Bold, color = Color.White, maxLines = 1,
                        modifier = Modifier.background(colors.orange, CircleShape).padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                } else if (phase == AcpChatPhase.Generating) {
                    Text("生成中", fontSize = 12.sp, fontWeight = FontWeight.SemiBold, color = colors.blue, maxLines = 1)
                }
            }
        }
    }
}

/** 落盘历史一行（点按续接由调用方加）：徽标（降饱和）· 标题 · 相对时间；第二行「引擎 · 目录」。 */
@Composable
fun HistoryRow(
    entry: AcpHistoryEntry,
    engines: List<AcpEngineInfo>,
    modifier: Modifier = Modifier,
    computer: String? = null,
) {
    val secondary = DK.colors.secondary
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        EngineIcon(entry.engineId, Modifier.alpha(0.55f))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    entry.title.ifEmpty { "未命名对话" }, fontSize = 17.sp, color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                shortRelative(entry.updatedDate)?.let { Text(it, fontSize = 12.sp, color = secondary, maxLines = 1) }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                if (computer != null) ChatComputerChip(computer)
                Text(
                    "${AcpEngineStyle.label(entry.engineId, engines)} · ${pathBasename(entry.cwd)}",
                    fontSize = 12.sp, color = secondary, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** 新建对话里的引擎顺序：已安装优先（与桌面 EnginePicker 同口径）。 */
fun sortedEngines(engines: List<AcpEngineInfo>): List<AcpEngineInfo> =
    engines.filter { it.available } + engines.filter { !it.available }

/** 新建对话的「引擎」一节里的一行：徽标 · 名称（不可用时带安装要求）· 选中对勾。不可用的引擎不可点。 */
@Composable
fun EngineChoiceRow(engine: AcpEngineInfo, selected: Boolean, modifier: Modifier = Modifier, onSelect: () -> Unit) {
    Row(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable(enabled = engine.available, role = Role.RadioButton, onClick = onSelect)
            .semantics { this.selected = selected }
            .alpha(if (engine.available) 1f else 0.5f)
            .padding(vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        EngineIcon(engine.id, size = 34.dp)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(engine.label, fontSize = 17.sp, color = MaterialTheme.colorScheme.onSurface)
            if (!engine.available) {
                Text(engine.requirement, fontSize = 12.sp, color = DK.colors.secondary, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
        if (selected) Icon(Icons.Filled.Check, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
        else Spacer(Modifier.size(24.dp))
    }
}

/** 新建对话的「引擎」一节：加载中占位 + 排好序的引擎行。 */
@Composable
fun EngineChoiceList(
    engines: List<AcpEngineInfo>,
    selectedId: String?,
    modifier: Modifier = Modifier,
    onSelect: (AcpEngineInfo) -> Unit,
) {
    Column(modifier.fillMaxWidth()) {
        if (engines.isEmpty()) Text("加载中…", fontSize = 15.sp, color = DK.colors.secondary, modifier = Modifier.padding(vertical = 8.dp))
        for (engine in sortedEngines(engines)) {
            EngineChoiceRow(engine, selected = engine.id == selectedId) { onSelect(engine) }
        }
    }
}
