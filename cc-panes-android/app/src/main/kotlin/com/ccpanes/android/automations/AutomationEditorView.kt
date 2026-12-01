package com.ccpanes.android.automations

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Remove
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.separatorColor
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.Workspace
import com.ccpanes.core.design.DK
import com.ccpanes.core.pathBasename
import java.util.Locale

private const val customTag = "__custom__"

/**
 * 编辑表单（桌面 `AutomationEditor.tsx`）：名称 → Prompt（大输入框）→ 日程 / 引擎 → 工作空间与目录 → 高级。
 * 目录：选了工作空间就从其项目里挑，也可「自定义目录…」手填电脑上的绝对路径（手机没有电脑的文件浏览）。
 * 自带顶栏（取消 / 标题 / 保存），放进底部 sheet 或整页都可以。
 */
@Composable
fun AutomationEditorView(
    draft: AutomationDraft,
    onDraftChange: (AutomationDraft) -> Unit,
    engines: List<AcpEngineInfo>,
    workspaces: List<Workspace>,
    saving: Boolean,
    onCancel: () -> Unit,
    onSave: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val projects = workspaces.firstOrNull { it.name == draft.workspaceName }?.projects ?: emptyList()
    var customCwd by remember {
        mutableStateOf(draft.cwd.isNotEmpty() && projects.isNotEmpty() && projects.none { it.path == draft.cwd })
    }
    val schedule = draft.schedule

    Column(modifier.fillMaxWidth().testTag("automation.editor")) {
        Box(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
            TextButton(onClick = onCancel, modifier = Modifier.align(Alignment.CenterStart)) { Text("取消") }
            Text(if (draft.id.isEmpty()) "新建任务" else "编辑任务", style = IosText.headline, modifier = Modifier.align(Alignment.Center))
            Box(Modifier.align(Alignment.CenterEnd)) {
                if (saving) {
                    CircularProgressIndicator(Modifier.padding(end = 16.dp).size(20.dp), strokeWidth = 2.dp)
                } else {
                    TextButton(onClick = onSave, enabled = draft.canSave, modifier = Modifier.testTag("automation.editor.save")) {
                        Text("保存", fontWeight = FontWeight.SemiBold)
                    }
                }
            }
        }
        Column(
            Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .imePadding()
                .padding(start = DK.gutter, end = DK.gutter, top = 4.dp, bottom = 32.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            FormSection("名称") {
                PlainTextField(
                    draft.name, { onDraftChange(draft.copy(name = it)) }, placeholder = "名称",
                    modifier = Modifier.rowPadding().testTag("automation.editor.name"),
                )
            }
            FormSection("Prompt") {
                PlainTextField(
                    draft.prompt, { onDraftChange(draft.copy(prompt = it)) },
                    placeholder = "描述 Agent 每次运行要做什么，越具体越好。",
                    singleLine = false, minLines = 6, maxLines = 14,
                    modifier = Modifier.rowPadding().testTag("automation.editor.prompt"),
                )
            }
            FormSection("日程") {
                PickerRow(
                    "日程", AutomationSchedule.Preset.entries.map { PickerOption(it, it.label) }, schedule.preset,
                ) { onDraftChange(draft.copy(schedule = schedule.copy(preset = it))) }
                if (schedule.preset == AutomationSchedule.Preset.Weekly) {
                    RowDivider()
                    PickerRow(
                        "星期", (0..6).map { PickerOption(it, AutomationSchedule.weekdayLabels[it]) }, schedule.weekday,
                    ) { onDraftChange(draft.copy(schedule = schedule.copy(weekday = it))) }
                }
                if (schedule.preset != AutomationSchedule.Preset.Hourly && schedule.preset != AutomationSchedule.Preset.Custom) {
                    RowDivider()
                    TimeRow(schedule.time) { onDraftChange(draft.copy(schedule = schedule.copy(time = it))) }
                }
                if (schedule.preset == AutomationSchedule.Preset.Custom) {
                    RowDivider()
                    PlainTextField(
                        schedule.cron, { onDraftChange(draft.copy(schedule = schedule.copy(cron = it))) },
                        placeholder = "Cron 表达式（分 时 日 月 周）", monospace = true, modifier = Modifier.rowPadding(),
                    )
                }
                RowDivider()
                val engineOptions = buildList {
                    if (engines.isEmpty()) add(PickerOption(draft.engineId, draft.engineId.ifEmpty { "—" }))
                    for (engine in engines) {
                        add(PickerOption(engine.id, if (engine.available) engine.label else "${engine.label}（未安装）", engine.available))
                    }
                }
                PickerRow("Agent 引擎", engineOptions, draft.engineId) { onDraftChange(draft.copy(engineId = it)) }
            }
            FormSection("运行位置") {
                val workspaceOptions = listOf(PickerOption("", "不归属工作空间（手填目录）")) +
                    workspaces.map { PickerOption(it.name, it.alias ?: it.name) }
                PickerRow("所属工作空间", workspaceOptions, draft.workspaceName) { next ->
                    val first = workspaces.firstOrNull { it.name == next }?.projects?.firstOrNull()
                    if (first != null) {
                        customCwd = false
                        onDraftChange(draft.copy(workspaceName = next, cwd = first.path))
                    } else {
                        onDraftChange(draft.copy(workspaceName = next))
                    }
                }
                RowDivider()
                if (draft.workspaceName.isNotEmpty() && projects.isNotEmpty() && !customCwd) {
                    val cwdOptions = projects.map { PickerOption(it.path, it.alias ?: pathBasename(it.path)) } +
                        PickerOption(customTag, "自定义目录…")
                    PickerRow("工作目录", cwdOptions, if (projects.any { it.path == draft.cwd }) draft.cwd else customTag) { next ->
                        if (next == customTag) customCwd = true else onDraftChange(draft.copy(cwd = next))
                    }
                    Text(
                        draft.cwd, color = DK.colors.secondary, style = IosText.caption, maxLines = 1,
                        overflow = TextOverflow.MiddleEllipsis,
                        modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 10.dp),
                    )
                } else {
                    PlainTextField(
                        draft.cwd, { onDraftChange(draft.copy(cwd = it)) }, placeholder = "工作目录（电脑上的绝对路径）",
                        monospace = true, modifier = Modifier.rowPadding(),
                    )
                }
            }
            FormSection("高级", footer = "到点时电脑休眠 / 未运行，超过宽限才醒来的那一次记为「已错过」。") {
                StepperRow("超时：${draft.timeoutMinutes} 分钟", draft.timeoutMinutes, 1..720) {
                    onDraftChange(draft.copy(timeoutMinutes = it))
                }
                RowDivider()
                StepperRow("错过宽限：${draft.graceMinutes} 分钟", draft.graceMinutes, 0..1440) {
                    onDraftChange(draft.copy(graceMinutes = it))
                }
                RowDivider()
                Row(
                    Modifier.rowPadding(),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text("自动放行权限请求（无人值守）", style = IosText.body)
                        Text(
                            "无头运行无法人工回答权限弹窗。开启后自动选择第一个允许选项。",
                            color = DK.colors.secondary, style = IosText.caption,
                        )
                    }
                    Switch(draft.autoApprove, { onDraftChange(draft.copy(autoApprove = it)) })
                }
            }
        }
    }
}

