package com.ccpanes.chat.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Speed
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.DropdownMenu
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ccpanes.chat.AcpUsage
import com.ccpanes.chat.ChatPickerGroup
import com.ccpanes.chat.ChatSessionControls
import com.ccpanes.core.AcpEngineStyle
import com.ccpanes.core.design.CLIGlyph
import kotlin.math.roundToInt

// 输入区底栏的紧凑选择器（对齐桌面 HeaderSelect / ChatModelPicker / ChatAddMenu 的下拉）：
// 触发器 = 30dp 高的 ghost 小按钮（图标 + 当前值 + ⌄）；弹出 = 浮层底的小菜单（名称 + 说明 + ✓）。

typealias ChatPickerApply = (ChatPickerGroup.Target, String) -> Unit

/** [ChatPickerGroup.symbol] 语义名 → 图标。 */
fun chatPickerIcon(symbol: String): ImageVector = when (symbol) {
    "sliders" -> Icons.Filled.Tune
    "cpu" -> Icons.Filled.Memory
    "brain" -> Icons.Filled.Psychology
    "gauge" -> Icons.Filled.Speed
    else -> Icons.Filled.Settings
}

// region 触发器

/** 底栏 ghost 小按钮的外观（桌面 `h-7 rounded-md px-2 text-xs text-secondary`）。 */
@Composable
fun ChatChipLabel(
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    text: String? = null,
    chevron: Boolean = true,
    active: Boolean = false,
) {
    val tint = if (active) CT.textPrimary else CT.textSecondary
    Row(
        modifier
            .height(30.dp)
            .background(if (active) CT.hover else Color.Transparent, RoundedCornerShape(6.dp))
            .padding(horizontal = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) Icon(icon, contentDescription = null, tint = tint.copy(alpha = 0.8f), modifier = Modifier.size(13.dp))
        if (text != null) Text(text, style = CT.font(CT.small), color = tint, maxLines = 1, softWrap = false)
        if (chevron) {
            Icon(Icons.Filled.KeyboardArrowDown, contentDescription = null, tint = tint.copy(alpha = 0.7f), modifier = Modifier.size(12.dp))
        }
    }
}

/** 圆形 ghost 图标按钮外观（「+」/「⋯」：桌面 `h-8 w-8 rounded-full`）。 */
@Composable
fun ChatCircleIcon(icon: ImageVector, modifier: Modifier = Modifier, active: Boolean = false, dim: Boolean = false) {
    Box(
        modifier.size(32.dp).alpha(if (dim) 0.5f else 1f).background(if (active) CT.hover else Color.Transparent, CircleShape),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = null, tint = if (active) CT.textPrimary else CT.textSecondary, modifier = Modifier.size(18.dp))
    }
}

// endregion

// region 浮层列表

/**
 * 浮层（iOS 的 `chatPopover`）：overlay 底、圆角 12 的下拉菜单，锚在调用处所在的 Box 上。
 * 内容超高时整体可滚动。
 */
@Composable
fun ChatPopover(
    expanded: Boolean,
    onDismiss: () -> Unit,
    width: Dp,
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        modifier = modifier.width(width),
        shape = RoundedCornerShape(12.dp),
        containerColor = CT.overlay,
        border = BorderStroke(1.dp, CT.border),
    ) {
        Column(Modifier.padding(horizontal = 6.dp), content = content)
    }
}

/** 浮层里的一行：名称 13 + 说明 11（tertiary）+ 右侧 ✓。 */
@Composable
fun ChatPopoverRow(
    title: String,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    detail: String? = null,
    checked: Boolean = false,
    tint: Color? = null,
    disabled: Boolean = false,
    onClick: () -> Unit,
) {
    Row(
        modifier
            .fillMaxWidth()
            .alpha(if (disabled) 0.5f else 1f)
            .clip(RoundedCornerShape(8.dp))
            .clickable(enabled = !disabled, role = Role.Button, onClick = onClick)
            .semantics { selected = checked }
            .padding(horizontal = 8.dp, vertical = 9.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, tint = tint ?: CT.textSecondary, modifier = Modifier.padding(top = 1.dp).size(16.dp))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = CT.font(CT.row), color = tint ?: CT.textPrimary)
            if (!detail.isNullOrEmpty()) Text(detail, style = CT.font(CT.caption), color = CT.textTertiary)
        }
        if (checked) {
            Icon(Icons.Filled.Check, contentDescription = null, tint = CT.textSecondary, modifier = Modifier.padding(top = 2.dp).size(14.dp))
        }
    }
}

/** 分组标题（桌面 DropdownMenuLabel：12px tertiary）。 */
@Composable
fun ChatPopoverHeader(title: String, modifier: Modifier = Modifier) {
    Text(
        title, style = CT.font(CT.small), color = CT.textTertiary,
        modifier = modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, top = 6.dp, bottom = 2.dp),
    )
}

/** 一个分组的全部选项。 */
@Composable
fun ChatGroupRows(
    group: ChatPickerGroup,
    modifier: Modifier = Modifier,
    showHeader: Boolean = true,
    disabled: Boolean = false,
    pick: (String) -> Unit,
) {
    Column(modifier) {
        if (showHeader) ChatPopoverHeader(group.title)
        for (choice in group.choices) {
            ChatPopoverRow(
                title = choice.name, detail = choice.description, checked = choice.id == group.current, disabled = disabled,
            ) { pick(choice.id) }
        }
    }
}

// endregion

// region 选择器

