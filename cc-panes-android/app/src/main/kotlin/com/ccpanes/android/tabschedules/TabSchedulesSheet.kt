package com.ccpanes.android.tabschedules

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ccpanes.android.automations.FormSection
import com.ccpanes.android.automations.RowDivider
import com.ccpanes.android.mirror.IosText
import com.ccpanes.core.design.DK
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.delay

/** 会话行上的小时钟：这个会话有还会触发的定时。 */
@Composable
fun TabScheduleMark(modifier: Modifier = Modifier, size: Dp = 14.dp) {
    Icon(
        Icons.Filled.Schedule, contentDescription = rememberTabScheduleText().mark,
        tint = DK.colors.secondary, modifier = modifier.size(size),
    )
}

/** 会话行长按菜单里的「定时任务」。 */
@Composable
fun TabScheduleMenuItem(onClick: () -> Unit) {
    DropdownMenuItem(
        text = { Text(rememberTabScheduleText().menu) },
        leadingIcon = { Icon(Icons.Filled.Schedule, contentDescription = null) },
        onClick = onClick,
    )
}

/**
 * 一个终端 / 对话的「定时任务」面板：列表 ⇄ 编辑在同一张 sheet 里切换。
 *
 * @param chatNotOpen 对话没有在电脑的标签里打开（到点会失败），面板里提示一句。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TabSchedulesSheet(
    model: TabSchedulesModel,
    target: TabScheduleTarget,
    canWrite: Boolean,
    onDismiss: () -> Unit,
    chatNotOpen: Boolean = false,
) {
    val text = rememberTabScheduleText()
    var draft by remember { mutableStateOf<TabScheduleDraft?>(null) }
    var deleting by remember { mutableStateOf<TabSchedule?>(null) }

    // 打开期间勤一点：立即运行登记后约 10 秒内才有结果
    LaunchedEffect(model) {
        while (true) {
            model.reload()
            delay(5.seconds)
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = DK.canvas,
    ) {
        val editing = draft
        BackHandler(enabled = editing != null) { draft = null }
        if (editing != null) {
            TabScheduleEditorView(
                draft = editing, onDraftChange = { draft = it }, target = target, model = model, text = text,
                onCancel = { draft = null },
                onSave = { model.requestSave(editing, target) { draft = null } },
            )
        } else {
            TabScheduleList(
                model, target, canWrite, chatNotOpen, text, onDismiss,
                onAdd = { draft = TabScheduleDraft.new() },
                onEdit = { schedule -> TabScheduleDraft.of(schedule)?.let { draft = it } },
                onDelete = { deleting = it },
            )
        }
    }

    deleting?.let { schedule ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text(text.deleteTitle) },
            text = { Text(schedule.title + "\n" + text.summary(schedule), maxLines = 6, overflow = TextOverflow.Ellipsis) },
            confirmButton = {
                TextButton(onClick = {
                    deleting = null
                    model.requestDelete(schedule.id)
                }) { Text(text.delete, color = DK.colors.red) }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text(text.cancel) } },
        )
    }
    model.actionError?.let { error ->
        AlertDialog(
            onDismissRequest = { model.clearActionError() },
            title = { Text(text.failedTitle) },
            text = { Text(text.describe(error)) },
            confirmButton = { TextButton(onClick = { model.clearActionError() }) { Text(text.ok) } },
        )
    }
}

@Composable
private fun TabScheduleList(
    model: TabSchedulesModel,
    target: TabScheduleTarget,
    canWrite: Boolean,
    chatNotOpen: Boolean,
    text: TabScheduleText,
    onDismiss: () -> Unit,
    onAdd: () -> Unit,
    onEdit: (TabSchedule) -> Unit,
    onDelete: (TabSchedule) -> Unit,
) {
    val schedules = model.of(target)
    Column(Modifier.fillMaxWidth().testTag("tabSchedules.list")) {
        Box(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
            Column(Modifier.align(Alignment.Center).padding(horizontal = 72.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Text(text.menu, style = IosText.headline)
                Text(target.title, color = DK.colors.secondary, style = IosText.caption, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            TextButton(onClick = onDismiss, modifier = Modifier.align(Alignment.CenterEnd)) { Text(text.done, fontWeight = FontWeight.SemiBold) }
        }
        Column(
            Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(start = DK.gutter, end = DK.gutter, top = 8.dp, bottom = 32.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            val notes = buildList {
                if (!canWrite) add(text.readOnly)
                if (chatNotOpen) add(text.chatNotOpen)
                model.loadError?.let { add(text.describe(it)) }
            }
            for (note in notes) {
                Text(note, color = DK.colors.orange, style = IosText.footnote, modifier = Modifier.padding(horizontal = 16.dp))
            }
            FormSection(null) {
                if (schedules.isEmpty()) {
                    Text(text.empty(target), color = DK.colors.secondary, style = IosText.body, modifier = Modifier.padding(16.dp))
                }
                schedules.forEachIndexed { index, schedule ->
                    if (index > 0) RowDivider()
                    TabScheduleRow(schedule, model, canWrite, text, onEdit, onDelete)
                }
            }
            if (canWrite) {
                FormSection(null) {
                    Text(
                        text.add, color = MaterialTheme.colorScheme.primary, style = IosText.body,
                        modifier = Modifier.fillMaxWidth().clickable(onClick = onAdd).padding(16.dp).testTag("tabSchedules.add"),
                    )
                }
            }
        }
    }
}

@Composable
private fun TabScheduleRow(
    schedule: TabSchedule,
    model: TabSchedulesModel,
    canWrite: Boolean,
    text: TabScheduleText,
    onEdit: (TabSchedule) -> Unit,
    onDelete: (TabSchedule) -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val editable = canWrite && TabScheduleDraft.of(schedule) != null
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(enabled = editable) { onEdit(schedule) }
            .padding(start = 16.dp, end = if (canWrite) 4.dp else 16.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(
                schedule.title, style = IosText.body, maxLines = 2, overflow = TextOverflow.Ellipsis,
                color = if (schedule.active) MaterialTheme.colorScheme.onSurface else DK.colors.secondary,
            )
            Text(text.summary(schedule), color = DK.colors.secondary, style = IosText.footnote)
            Text(
                text.state(schedule), style = IosText.footnote,
                color = if (schedule.closedAt != null) DK.colors.orange else DK.colors.secondary,
            )
            schedule.recentRuns.firstOrNull()?.let { run ->
                Text(
                    text.lastRun(run), style = IosText.caption, maxLines = 3, overflow = TextOverflow.Ellipsis,
                    color = if (run.status == "failed") DK.colors.red else DK.colors.secondary,
                )
            }
        }
        if (canWrite) {
            Box {
                IconButton(onClick = { menu = true }) { Icon(Icons.Filled.MoreVert, contentDescription = text.more) }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    fun pick(action: () -> Unit): () -> Unit = {
                        menu = false
                        action()
                    }
                    if (editable) DropdownMenuItem(text = { Text(text.edit) }, onClick = pick { onEdit(schedule) })
                    DropdownMenuItem(
                        text = { Text(if (schedule.enabled) text.pause else text.resume) },
                        onClick = pick { model.requestSetEnabled(schedule, !schedule.enabled) },
                    )
                    // 标签关着时没有地方可发
                    if (schedule.closedAt == null) {
                        DropdownMenuItem(text = { Text(text.runNow) }, onClick = pick { model.requestRunNow(schedule.id) })
                    }
                    DropdownMenuItem(text = { Text(text.delete, color = DK.colors.red) }, onClick = pick { onDelete(schedule) })
                }
            }
        }
    }
}

@Composable
internal fun SavingIndicator(modifier: Modifier = Modifier) {
    CircularProgressIndicator(modifier.padding(end = 16.dp).size(20.dp), strokeWidth = 2.dp)
}
