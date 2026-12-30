package com.ccpanes.android.tabschedules

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Cancel
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import com.ccpanes.android.automations.FormSection
import com.ccpanes.android.automations.PickerOption
import com.ccpanes.android.automations.PickerRow
import com.ccpanes.android.automations.RowDivider
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.tertiaryText
import com.ccpanes.core.design.DK
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneOffset
import java.util.Locale
import kotlin.coroutines.cancellation.CancellationException
import kotlin.time.Duration.Companion.milliseconds
import kotlinx.coroutines.delay

/** 预览的结果；[blocksSave] = 电脑明确说这条规则不行（网络错不算，保存时再由电脑校验）。 */
private data class PreviewResult(val message: String, val blocksSave: Boolean)

/** 新建 / 编辑一条定时：内容 → 规则 → 预览 → 更多选项。自带顶栏。 */
@Composable
fun TabScheduleEditorView(
    draft: TabScheduleDraft,
    onDraftChange: (TabScheduleDraft) -> Unit,
    target: TabScheduleTarget,
    model: TabSchedulesModel,
    text: TabScheduleText,
    onCancel: () -> Unit,
    onSave: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val rule = draft.rule
    val options = draft.options
    // 规则一变旧结果就作废；停手 0.4 秒再问电脑
    var preview by remember(rule, options) { mutableStateOf<PreviewResult?>(null) }
    LaunchedEffect(rule, options) {
        if (!draft.isRuleComplete) return@LaunchedEffect
        delay(400.milliseconds)
        preview = try {
            val next = model.preview(draft).next
            if (next.isEmpty()) PreviewResult(text.previewEmpty, true) else PreviewResult(text.preview(next), false)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            PreviewResult(text.describe(e), e is TabScheduleError && e.status == 400)
        }
    }
    var more by remember { mutableStateOf(draft.hasExtraOptions) }

    Column(modifier.fillMaxWidth().testTag("tabSchedules.editor")) {
        Box(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
            TextButton(onClick = onCancel, modifier = Modifier.align(Alignment.CenterStart)) { Text(text.cancel) }
            Text(text.editorTitle(draft.id == null), style = IosText.headline, modifier = Modifier.align(Alignment.Center))
            if (model.saving) {
                SavingIndicator(Modifier.align(Alignment.CenterEnd))
            } else {
                TextButton(
                    onClick = onSave, enabled = draft.canSave && preview?.blocksSave != true,
                    modifier = Modifier.align(Alignment.CenterEnd).testTag("tabSchedules.save"),
                ) { Text(text.save, fontWeight = FontWeight.SemiBold) }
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
            FormSection(text.prompt(target)) {
                EditorTextField(
                    draft.prompt, { onDraftChange(draft.copy(prompt = it)) }, text.promptHint(target),
                    Modifier.fillMaxWidth().padding(16.dp).testTag("tabSchedules.prompt"), minLines = 3, monospace = target.isShell,
                )
                RowDivider()
                EditorTextField(
                    draft.name, { onDraftChange(draft.copy(name = it)) }, text.name,
                    Modifier.fillMaxWidth().padding(16.dp), singleLine = true,
                )
            }
            FormSection(text.schedule, footer = text.computerTime) { RuleFields(draft, onDraftChange, text) }
            FormSection(null) {
                Text(text.summary(rule, options), style = IosText.body, modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp))
                val result = preview
                Text(
                    if (!draft.isRuleComplete) "—" else result?.message ?: text.previewLoading,
                    color = if (result?.blocksSave == true) DK.colors.red else DK.colors.secondary, style = IosText.footnote,
                    modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 12.dp).testTag("tabSchedules.preview"),
                )
            }
            FormSection(null) {
                Row(
                    Modifier.fillMaxWidth().clickable { more = !more }.padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(text.moreOptions, style = IosText.body, modifier = Modifier.weight(1f))
                    Icon(if (more) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore, contentDescription = null, tint = DK.colors.secondary)
                }
                if (more) {
                    RowDivider()
                    OptionFields(draft, onDraftChange, text)
                }
            }
        }
    }
}

