package com.ccpanes.chat.ui

import android.Manifest
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicNone
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import com.ccpanes.chat.AcpChatSession
import com.ccpanes.chat.BitmapAttachmentEncoder
import com.ccpanes.chat.ChatAttachmentAvailability
import com.ccpanes.chat.ChatPickerGroup
import com.ccpanes.chat.ChatSessionControls
import com.ccpanes.chat.ChatToolbarFold
import com.ccpanes.chat.ComposerAttachment
import com.ccpanes.chat.ComposerClearing
import com.ccpanes.chat.SpeechBackend
import com.ccpanes.chat.SystemSpeechBackend
import com.ccpanes.chat.VoiceDraft
import com.ccpanes.chat.VoiceTranscriber
import com.ccpanes.core.AcpChatPhase
import com.ccpanes.core.AcpEngineStyle
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch

/** 输入区的提示框：附件问题 / 发不出去 / 发送失败。 */
data class ComposerAlert(val title: String, val message: String) {
    companion object {
        fun attach(message: String) = ComposerAlert("无法添加图片", message)
        fun send(message: String) = ComposerAlert("暂时无法发送", message)
        fun sendFailed(message: String) = ComposerAlert("发送失败", "$message\n\n内容和图片仍保留在输入框，可以重新发送。")
    }
}

/**
 * 系统语音识别后端（`SpeechRecognizer`）+ 麦克风权限申请：点麦克风时才弹系统授权框。
 * 放在会一直留在组合里的位置（权限回调要找得到它）。
 */
@Composable
fun rememberSystemSpeechBackend(): SpeechBackend {
    val context = LocalContext.current
    val pending = remember { mutableStateOf<CompletableDeferred<Boolean>?>(null) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        pending.value?.complete(granted)
        pending.value = null
    }
    return remember(context) {
        SystemSpeechBackend(context) {
            val result = CompletableDeferred<Boolean>()
            pending.value = result
            launcher.launch(Manifest.permission.RECORD_AUDIO)
            result.await()
        }
    }
}

/**
 * 输入区（对齐桌面 ChatComposer）：圆角输入卡 = 附件托盘 + 多行输入 + 底部工具条
 * （左：「+」添加 / 合并模型选择器 / 其余配置项；右：上下文用量环 / 麦克风 / 发送·停止）。
 * 工具条只占一行：放不下时把配置项、再把模型按钮折进「⋯」，不截断文字（[ChatToolbarFold]）。
 * 附件 = 截图 / 照片：「+」里的照片图库 / 粘贴剪贴板图片；发送前按 1.8MB 预算压缩。
 * 语音转录：发送键左侧麦克风，识别结果追加进草稿、不自动发送（[VoiceTranscriber]）。
 *
 * @param draft 草稿由调用方持有（页面重建 / 切换时不丢）。
 * @param speechBackend 语音识别后端；默认系统 `SpeechRecognizer`。
 */