/** 单个配置项下拉（桌面 HeaderSelect）。 */
@Composable
fun ChatSelectButton(group: ChatPickerGroup, modifier: Modifier = Modifier, disabled: Boolean = false, apply: ChatPickerApply) {
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        ChatChipLabel(
            Modifier
                .clip(RoundedCornerShape(6.dp))
                .clickable(enabled = !disabled, role = Role.DropdownList) { open = true }
                .semantics { contentDescription = "${group.title}：${group.currentName ?: "未选择"}" },
            icon = chatPickerIcon(group.symbol), text = group.currentName ?: group.title, active = open,
        )
        ChatPopover(open, { open = false }, width = 260.dp) {
            ChatGroupRows(group, disabled = disabled) { value ->
                open = false
                if (value != group.current) apply(group.target, value)
            }
        }
    }
}

/**
 * 合并模型选择器（桌面 ChatModelPicker）：触发器 = 引擎图标 + 「模型 · 档位 · 权限模式」；
 * 弹出 = 「模型」列表 + 右列「推理」档位（窄屏改为上下排）+ 底部「权限模式」；只有一类时只显示那一节。
 */
@Composable
fun ChatModelButton(
    engineId: String,
    controls: ChatSessionControls,
    modifier: Modifier = Modifier,
    disabled: Boolean = false,
    apply: ChatPickerApply,
) {
    val metrics = LocalChatMetrics.current
    var open by remember { mutableStateOf(false) }

    fun pick(group: ChatPickerGroup, value: String) {
        open = false
        if (value != group.current) apply(group.target, value)
    }

    Box(modifier) {
        ChatChipLabel(
            Modifier
                .clip(RoundedCornerShape(6.dp))
                .clickable(enabled = !disabled, role = Role.DropdownList) { open = true }
                .semantics { contentDescription = "模型与权限模式：${controls.pickerLabel ?: "默认"}" },
            icon = CLIGlyph.engineIcon(engineId), text = controls.pickerLabel ?: AcpEngineStyle.label(engineId), active = open,
        )
        val model = controls.model
        val effort = controls.effort?.copy(title = "推理")
        val columns = !metrics.narrow && effort != null && model != null
        ChatPopover(open, { open = false }, width = if (columns) 420.dp else 280.dp) {
            if (columns) {
                Row(Modifier.height(IntrinsicSize.Min)) {
                    ChatGroupRows(model, Modifier.weight(1f), disabled = disabled) { pick(model, it) }
                    Box(Modifier.padding(horizontal = 6.dp).width(1.dp).fillMaxHeight().background(CT.border))
                    ChatGroupRows(effort, Modifier.width(150.dp), disabled = disabled) { pick(controls.effort, it) }
                }
            } else {
                if (model != null) ChatGroupRows(model, disabled = disabled) { pick(model, it) }
                if (effort != null) {
                    if (model != null) Spacer(Modifier.height(4.dp))
                    ChatGroupRows(effort, disabled = disabled) { pick(controls.effort, it) }
                }
            }
            controls.mode?.let { mode ->
                // 桌面把模式放在选择器底部（footer）；这里直接列出，免得浮层里再套浮层
                if (model != null || effort != null) ChatDivider(Modifier.padding(vertical = 6.dp))
                ChatGroupRows(mode, disabled = disabled) { pick(mode, it) }
            }
        }
    }
}

/** 「⋯」：底栏放不下的控件收在这里（每个分组一段）。 */
@Composable
fun ChatOverflowButton(
    groups: List<ChatPickerGroup>,
    modifier: Modifier = Modifier,
    disabled: Boolean = false,
    apply: ChatPickerApply,
) {
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        ChatCircleIcon(
            Icons.Filled.MoreHoriz,
            Modifier
                .clip(CircleShape)
                .clickable(enabled = !disabled, role = Role.DropdownList) { open = true }
                .semantics { contentDescription = "更多会话选项" },
            active = open,
        )
        ChatPopover(open, { open = false }, width = 280.dp) {
            groups.forEachIndexed { index, group ->
                if (index > 0) ChatDivider(Modifier.padding(vertical = 4.dp))
                ChatGroupRows(group, disabled = disabled) { value ->
                    open = false
                    if (value != group.current) apply(group.target, value)
                }
            }
        }
    }
}

/** 上下文用量环（桌面 ContextUsageRing）：14dp 环 + 百分比；≥70% 警示、≥90% 危险。 */
@Composable
fun ChatUsageRing(usage: AcpUsage, modifier: Modifier = Modifier) {
    val fraction = usage.fraction.toFloat()
    val tone = if (fraction >= 0.9f) CT.danger else if (fraction >= 0.7f) CT.warning else CT.accent
    Row(
        modifier.height(28.dp).padding(horizontal = 4.dp).clearAndSetSemantics {
            contentDescription = "上下文已用 ${(fraction * 100).toInt()}%"
        },
        horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Canvas(Modifier.size(14.dp)) {
            val stroke = 2.dp.toPx()
            val inset = stroke / 2
            val arcSize = Size(size.width - stroke, size.height - stroke)
            drawArc(tone.copy(alpha = 0.2f), 0f, 360f, useCenter = false, topLeft = Offset(inset, inset), size = arcSize, style = Stroke(stroke))
            drawArc(
                tone, -90f, 360f * fraction, useCenter = false, topLeft = Offset(inset, inset), size = arcSize,
                style = Stroke(stroke, cap = StrokeCap.Round),
            )
        }
        Text("${(fraction * 100).roundToInt()}%", style = CT.font(CT.caption).copy(fontFeatureSettings = "tnum"), color = tone)
    }
}

// endregion