@Composable
private fun RuleFields(draft: TabScheduleDraft, onChange: (TabScheduleDraft) -> Unit, text: TabScheduleText) {
    PickerRow(text.repeat, TabScheduleKind.entries.map { PickerOption(it, text.kind(it)) }, draft.kind) { onChange(draft.copy(kind = it)) }
    RowDivider()
    when (draft.kind) {
        TabScheduleKind.Interval -> {
            NumberRow(text.every, draft.every, "30") { onChange(draft.copy(every = it)) }
            RowDivider()
            PickerRow(
                text.unit, listOf(PickerOption("minutes", text.minutes), PickerOption("hours", text.hours)), draft.unit,
            ) { onChange(draft.copy(unit = it)) }
            RowDivider()
            DaysField(text.onlyDays, draft.intervalDays, text) { onChange(draft.copy(intervalDays = it)) }
        }
        TabScheduleKind.Weekly -> {
            DaysField(text.days, draft.days, text) { onChange(draft.copy(days = it)) }
            RowDivider()
        }
        TabScheduleKind.Monthly -> {
            PickerRow(text.monthDay, (1..31).map { PickerOption(it, text.monthDayValue(it)) }, draft.monthDay) {
                onChange(draft.copy(monthDay = it))
            }
            RowDivider()
        }
        TabScheduleKind.Once -> {
            val at = parseOnceAt(draft.onceAt) ?: LocalDateTime.now().plusDays(1).withHour(9).withMinute(0)
            DateRow(text.date, at.toLocalDate(), text) { onChange(draft.copy(onceAt = localDateTimeText(it.atTime(at.toLocalTime())))) }
            RowDivider()
            TimeRow(text.time, timeText(at.toLocalTime()), text) { time ->
                parseTimeText(time)?.let { onChange(draft.copy(onceAt = localDateTimeText(at.toLocalDate().atTime(it)))) }
            }
        }
        TabScheduleKind.Cron -> EditorTextField(
            draft.cron, { onChange(draft.copy(cron = it)) }, text.cronHint,
            Modifier.fillMaxWidth().padding(16.dp).testTag("tabSchedules.cron"), singleLine = true, monospace = true,
        )
        TabScheduleKind.Daily, TabScheduleKind.Workdays -> Unit
    }
    if (draft.usesTimes) TimesField(draft.times, text) { onChange(draft.copy(times = it)) }
}

@Composable
private fun OptionFields(draft: TabScheduleDraft, onChange: (TabScheduleDraft) -> Unit, text: TabScheduleText) {
    if (draft.kind != TabScheduleKind.Once) {
        Row(
            Modifier
                .fillMaxWidth()
                .toggleable(draft.windowOn, role = Role.Switch) { onChange(draft.copy(windowOn = it)) }
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(text.window, style = IosText.body, modifier = Modifier.weight(1f))
            Switch(draft.windowOn, onCheckedChange = null)
        }
        RowDivider()
        if (draft.windowOn) {
            TimeRow(text.windowStart, draft.windowStart, text) { onChange(draft.copy(windowStart = it)) }
            RowDivider()
            TimeRow(text.windowEnd, draft.windowEnd, text) { onChange(draft.copy(windowEnd = it)) }
            RowDivider()
        }
        DateRow(text.startDate, parseDateText(draft.startDate), text, onClear = { onChange(draft.copy(startDate = "")) }) {
            onChange(draft.copy(startDate = it.toString()))
        }
        RowDivider()
        DateRow(text.endDate, parseDateText(draft.endDate), text, onClear = { onChange(draft.copy(endDate = "")) }) {
            onChange(draft.copy(endDate = it.toString()))
        }
        RowDivider()
        NumberRow(text.maxRuns, draft.maxRuns, text.none) { onChange(draft.copy(maxRuns = it)) }
        RowDivider()
    }
    PickerRow(text.missed, listOf("catch_up", "skip").map { PickerOption(it, text.missedValue(it)) }, draft.missed) {
        onChange(draft.copy(missed = it))
    }
    RowDivider()
    PickerRow(text.overlap, listOf("skip", "queue").map { PickerOption(it, text.overlapValue(it)) }, draft.overlap) {
        onChange(draft.copy(overlap = it))
    }
}

// region 表单小件

@Composable
private fun EditorTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    singleLine: Boolean = false,
    minLines: Int = 1,
    monospace: Boolean = false,
) {
    val style = IosText.body.copy(color = MaterialTheme.colorScheme.onSurface, fontFamily = if (monospace) FontFamily.Monospace else null)
    BasicTextField(
        value = value, onValueChange = onValueChange, modifier = modifier, textStyle = style,
        singleLine = singleLine, minLines = minLines, maxLines = if (singleLine) 1 else 10,
        cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
        keyboardOptions = if (monospace) {
            KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false)
        } else {
            KeyboardOptions.Default
        },
        decorationBox = { inner ->
            Box {
                if (value.isEmpty()) Text(placeholder, style = style.copy(color = tertiaryText))
                inner()
            }
        },
    )
}