@Composable
fun ChatComposer(
    session: AcpChatSession,
    draft: String,
    onDraftChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    speechBackend: SpeechBackend = rememberSystemSpeechBackend(),
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val metrics = LocalChatMetrics.current
    val currentDraft by rememberUpdatedState(draft)
    val currentOnDraftChange by rememberUpdatedState(onDraftChange)

    var attachments by remember { mutableStateOf(emptyList<ComposerAttachment>()) }
    // 压缩附件中（输入框与附件入口禁用，避免压缩期间的编辑被发送后清空误删）
    var encoding by remember { mutableStateOf(false) }
    // 压缩 + POST 整段：防重复发送
    var submitting by remember { mutableStateOf(false) }
    var alert by remember { mutableStateOf<ComposerAlert?>(null) }
    var addOpen by remember { mutableStateOf(false) }
    var focused by remember { mutableStateOf(false) }
    val focusRequester = remember { FocusRequester() }
    val voice = remember(speechBackend) { VoiceTranscriber(speechBackend, scope) }

    DisposableEffect(voice) { onDispose { voice.cancel() } }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { voice.cancel() }

    val snapshot = session.state.snapshot
    val engineId = snapshot?.engineId ?: ""
    val availability = session.attachmentAvailability(AcpEngineStyle.label(snapshot?.engineId ?: "引擎"))
    val remainingSlots = ChatAttachmentAvailability.MAX_IMAGES - attachments.size
    val controls = remember(snapshot) { ChatSessionControls.from(snapshot) }
    val controlsDisabled = session.readOnly || session.state.phase.isTerminal

    fun append(items: List<ComposerAttachment>) {
        val room = maxOf(0, ChatAttachmentAvailability.MAX_IMAGES - attachments.size)
        if (items.size > room) {
            alert = ComposerAlert.attach("一条消息最多附 ${ChatAttachmentAvailability.MAX_IMAGES} 张图片，多出的 ${items.size - room} 张未添加")
        }
        attachments = attachments + items.take(room)
    }

    fun loadUris(uris: List<Uri>, emptyMessage: String?) {
        if (uris.isEmpty()) {
            if (emptyMessage != null) alert = ComposerAlert.attach(emptyMessage)
            return
        }
        scope.launch {
            val loaded = uris.map { ComposerAttachment.load(context.contentResolver, it) }
            append(loaded.filterNotNull())
            val failed = loaded.count { it == null }
            if (failed > 0) alert = ComposerAlert.attach("有 $failed 张图片读取失败")
        }
    }

    val photoPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.PickMultipleVisualMedia(ChatAttachmentAvailability.MAX_IMAGES),
    ) { uris -> loadUris(uris, emptyMessage = null) }

    fun applyControl(target: ChatPickerGroup.Target, value: String) {
        scope.launch {
            when (target) {
                ChatPickerGroup.Target.Mode -> session.setMode(value)
                ChatPickerGroup.Target.Model -> session.setModel(value)
                is ChatPickerGroup.Target.Config -> session.setConfigOption(target.configId, value)
            }
        }
    }

    /**
     * 发送：有附件时先在后台按预算压缩（期间输入框 / 附件入口禁用）；压不下去明确提示。
     * 只有服务端接受（Sent）才清空——且只清发出去的那段文字和那几张图，期间新加的不动；
     * 不满足发送条件 / POST 失败都保留草稿与附件并提示原因。
     */
    fun submit() {
        if (submitting) return
        val text = currentDraft
        val sent = attachments
        session.sendBlockedReason?.let {
            alert = ComposerAlert.send(it)
            return
        }
        val reason = availability.reason
        if (sent.isNotEmpty() && reason != null) {
            alert = ComposerAlert.attach(reason)
            return
        }
        submitting = true
        scope.launch {
            try {
                val encoded = if (sent.isEmpty()) emptyList() else {
                    encoding = true
                    try {
                        BitmapAttachmentEncoder.fit(sent.map { it.bitmap }, text.trim())
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        alert = ComposerAlert.attach(e.message ?: "图片处理失败")
                        return@launch
                    } finally {
                        encoding = false
                    }
                }
                when (val outcome = session.send(text, encoded)) {
                    AcpChatSession.SendOutcome.Sent -> {
                        currentOnDraftChange(ComposerClearing.draft(current = currentDraft, sent = text))
                        attachments = ComposerClearing.remaining(attachments, sent.map { it.id }.toSet()) { it.id }
                    }
                    is AcpChatSession.SendOutcome.Blocked -> alert = ComposerAlert.send(outcome.reason)
                    is AcpChatSession.SendOutcome.Failed -> alert = ComposerAlert.sendFailed(outcome.reason)
                }
            } finally {
                submitting = false
                encoding = false
            }
        }
    }

    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (session.readOnly) {
            Row(
                Modifier.padding(horizontal = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Filled.Lock, contentDescription = null, tint = CT.textTertiary, modifier = Modifier.size(13.dp))
                Text("远程只读：可查看对话，不能发送或审批", style = CT.font(CT.small), color = CT.textTertiary)
            }
        }
        val shape = RoundedCornerShape(metrics.composerRadius.dp)
        Column(
            Modifier
                .fillMaxWidth()
                .background(CT.inputBg, shape)
                .chatBorder(if (focused) CT.rule else Color.Transparent, metrics.composerRadius.dp)
                .clickable(remember { MutableInteractionSource() }, indication = null, enabled = !session.readOnly && !encoding) {
                    focusRequester.requestFocus()
                }
                .padding(
                    start = if (metrics.narrow) 12.dp else 16.dp, end = if (metrics.narrow) 12.dp else 16.dp,
                    top = if (metrics.narrow) 14.dp else 16.dp, bottom = if (metrics.narrow) 10.dp else 12.dp,
                ),
        ) {
            if (voice.isActive) VoiceStatus(voice, Modifier.padding(bottom = if (metrics.narrow) 8.dp else 10.dp))
            if (attachments.isNotEmpty()) {
                ComposerAttachmentTray(
                    attachments, Modifier.padding(bottom = if (metrics.narrow) 8.dp else 12.dp), removable = !encoding,
                ) { id -> attachments = attachments.filter { it.id != id } }
            }
            val inputEnabled = !session.readOnly && !encoding
            BasicTextField(
                value = draft,
                onValueChange = onDraftChange,
                enabled = inputEnabled,
                textStyle = TextStyle(fontSize = metrics.proseSize.sp, lineHeight = (metrics.proseSize + 7).sp, color = CT.textPrimary),
                cursorBrush = SolidColor(CT.accent),
                maxLines = 8,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = metrics.composerMinInput.dp)
                    .padding(horizontal = 2.dp)
                    .focusRequester(focusRequester)
                    .onFocusChanged { focused = it.isFocused }
                    .semantics { contentDescription = "消息" },
                decorationBox = { inner ->
                    Box {
                        if (draft.isEmpty()) {
                            Text(placeholder(session.state.phase), fontSize = metrics.proseSize.sp, color = CT.textSecondary)
                        }
                        inner()
                    }
                },
            )
            Row(
                Modifier.fillMaxWidth().padding(top = if (metrics.narrow) 8.dp else 12.dp),
                horizontalArrangement = Arrangement.spacedBy(if (metrics.narrow) 4.dp else 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                // 「+」（桌面 ChatAddMenu）：添加图片入口 + 会话模式单选组。不可用时给出原因。
                Box {
                    ChatCircleIcon(
                        Icons.Filled.Add,
                        Modifier
                            .clip(CircleShape)
                            // 压缩中：新加的图不会进这一条，也不该被发送成功后的清理误删
                            .clickable(enabled = !encoding, role = Role.Button) { addOpen = true }
                            .semantics {
                                contentDescription = if (availability.isAvailable) "添加" else "添加（图片不可用）"
                                stateDescription = availability.reason ?: "照片图库、粘贴图片或切换模式"
                            },
                        active = addOpen,
                    )
                    ChatPopover(addOpen, { addOpen = false }, width = 288.dp) {
                        ChatPopoverHeader("添加")
                        val unavailable = availability.reason
                        when {
                            unavailable != null -> AddMenuNote(unavailable)
                            remainingSlots <= 0 -> AddMenuNote("一条消息最多附 ${ChatAttachmentAvailability.MAX_IMAGES} 张图片")
                            else -> {
                                ChatPopoverRow(title = "照片图库", icon = Icons.Filled.PhotoLibrary) {
                                    addOpen = false
                                    photoPicker.launch(
                                        PickVisualMediaRequest.Builder()
                                            .setMediaType(ActivityResultContracts.PickVisualMedia.ImageOnly).build(),
                                    )
                                }
                                ChatPopoverRow(title = "粘贴图片", icon = Icons.Filled.ContentPaste) {
                                    addOpen = false
                                    loadUris(clipboardImageUris(context), emptyMessage = "剪贴板里没有可用的图片")
                                }
                            }
                        }
                        controls.mode?.let { mode ->
                            ChatDivider(Modifier.padding(vertical = 4.dp))
                            ChatGroupRows(mode, disabled = controlsDisabled) { value ->
                                addOpen = false
                                if (value != mode.current) applyControl(mode.target, value)
                            }
                        }
                    }
                }
                ControlsBar(controls, engineId, controlsDisabled, Modifier.weight(1f), ::applyControl)
                session.state.usage?.let { ChatUsageRing(it) }
                MicButton(voice, disabled = session.readOnly || encoding) {
                    voice.toggle { text -> currentOnDraftChange(VoiceDraft.append(text, currentDraft)) }
                }
                ActionButton(
                    generating = session.isGenerating,
                    readOnly = session.readOnly,
                    submitting = submitting,
                    enabled = session.canSend && (draft.isNotBlank() || attachments.isNotEmpty()) && !submitting,
                    onStop = { scope.launch { session.cancelTurn() } },
                    onSend = ::submit,
                )
            }
        }
    }

    voice.alert?.let { info ->
        AlertDialog(
            onDismissRequest = { voice.alert = null },
            title = { Text("语音输入不可用") },
            text = { Text(info.message) },
            confirmButton = { TextButton(onClick = { voice.alert = null }) { Text("好") } },
            dismissButton = if (info.canOpenSettings) {
                {
                    TextButton(onClick = {
                        voice.alert = null
                        openAppSettings(context)
                    }) { Text("打开设置") }
                }
            } else {
                null
            },
        )
    }
    alert?.let { info ->
        AlertDialog(
            onDismissRequest = { alert = null },
            title = { Text(info.title) },
            text = { Text(info.message) },
            confirmButton = { TextButton(onClick = { alert = null }) { Text("好") } },
        )
    }
}