// region 表单小件（iOS Form 的对应）

@Composable
internal fun FormSection(title: String?, footer: String? = null, content: @Composable ColumnScope.() -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (title != null) {
            Text(title, color = DK.colors.secondary, style = IosText.footnote, modifier = Modifier.padding(horizontal = 16.dp))
        }
        Column(Modifier.fillMaxWidth().background(DK.card, RoundedCornerShape(12.dp)), content = content)
        if (footer != null) {
            Text(footer, color = DK.colors.secondary, style = IosText.footnote, modifier = Modifier.padding(horizontal = 16.dp))
        }
    }
}

private fun Modifier.rowPadding(): Modifier = fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)

@Composable
internal fun RowDivider() {
    HorizontalDivider(Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
}

@Composable
private fun PlainTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    singleLine: Boolean = true,
    minLines: Int = 1,
    maxLines: Int = if (singleLine) 1 else Int.MAX_VALUE,
    monospace: Boolean = false,
) {
    val style = IosText.body.copy(
        color = MaterialTheme.colorScheme.onSurface,
        fontFamily = if (monospace) FontFamily.Monospace else null,
    )
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        singleLine = singleLine,
        minLines = minLines,
        maxLines = maxLines,
        textStyle = style,
        cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
        keyboardOptions = if (monospace) {
            KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false)
        } else {
            KeyboardOptions.Default
        },
        modifier = modifier,
        decorationBox = { inner ->
            Box {
                if (value.isEmpty()) Text(placeholder, style = style.copy(color = DK.colors.secondary.copy(alpha = 0.5f)))
                inner()
            }
        },
    )
}

internal data class PickerOption<T>(val value: T, val label: String, val enabled: Boolean = true)

