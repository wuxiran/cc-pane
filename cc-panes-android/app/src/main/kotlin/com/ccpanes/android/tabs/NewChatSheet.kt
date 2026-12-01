package com.ccpanes.android.tabs

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.launch.LaunchProjectPicker
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.ui.FormDivider
import com.ccpanes.android.ui.FormRow
import com.ccpanes.android.ui.FormSection
import com.ccpanes.android.ui.NoticeRow
import com.ccpanes.chat.ChatRoute
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.LaunchTarget
import com.ccpanes.core.LaunchUnavailableError
import com.ccpanes.core.abbreviatePath
import com.ccpanes.core.design.DK
import com.ccpanes.local.LocalChatListItem
import com.ccpanes.local.LocalEnvironment
import com.ccpanes.local.ui.LocalNewChatSection
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.launch

private const val LAST_COMPUTER_KEY = "ccpanes.lastChatComputer"
private const val LAST_LOCAL_PROVIDER_KEY = "ccpanes.lastLocalProvider"

/**
 * 新建对话：选电脑（含伪电脑「本机 Android」；默认上次用的）+ 选引擎（/api/acp/engines）+ 选位置。
 * 位置与桌面同口径：默认在工作空间上开（Agent Chat 常驻工作空间 → 默认工作空间），项目可选（`LaunchTarget`）。
 * 选「本机」时改为选本机供应商 + 模型，对话在手机上直连 LLM API（docs/112 §6）。
 *
 * @param prefs 记住上次用的电脑 / 本机供应商。
 * @param onManageLocal 「管理本机模型」：外壳关掉本页并打开本机模型页。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NewChatSheet(
    hub: ConnectionHub,
    local: LocalEnvironment,
    prefs: KeyValueStore,
    onCreated: (ChatRoute) -> Unit,
    onDismiss: () -> Unit,
    onManageLocal: () -> Unit,
    preset: LaunchTarget? = null,
) {
    val scope = rememberCoroutineScope()
    val localId = LocalChatListItem.computerId
    // 能新建对话的电脑：在线、支持对话、可写。
    val candidates = hub.links.filter { it.status.isOnline && !it.chatsUnsupported && !it.hostDown && it.canWrite }
    var computerId by remember { mutableStateOf("") }
    var engineId by remember { mutableStateOf<String?>(null) }
    // 选中的工作空间 id（null = 默认落点）与项目 id（null = 工作空间本身）。
    var workspaceId by remember { mutableStateOf<String?>(null) }
    var projectId by remember { mutableStateOf<String?>(null) }
    var creating by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var localProviderId by remember { mutableStateOf("") }
    var localModelId by remember { mutableStateOf("") }
    val isLocal = computerId == localId

    val link = hub.link(computerId)
    val model = link?.chats
    val workspaces = link?.workspaces
    // 已安装优先（与桌面 EnginePicker 同口径）。
    val sortedEngines: List<AcpEngineInfo> = model?.engines.orEmpty().let { all -> all.filter { it.available } + all.filter { !it.available } }

    // 当前落点：所选工作空间（找不到时用入口带进来的）→ 桌面默认落点；项目可选。
    val list = workspaces?.workspaces.orEmpty()
    val chosen = workspaceId?.let { id -> list.firstOrNull { it.id == id } ?: preset?.workspace?.takeIf { it.id == id } }
    val target = (chosen ?: LaunchTarget.defaultChatWorkspace(list))?.let { ws ->
        LaunchTarget(computerId, ws, projectId?.let { id -> ws.projects.firstOrNull { it.id == id } })
    }

    fun selectDefaultLocal() {
        if (local.providers.provider(localProviderId) != null && local.providers.hasKey(localProviderId)) return
        local.defaultSelection(last = prefs.string(LAST_LOCAL_PROVIDER_KEY))?.let { pick ->
            localProviderId = pick.provider.id
            localModelId = pick.model
        }
    }

    LaunchedEffect(computerId) {
        if (computerId.isEmpty()) {
            if (preset != null && candidates.any { it.id == preset.computerId }) {
                workspaceId = preset.workspace.id
                projectId = preset.project?.id
                computerId = preset.computerId
                return@LaunchedEffect
            }
            val last = prefs.string(LAST_COMPUTER_KEY).orEmpty()
            computerId = candidates.firstOrNull { it.id == last }?.id
                ?: if (last == localId || candidates.isEmpty()) localId else candidates.first().id
            return@LaunchedEffect
        }
        if (isLocal) {
            selectDefaultLocal()
            return@LaunchedEffect
        }
        engineId = null
        if (preset?.computerId != computerId || workspaceId != preset?.workspace?.id) {
            workspaceId = null
            projectId = null
        }
        if (model != null && model.engines.isEmpty()) model.reload()
        if (engineId == null) engineId = model?.engines.orEmpty().firstOrNull { it.available }?.id
        if (workspaces != null && workspaces.workspaces.isEmpty()) workspaces.reload()
    }

    val canStart = if (isLocal) {
        localProviderId.isNotEmpty() && localModelId.isNotBlank()
    } else {
        engineId != null && target?.chatCwd != null
    }

    fun create() {
        if (isLocal) {
            val chat = local.chats.create(providerId = localProviderId, modelId = localModelId.trim())
            prefs.set(LAST_COMPUTER_KEY, localId)
            prefs.set(LAST_LOCAL_PROVIDER_KEY, localProviderId)
            onCreated(ChatRoute(chat.id, chat.title, LocalEnvironment.engineId, localId))
            return
        }
        val engine = engineId ?: return
        val cwd = target?.chatCwd ?: return
        val chats = model ?: return
        scope.launch {
            creating = true
            try {
                val route = chats.create(engineId = engine, cwd = cwd)
                prefs.set(LAST_COMPUTER_KEY, computerId)
                onCreated(route)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                error = e.message ?: e.toString()
            } finally {
                creating = false
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = DK.canvas,
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).navigationBarsPadding().imePadding().padding(bottom = 12.dp)) {
            Box(Modifier.fillMaxWidth().padding(horizontal = 8.dp)) {
                TextButton(onClick = onDismiss, modifier = Modifier.align(Alignment.CenterStart)) { Text("取消") }
                Text("新建对话", style = IosText.headline, modifier = Modifier.align(Alignment.Center))
                Box(Modifier.align(Alignment.CenterEnd)) {
                    if (creating) {
                        CircularProgressIndicator(Modifier.padding(end = 16.dp).size(20.dp), strokeWidth = 2.dp)
                    } else {
                        TextButton(onClick = ::create, enabled = canStart) { Text("开始") }
                    }
                }
            }
            FormSection(header = "在哪里运行") {
                for (candidate in candidates) {
                    ChoiceRow(hub.name(candidate.id), selected = computerId == candidate.id, icon = Icons.Filled.Computer) {
                        computerId = candidate.id
                    }
                    FormDivider(inset = 50.dp)
                }
                ChoiceRow(LocalChatListItem.computerName, selected = isLocal, icon = DK.deviceIcon) { computerId = localId }
            }
            if (isLocal) {
                LocalNewChatSection(
                    local, localProviderId, { localProviderId = it }, localModelId, { localModelId = it },
                    onManage = onManageLocal,
                )
            } else {
                FormSection(header = "引擎") {
                    if (sortedEngines.isEmpty()) {
                        FormRow { Text("加载中…", color = DK.colors.secondary, style = IosText.body) }
                    }
                    sortedEngines.forEachIndexed { index, engine ->
                        if (index > 0) FormDivider(inset = 60.dp)
                        FormRow(onClick = { engineId = engine.id }, enabled = engine.available) {
                            EngineIcon(engine.id, size = 34.dp)
                            Column(Modifier.weight(1f)) {
                                Text(engine.label, style = IosText.body)
                                if (!engine.available) {
                                    Text(
                                        engine.requirement, color = DK.colors.secondary, style = IosText.caption,
                                        maxLines = 2, overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                            if (engineId == engine.id) {
                                Icon(Icons.Filled.Check, contentDescription = "已选", tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(20.dp))
                            }
                        }
                    }
                }
                // 位置：工作空间（默认落点）+ 可选项目，与终端启动器同一套。
                FormSection(
                    header = "位置",
                    footer = target?.let { t ->
                        t.chatCwd?.let { "在 ${abbreviatePath(it)} 中开始。默认在工作空间上开（与电脑端一致），需要时可改到某个项目。" }
                            ?: LaunchUnavailableError().message
                    },
                ) {
                    if (target == null) {
                        FormRow {
                            Text(
                                if (workspaces?.loaded == true) "没有可用的工作空间" else "加载中…",
                                color = DK.colors.secondary, style = IosText.body,
                            )
                        }
                    } else {
                        val usable = LaunchTarget.chatWorkspaces(list)
                        val options = if (usable.any { it.id == target.workspace.id }) usable else listOf(target.workspace) + usable
                        var open by remember { mutableStateOf(false) }
                        Box {
                            FormRow(onClick = { open = true }) {
                                Icon(Icons.Filled.Layers, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(22.dp))
                                Text("工作空间", style = IosText.body, modifier = Modifier.weight(1f))
                                Text(target.workspace.launchLabel, color = DK.colors.secondary, style = IosText.body, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Icon(Icons.Filled.UnfoldMore, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(16.dp))
                            }
                            DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                                for (ws in options) {
                                    DropdownMenuItem(
                                        text = { Text(ws.launchLabel) },
                                        leadingIcon = {
                                            Icon(if (ws.isAgentChat) Icons.Filled.Memory else Icons.Filled.Layers, contentDescription = null)
                                        },
                                        trailingIcon = {
                                            if (ws.id == target.workspace.id) Icon(Icons.Filled.Check, contentDescription = "已选")
                                        },
                                        onClick = {
                                            open = false
                                            workspaceId = ws.id
                                            projectId = null
                                        },
                                    )
                                }
                            }
                        }
                        if (target.localProjects.isNotEmpty()) {
                            FormDivider()
                            LaunchProjectPicker(target, projectId, { projectId = it })
                        }
                    }
                }
            }
            error?.let { FormSection { NoticeRow(it) } }
        }
    }
}

@Composable
private fun ChoiceRow(label: String, selected: Boolean, icon: androidx.compose.ui.graphics.vector.ImageVector, onClick: () -> Unit) {
    FormRow(onClick = onClick) {
        Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(22.dp))
        Text(label, style = IosText.body, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        if (selected) {
            Icon(Icons.Filled.Check, contentDescription = "已选", tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(20.dp))
        }
    }
}