@Composable
private fun NumberRow(label: String, value: String, placeholder: String, onChange: (String) -> Unit) {
    val style = IosText.body.copy(color = MaterialTheme.colorScheme.onSurface, textAlign = TextAlign.End)
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = IosText.body)
        BasicTextField(
            value = value, onValueChange = { next -> onChange(next.filter { it in '0'..'9' }.take(5)) },
            singleLine = true, textStyle = style, cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            modifier = Modifier.weight(1f).semantics { contentDescription = label },
            decorationBox = { inner ->
                Box(contentAlignment = Alignment.CenterEnd) {
                    if (value.isEmpty()) Text(placeholder, style = style.copy(color = tertiaryText))
                    inner()
                }
            },
        )
    }
}

@Composable
private fun DaysField(label: String, selected: Set<Int>, text: TabScheduleText, onChange: (Set<Int>) -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(label, style = IosText.body)
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            for (day in listOf(1, 2, 3, 4, 5, 6, 0)) {
                val on = day in selected
                Box(
                    Modifier
                        .size(38.dp)
                        .clip(CircleShape)
                        .background(if (on) MaterialTheme.colorScheme.primary else DK.inset)
                        .toggleable(on, role = Role.Checkbox) { onChange(if (it) selected + day else selected - day) }
                        .semantics { contentDescription = text.weekday(day) },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text.weekdayShort(day), style = IosText.footnote,
                        color = if (on) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface,
                    )
                }
            }
        }
    }
}

@Composable
private fun TimesField(times: List<String>, text: TabScheduleText, onChange: (List<String>) -> Unit) {
    var adding by remember { mutableStateOf(false) }
    times.forEachIndexed { index, time ->
        TimeRow(
            text.time, time, text,
            onRemove = if (times.size > 1) ({ onChange(times.filterIndexed { i, _ -> i != index }) }) else null,
        ) { next -> onChange(times.toMutableList().also { it[index] = next }) }
        RowDivider()
    }
    Text(
        text.addTime, color = MaterialTheme.colorScheme.primary, style = IosText.body,
        modifier = Modifier.fillMaxWidth().clickable { adding = true }.padding(horizontal = 16.dp, vertical = 12.dp),
    )
    if (adding) {
        TimeDialog("12:00", text, onDismiss = { adding = false }) { onChange((times + it).distinct()) }
    }
}

@Composable
private fun TimeRow(label: String, time: String, text: TabScheduleText, onRemove: (() -> Unit)? = null, onChange: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    ValueRow(label, time, text.removeTime, onRemove) { open = true }
    if (open) TimeDialog(time, text, onDismiss = { open = false }, onPick = onChange)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DateRow(label: String, date: LocalDate?, text: TabScheduleText, onClear: (() -> Unit)? = null, onChange: (LocalDate) -> Unit) {
    var open by remember { mutableStateOf(false) }
    ValueRow(label, date?.toString() ?: text.none, text.clear, onClear.takeIf { date != null }) { open = true }
    if (open) {
        // DatePicker 用 UTC 零点表示日期
        val initial = (date ?: LocalDate.now()).atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()
        val state = rememberDatePickerState(initialSelectedDateMillis = initial)
        DatePickerDialog(
            onDismissRequest = { open = false },
            confirmButton = {
                TextButton(onClick = {
                    open = false
                    state.selectedDateMillis?.let { onChange(Instant.ofEpochMilli(it).atZone(ZoneOffset.UTC).toLocalDate()) }
                }) { Text(text.ok) }
            },
            dismissButton = { TextButton(onClick = { open = false }) { Text(text.cancel) } },
        ) { DatePicker(state) }
    }
}

/** 「标签 … 值」一行，点按改；右侧可带一个清除 / 删除按钮。 */
@Composable
private fun ValueRow(label: String, value: String, removeLabel: String, onRemove: (() -> Unit)?, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(start = 16.dp, end = if (onRemove == null) 16.dp else 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = IosText.body, modifier = Modifier.weight(1f).padding(vertical = 12.dp))
        Text(value, color = DK.colors.secondary, style = IosText.body)
        if (onRemove != null) {
            IconButton(onClick = onRemove) {
                Icon(Icons.Filled.Cancel, contentDescription = removeLabel, tint = DK.colors.secondary, modifier = Modifier.size(18.dp))
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TimeDialog(time: String, text: TabScheduleText, onDismiss: () -> Unit, onPick: (String) -> Unit) {
    val initial = parseTimeText(time) ?: LocalTime.of(9, 0)
    val state = rememberTimePickerState(initialHour = initial.hour, initialMinute = initial.minute, is24Hour = true)
    AlertDialog(
        onDismissRequest = onDismiss,
        confirmButton = {
            TextButton(onClick = {
                onDismiss()
                onPick(timeText(LocalTime.of(state.hour, state.minute)))
            }) { Text(text.ok) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(text.cancel) } },
        text = { TimePicker(state) },
    )
}

private fun timeText(time: LocalTime): String = String.format(Locale.ROOT, "%02d:%02d", time.hour, time.minute)

// endregion