private fun placeholder(phase: AcpChatPhase): String = when (phase) {
    AcpChatPhase.Starting -> "agent 启动中…"
    AcpChatPhase.Exited, AcpChatPhase.Failed -> "会话已结束"
    else -> "想问什么都可以"
}

@Composable
private fun AddMenuNote(text: String) {
    Text(text, style = CT.font(CT.caption), color = CT.textTertiary, modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp))
}

/** 剪贴板里的图片地址（`content://`，MIME 为 image）。 */
private fun clipboardImageUris(context: Context): List<Uri> {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return emptyList()
    val clip = runCatching { clipboard.primaryClip }.getOrNull() ?: return emptyList()
    return (0 until clip.itemCount).mapNotNull { index ->
        val uri = clip.getItemAt(index).uri ?: return@mapNotNull null
        val type = runCatching { context.contentResolver.getType(uri) }.getOrNull()
        uri.takeIf { type?.startsWith("image/") == true }
    }
}

private fun openAppSettings(context: Context) {
    val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null))
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    runCatching { context.startActivity(intent) }
}

/**
 * 模型选择器 + 其余配置项：依次试「全展开 → 配置项折进 ⋯ → 全折进 ⋯」，用第一个放得下的（iOS `ViewThatFits`）。
 */
@Composable
private fun ControlsBar(
    controls: ChatSessionControls,
    engineId: String,
    disabled: Boolean,
    modifier: Modifier,
    apply: ChatPickerApply,
) {
    val candidates = ChatToolbarFold.candidates(controls)
    Layout(
        modifier = modifier,
        content = {
            for (fold in candidates) {
                Row(horizontalArrangement = Arrangement.spacedBy(2.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (fold != ChatToolbarFold.AllFolded && controls.hasPicker) {
                        ChatModelButton(engineId, controls, disabled = disabled, apply = apply)
                    }
                    if (fold == ChatToolbarFold.Full) {
                        for (group in controls.extras) ChatSelectButton(group, disabled = disabled, apply = apply)
                    }
                    val overflow = fold.overflowGroups(controls)
                    if (overflow.isNotEmpty()) ChatOverflowButton(overflow, disabled = disabled, apply = apply)
                }
            }
        },
    ) { measurables, constraints ->
        // 每个候选按固有宽度量：放得下的第一个上屏，其余不放置（只折叠、不截断文字）
        val index = measurables.indexOfFirst { it.maxIntrinsicWidth(constraints.maxHeight) <= constraints.maxWidth }
            .let { if (it < 0) measurables.lastIndex else it }
        val placeable = measurables.getOrNull(index)?.measure(constraints.copy(minWidth = 0, minHeight = 0))
        val width = if (constraints.hasBoundedWidth) constraints.maxWidth else placeable?.width ?: 0
        layout(width, maxOf(placeable?.height ?: 0, constraints.minHeight)) {
            placeable?.placeRelative(0, 0)
        }
    }
}

/**
 * 麦克风（32dp ghost 圆，同「+」）：点一下开始录音转写，再点停止；录音中红底白图标。
 * 只改草稿，所以只读 / 压缩中禁用。
 */
@Composable
private fun MicButton(voice: VoiceTranscriber, disabled: Boolean, onClick: () -> Unit) {
    val recording = voice.phase == VoiceTranscriber.Phase.Recording
    val busy = voice.phase == VoiceTranscriber.Phase.Authorizing || voice.phase == VoiceTranscriber.Phase.Finishing
    Box(
        Modifier
            .size(32.dp)
            .alpha(if (disabled) 0.5f else 1f)
            .clip(CircleShape)
            .background(if (recording) CT.danger else Color.Transparent)
            .clickable(enabled = !disabled && !busy, role = Role.Button, onClick = onClick)
            .semantics {
                contentDescription = if (recording) "停止语音输入" else "语音输入"
                stateDescription = "识别的文字会追加到输入框，不会自动发送"
            },
        contentAlignment = Alignment.Center,
    ) {
        if (busy) {
            ChatSpinner(size = 16.dp)
        } else {
            Icon(
                if (recording) Icons.Filled.Mic else Icons.Filled.MicNone, contentDescription = null,
                tint = if (recording) Color.White else CT.textSecondary, modifier = Modifier.size(18.dp),
            )
        }
    }
}

/** 录音中：输入框上方一行实时识别文字。 */
@Composable
private fun VoiceStatus(voice: VoiceTranscriber, modifier: Modifier = Modifier) {
    val metrics = LocalChatMetrics.current
    val text = when (voice.phase) {
        VoiceTranscriber.Phase.Authorizing -> "正在请求麦克风权限…"
        VoiceTranscriber.Phase.Finishing -> voice.partial.ifEmpty { "正在识别…" }
        else -> voice.partial.ifEmpty { "正在听…再点麦克风结束" }
    }
    Row(
        modifier
            .fillMaxWidth()
            .background(CT.danger.copy(alpha = 0.08f), RoundedCornerShape(10.dp))
            .padding(horizontal = 8.dp, vertical = 6.dp)
            .semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(Icons.Filled.GraphicEq, contentDescription = null, tint = CT.danger, modifier = Modifier.padding(top = 2.dp).size(16.dp))
        Text(
            text, fontSize = metrics.proseSize.sp, color = if (voice.partial.isEmpty()) CT.textTertiary else CT.textPrimary,
            maxLines = 3, overflow = TextOverflow.StartEllipsis, modifier = Modifier.weight(1f),
        )
    }
}

/** 发送 / 停止：32dp 圆，text-primary 底 + 面板色图标（桌面同款），不可发送时 30% 透明。 */
@Composable
private fun ActionButton(
    generating: Boolean,
    readOnly: Boolean,
    submitting: Boolean,
    enabled: Boolean,
    onStop: () -> Unit,
    onSend: () -> Unit,
) {
    if (generating) {
        Box(
            Modifier
                .size(32.dp)
                .clip(CircleShape)
                .background(CT.textPrimary)
                .clickable(enabled = !readOnly, role = Role.Button, onClick = onStop)
                .semantics { contentDescription = "停止本轮" },
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Filled.Stop, contentDescription = null, tint = CT.content, modifier = Modifier.size(16.dp))
        }
    } else {
        Box(
            Modifier
                .size(32.dp)
                .alpha(if (enabled || submitting) 1f else 0.3f)
                .clip(CircleShape)
                .background(CT.textPrimary)
                .clickable(enabled = enabled, role = Role.Button, onClick = onSend)
                .semantics { contentDescription = "发送" },
            contentAlignment = Alignment.Center,
        ) {
            if (submitting) {
                ChatSpinner(size = 16.dp, color = CT.content)
            } else {
                Icon(Icons.Filled.ArrowUpward, contentDescription = null, tint = CT.content, modifier = Modifier.size(18.dp))
            }
        }
    }
}
