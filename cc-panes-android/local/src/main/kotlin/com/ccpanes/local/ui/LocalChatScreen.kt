package com.ccpanes.local.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.KeyOff
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.StopCircle
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.design.DK
import com.ccpanes.local.LocalChat
import com.ccpanes.local.LocalChatListItem
import com.ccpanes.local.LocalEnvironment
import com.ccpanes.local.LocalMessage

/**
 * 本机对话页：复用远程对话的气泡 / Markdown / 思考折叠，底部输入框 + 发送 / 停止，
 * 标题栏菜单切换模型、改名、删除。每条回复下显示模型与 token 用量（服务端有回报时）。
 *
 * @param onBack 标题栏返回。
 * @param onDeleted 用户删除了这条对话（外壳负责出栈）。
 * @param autoSend 调试用（对应 iOS 的 `-localAutoSend`）：对话还是空的就自动发这一条。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LocalChatScreen(
    chatId: String,
    env: LocalEnvironment,
    modifier: Modifier = Modifier,
    onBack: () -> Unit = {},
    onDeleted: () -> Unit = {},
    autoSend: String? = null,
) {
    val store = env.chats
    val chat = store.chat(chatId)
    val generating = store.isGenerating(chatId)
    var draft by rememberSaveable(chatId) { mutableStateOf("") }
    var renaming by remember { mutableStateOf(false) }
    var newTitle by remember { mutableStateOf("") }
    var confirmDelete by remember { mutableStateOf(false) }

    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = {
            CenterAlignedTopAppBar(
                title = { TitleView(chat, env) },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回") }
                },
                actions = {
                    ChatMenu(
                        chat = chat, env = env, generating = generating,
                        onRename = {
                            newTitle = chat?.title ?: ""
                            renaming = true
                        },
                        onDelete = { confirmDelete = true },
                    )
                },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = DK.canvas),
            )
        },
        bottomBar = {
            if (chat != null) {
                Composer(
                    chat = chat, env = env, generating = generating, draft = draft, onDraftChange = { draft = it },
                    onSend = { if (store.send(chatId, draft)) draft = "" },
                    onStop = { store.cancel(chatId) },
                )
            }
        },
    ) { padding ->
        if (chat != null) {
            Transcript(chat, generating, onRetry = { store.retry(chatId) }, modifier = Modifier.fillMaxSize().padding(padding))
        } else {
            Column(
                Modifier.fillMaxSize().padding(padding),
                verticalArrangement = Arrangement.Center,
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Icon(Icons.Filled.Delete, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(48.dp))
                Spacer(Modifier.height(12.dp))
                Text("对话已删除", style = LT.title2.copy(fontWeight = FontWeight.Bold))
            }
        }
    }

    if (renaming) {
        AlertDialog(
            onDismissRequest = { renaming = false },
            title = { Text("重命名") },
            text = {
                OutlinedTextField(value = newTitle, onValueChange = { newTitle = it }, placeholder = { Text("标题") }, singleLine = true)
            },
            confirmButton = {
                TextButton(onClick = {
                    store.rename(chatId, newTitle)
                    renaming = false
                }) { Text("保存") }
            },
            dismissButton = { TextButton(onClick = { renaming = false }) { Text("取消") } },
        )
    }
    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text("删除这条本机对话？") },
            confirmButton = {
                TextButton(onClick = {
                    confirmDelete = false
                    store.delete(chatId)
                    onDeleted()
                }) { Text("删除", color = DK.colors.red) }
            },
            dismissButton = { TextButton(onClick = { confirmDelete = false }) { Text("取消") } },
        )
    }

    LaunchedEffect(chatId) {
        if (autoSend != null && store.chat(chatId)?.messages?.isEmpty() == true) store.send(chatId, autoSend)
    }
}

@Composable
private fun TitleView(chat: LocalChat?, env: LocalEnvironment) {
    val subtitle = if (chat == null) {
        LocalChatListItem.computerName
    } else {
        "${env.providers.provider(chat.providerId)?.name ?: "供应商已删除"} · ${chat.modelId}"
    }
    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(1.dp)) {
        Text(chat?.title ?: "本机对话", style = LT.headline, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(DK.deviceIcon, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(11.dp))
            Text(subtitle, style = LT.caption2, color = DK.colors.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun ChatMenu(chat: LocalChat?, env: LocalEnvironment, generating: Boolean, onRename: () -> Unit, onDelete: () -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    // iOS 是二级菜单；这里在同一个下拉里切到模型列表
    var pickingModel by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = {
            pickingModel = false
            expanded = true
        }) { Icon(Icons.Filled.MoreHoriz, contentDescription = "对话选项") }
        DropdownMenu(expanded = expanded && chat != null, onDismissRequest = { expanded = false }) {
            if (chat == null) return@DropdownMenu
            if (pickingModel) {
                for (provider in env.providers.providers) {
                    Text(
                        provider.name, style = LT.caption, color = DK.colors.secondary,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                    )
                    for (model in provider.models) {
                        val current = chat.providerId == provider.id && chat.modelId == model.id
                        DropdownMenuItem(
                            text = { Text(model.displayName) },
                            leadingIcon = {
                                if (current) Icon(Icons.Filled.Check, contentDescription = "当前") else Spacer(Modifier.size(24.dp))
                            },
                            onClick = {
                                expanded = false
                                env.chats.setModel(chat.id, providerId = provider.id, modelId = model.id)
                            },
                        )
                    }
                }
            } else {
                DropdownMenuItem(
                    text = { Text("切换模型") },
                    leadingIcon = { Icon(Icons.Filled.Memory, contentDescription = null) },
                    enabled = !generating,
                    onClick = { pickingModel = true },
                )
                DropdownMenuItem(
                    text = { Text("重命名") },
                    leadingIcon = { Icon(Icons.Filled.Edit, contentDescription = null) },
                    onClick = {
                        expanded = false
                        onRename()
                    },
                )
                val usage = chat.totalUsage
                if (!usage.isEmpty) {
                    HorizontalDivider()
                    Text(
                        "累计 ↑${usage.inputTokens ?: 0} ↓${usage.outputTokens ?: 0} tokens",
                        style = LT.footnote, color = DK.colors.secondary,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                    HorizontalDivider()
                }
                DropdownMenuItem(
                    text = { Text("删除对话", color = DK.colors.red) },
                    leadingIcon = { Icon(Icons.Filled.Delete, contentDescription = null, tint = DK.colors.red) },
                    onClick = {
                        expanded = false
                        onDelete()
                    },
                )
            }
        }
    }
}

@Composable
private fun Transcript(chat: LocalChat, generating: Boolean, onRetry: () -> Unit, modifier: Modifier = Modifier) {
    val listState = rememberLazyListState()
    val messages = chat.messages
    val lastId = messages.lastOrNull()?.id
    // 新消息 / 流式增量：贴到底部（末尾那个 1dp 的锚点）
    LaunchedEffect(messages.size, messages.lastOrNull()?.text?.length, messages.lastOrNull()?.thinking?.length) {
        val total = listState.layoutInfo.totalItemsCount
        if (total > 0) listState.scrollToItem(total - 1)
    }
    LazyColumn(
        modifier = modifier,
        state = listState,
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (messages.isEmpty()) {
            item(key = "empty") { EmptyHint(Modifier.padding(top = 60.dp)) }
        }
        items(messages, key = { it.id }) { message ->
            MessageRow(message, isLast = message.id == lastId, generating = generating, onRetry = onRetry)
        }
        item(key = "bottom") { Spacer(Modifier.height(1.dp)) }
    }
}

@Composable
private fun EmptyHint(modifier: Modifier = Modifier) {
    Column(
        modifier.fillMaxWidth().padding(horizontal = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(DK.deviceIcon, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(40.dp))
        Text("在${BuildTarget.deviceNoun}上直接对话", style = LT.headline)
        Text(
            "请求从这台 ${BuildTarget.deviceName} 直连供应商 API，不需要电脑在线。暂不支持工具调用与文件操作。",
            style = LT.footnote, color = DK.colors.secondary, textAlign = TextAlign.Center,
        )
    }
}

@Composable
private fun MessageRow(message: LocalMessage, isLast: Boolean, generating: Boolean, onRetry: () -> Unit) {
    when (message.role) {
        LocalMessage.Role.User -> LocalUserBubble(message.text)
        LocalMessage.Role.Assistant -> Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val thinking = message.thinking
            if (!thinking.isNullOrEmpty()) {
                LocalThoughtRow(text = thinking, done = !(isLast && generating) || message.text.isNotEmpty())
            }
            if (message.text.isNotEmpty()) {
                LocalMarkdown(message.text, Modifier.fillMaxWidth())
            } else if (isLast && generating && thinking.isNullOrEmpty()) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                    Text("等待回复…", style = LT.footnote, color = DK.colors.secondary)
                }
            }
            val error = message.error
            if (error != null) {
                ErrorRow(error, isLast = isLast, generating = generating, onRetry = onRetry)
            } else if (message.cancelled == true) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    LocalNoticeRow("已停止", Icons.Filled.StopCircle, Modifier.weight(1f))
                    if (isLast) RetryButton(enabled = !generating, onClick = onRetry)
                }
            }
            val parts = footerParts(message)
            if (parts.isNotEmpty()) {
                Text(
                    parts.joinToString(" · "),
                    style = LT.caption2.copy(fontFeatureSettings = "tnum"),
                    color = DK.colors.secondary.copy(alpha = 0.5f),
                )
            }
        }
    }
}

@Composable
private fun ErrorRow(error: String, isLast: Boolean, generating: Boolean, onRetry: () -> Unit) {
    val red = DK.colors.red
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier.fillMaxWidth().background(red.copy(alpha = 0.1f), RoundedCornerShape(12.dp)).padding(10.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(Icons.Filled.Warning, contentDescription = null, tint = red, modifier = Modifier.size(16.dp))
            Text(error, style = LT.footnote, color = red)
        }
        if (isLast) RetryButton(enabled = !generating, onClick = onRetry)
    }
}

@Composable
private fun RetryButton(enabled: Boolean, onClick: () -> Unit) {
    OutlinedButton(
        onClick = onClick,
        enabled = enabled,
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 12.dp, vertical = 4.dp),
        modifier = Modifier.height(32.dp),
    ) {
        Icon(Icons.Filled.Refresh, contentDescription = null, modifier = Modifier.size(14.dp))
        Spacer(Modifier.size(4.dp))
        Text("重试", style = LT.footnote.copy(fontWeight = FontWeight.SemiBold))
    }
}

/** 回复下方的小字：模型 · ↑输入 · ↓输出 · 已达长度上限。 */
internal fun footerParts(message: LocalMessage): List<String> = buildList {
    message.model?.let { add(it) }
    message.usage?.let { usage ->
        usage.inputTokens?.let { add("↑$it") }
        usage.outputTokens?.let { add("↓$it") }
    }
    if (message.stopReason == "max_tokens" || message.stopReason == "length") add("已达长度上限")
}