/** 「标签 … 当前值 ⌄」一行，点按弹出菜单（iOS `Picker` 的菜单样式）。 */
@Composable
internal fun <T> PickerRow(label: String, options: List<PickerOption<T>>, selected: T, onSelect: (T) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val current = options.firstOrNull { it.value == selected }?.label ?: "—"
    Row(
        Modifier.fillMaxWidth().clickable { open = true }.padding(horizontal = 16.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = IosText.body)
        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
            Row(horizontalArrangement = Arrangement.spacedBy(2.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    current, color = DK.colors.secondary, style = IosText.body, maxLines = 1,
                    overflow = TextOverflow.Ellipsis, textAlign = TextAlign.End, modifier = Modifier.weight(1f, fill = false),
                )
                Icon(Icons.Filled.UnfoldMore, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(16.dp))
            }
            DropdownMenu(expanded = open, onDismissRequest = { open = false }, modifier = Modifier.widthIn(min = 180.dp)) {
                for (option in options) {
                    DropdownMenuItem(
                        text = { Text(option.label) },
                        enabled = option.enabled,
                        trailingIcon = { if (option.value == selected) Icon(Icons.Filled.Check, contentDescription = "已选") },
                        onClick = {
                            open = false
                            onSelect(option.value)
                        },
                    )
                }
            }
        }
    }
}

/** iOS `Stepper`：标题 + 减 / 加。 */
@Composable
private fun StepperRow(title: String, value: Int, range: IntRange, onChange: (Int) -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, style = IosText.body, modifier = Modifier.weight(1f))
        Row(
            Modifier.background(DK.inset, RoundedCornerShape(8.dp)),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            StepButton(Icons.Filled.Remove, "减少", value > range.first) { onChange((value - 1).coerceIn(range)) }
            Box(Modifier.size(width = 1.dp, height = 18.dp).background(separatorColor))
            StepButton(Icons.Filled.Add, "增加", value < range.last) { onChange((value + 1).coerceIn(range)) }
        }
    }
}

@Composable
private fun StepButton(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, enabled: Boolean, onClick: () -> Unit) {
    Box(
        Modifier.size(width = 46.dp, height = 32.dp).alpha(if (enabled) 1f else 0.3f).clickable(enabled = enabled, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, contentDescription = label, modifier = Modifier.size(18.dp)) }
}

/** 「时间 09:00」一行，点按弹出时间选择（iOS `DatePicker(.hourAndMinute)`）。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TimeRow(time: String, onChange: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val parts = time.split(':').mapNotNull { it.toIntOrNull() }
    val hour = (parts.getOrNull(0) ?: 9).coerceIn(0, 23)
    val minute = (parts.getOrNull(1) ?: 0).coerceIn(0, 59)
    Row(
        Modifier.fillMaxWidth().clickable { open = true }.padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("时间", style = IosText.body, modifier = Modifier.weight(1f))
        Row(
            Modifier.background(DK.inset, RoundedCornerShape(8.dp)).padding(horizontal = 10.dp, vertical = 5.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.Filled.Schedule, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(14.dp))
            Text(
                String.format(Locale.ROOT, "%02d:%02d", hour, minute),
                style = TextStyle(fontSize = 17.sp, fontFeatureSettings = "tnum"),
            )
        }
    }
    if (open) {
        val state = rememberTimePickerState(initialHour = hour, initialMinute = minute, is24Hour = true)
        AlertDialog(
            onDismissRequest = { open = false },
            confirmButton = {
                TextButton(onClick = {
                    open = false
                    onChange(String.format(Locale.ROOT, "%02d:%02d", state.hour, state.minute))
                }) { Text("好") }
            },
            dismissButton = { TextButton(onClick = { open = false }) { Text("取消") } },
            text = { TimePicker(state) },
        )
    }
}

// endregion

/** 模板库（桌面 `AutomationTemplateGallery.tsx`）：「安排任务」标题 + 模板卡片（手机宽度单列）。 */
@Composable
fun AutomationTemplateGallery(onPick: (AutomationTemplate) -> Unit, modifier: Modifier = Modifier) {
    Column(
        modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(start = 24.dp, end = 24.dp, top = 24.dp, bottom = 32.dp)
            .testTag("automation.gallery"),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier.size(64.dp).background(DK.inset, CircleShape).border(1.dp, separatorColor, CircleShape),
            contentAlignment = Alignment.Center,
        ) { Icon(Icons.Filled.Schedule, contentDescription = null, modifier = Modifier.size(28.dp)) }
        Text("安排任务", style = IosText.title2.copy(fontWeight = FontWeight.SemiBold), modifier = Modifier.padding(top = 16.dp))
        Text(
            "让 Agent 按日程替你处理重复的工作，不必每次亲自动手。",
            color = DK.colors.secondary, style = IosText.subheadline, textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 6.dp),
        )
        Column(Modifier.padding(top = 36.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            for (template in AutomationTemplate.all) {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 92.dp)
                        .dashedBorder(separatorColor, 16.dp)
                        .clickable { onPick(template) }
                        .padding(20.dp)
                        .testTag("automation.template." + template.id),
                    horizontalArrangement = Arrangement.spacedBy(16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(template.emoji, style = TextStyle(fontSize = 28.sp))
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(template.title, style = IosText.body.copy(fontWeight = FontWeight.Medium))
                        Text(
                            template.description, color = DK.colors.secondary, style = IosText.footnote,
                            maxLines = 2, overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
    }
}