@Composable
private fun Composer(
    chat: LocalChat,
    env: LocalEnvironment,
    generating: Boolean,
    draft: String,
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
    onStop: () -> Unit,
) {
    val missingKey = !env.providers.hasKey(chat.providerId)
    var focused by remember { mutableStateOf(false) }
    val accent = MaterialTheme.colorScheme.primary
    val canSend = draft.isNotBlank()
    Column(
        Modifier
            .fillMaxWidth()
            .background(DK.canvas)
            .windowInsetsPadding(WindowInsets.ime.union(WindowInsets.navigationBars))
            .padding(start = 12.dp, end = 12.dp, top = 6.dp, bottom = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (missingKey) {
            Row(
                Modifier.padding(horizontal = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Filled.KeyOff, contentDescription = null, tint = DK.colors.orange, modifier = Modifier.size(14.dp))
                Text("这个供应商没有 API Key，去「电脑 → 本机模型」补上", style = LT.caption, color = DK.colors.orange)
            }
        }
        val shape = RoundedCornerShape(22.dp)
        Row(
            Modifier
                .fillMaxWidth()
                .background(DK.card, shape)
                .border(1.dp, if (focused) accent.copy(alpha = 0.5f) else MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f), shape)
                .padding(horizontal = 10.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.Bottom,
        ) {
            BasicTextField(
                value = draft,
                onValueChange = onDraftChange,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 4.dp, vertical = 6.dp)
                    .onFocusChanged { focused = it.isFocused },
                textStyle = LT.callout.copy(color = MaterialTheme.colorScheme.onSurface),
                cursorBrush = SolidColor(accent),
                maxLines = 6,
                decorationBox = { inner ->
                    Box {
                        if (draft.isEmpty()) {
                            Text(
                                "给 ${chat.modelId} 发消息", style = LT.callout, color = DK.colors.gray.copy(alpha = 0.7f),
                                maxLines = 1, overflow = TextOverflow.Ellipsis,
                            )
                        }
                        inner()
                    }
                },
            )
            if (generating) {
                Box(
                    Modifier
                        .size(32.dp)
                        .clip(CircleShape)
                        .background(DK.colors.red)
                        .clickable(onClick = onStop)
                        .semantics { contentDescription = "停止生成" },
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Filled.Stop, contentDescription = null, tint = Color.White, modifier = Modifier.size(16.dp)) }
            } else {
                Box(
                    Modifier
                        .size(32.dp)
                        .clip(CircleShape)
                        .background(if (canSend) accent else DK.colors.gray.copy(alpha = 0.4f))
                        .clickable(enabled = canSend, onClick = onSend)
                        .semantics { contentDescription = "发送" },
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Filled.ArrowUpward, contentDescription = null, tint = Color.White, modifier = Modifier.size(18.dp)) }
            }
        }
    }
}
