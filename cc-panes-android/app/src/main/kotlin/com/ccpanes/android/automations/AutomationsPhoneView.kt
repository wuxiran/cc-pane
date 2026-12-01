package com.ccpanes.android.automations

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.EditNote
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.SearchField
import com.ccpanes.android.mirror.UnavailableView
import com.ccpanes.android.mirror.tertiaryText
import com.ccpanes.core.APIClient
import com.ccpanes.core.Workspace
import com.ccpanes.core.design.DK
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * 定时任务页要用到的一台**在线**电脑（iOS 的 `ComputerLink` 里这一页读的部分）。
 *
 * @param api 该电脑的 REST 客户端；连接尚未就绪时为 null（页面显示「电脑未连接」，就绪后自动重载）。
 * @param workspaces 该电脑的工作空间（`WorkspacesModel.workspaces`），编辑表单选目录用。
 */
data class AutomationsComputer(
    val id: String,
    val name: String,
    val api: APIClient?,
    val workspaces: List<Workspace> = emptyList(),
)

/**
 * 手机的定时任务（电脑面板 →「定时任务」）：列表 → 详情；新建 / 编辑走底部 sheet 表单，新建可从模板开始。
 * 多台电脑在线时顶栏菜单切换电脑。整页自带顶栏。
 *
 * @param computers 在线的电脑（外壳按 `status.isOnline` 过滤后传入）。
 * @param onBack 顶栏返回；null = 不显示返回按钮。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AutomationsPhoneView(
    computers: List<AutomationsComputer>,
    modifier: Modifier = Modifier,
    onBack: (() -> Unit)? = null,
) {
    var computerId by rememberSaveable { mutableStateOf<String?>(null) }
    val link = computers.firstOrNull { it.id == computerId } ?: computers.firstOrNull()
    val switcher: @Composable () -> Unit = {
        if (computers.size > 1) {
            var open by remember { mutableStateOf(false) }
            Box {
                IconButton(onClick = { open = true }) { Icon(Icons.Filled.Computer, contentDescription = "切换电脑") }
                DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                    for (other in computers) {
                        DropdownMenuItem(
                            text = { Text(other.name) },
                            leadingIcon = {
                                Icon(if (other.id == link?.id) Icons.Filled.Check else Icons.Filled.Computer, contentDescription = null)
                            },
                            onClick = {
                                open = false
                                computerId = other.id
                            },
                        )
                    }
                }
            }
        }
    }
    if (link == null) {
        Scaffold(
            modifier = modifier,
            containerColor = DK.canvas,
            topBar = { AutomationsTopBar("定时任务", onBack) {} },
        ) { padding ->
            UnavailableView(
                "没有在线的电脑", Icons.Filled.Computer, Modifier.padding(padding),
                description = "定时任务保存在电脑端的 CC-Panes 里，连上电脑后再来。",
            )
        }
    } else {
        key(link.id) { AutomationsPhoneList(link, modifier, onBack, switcher) }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AutomationsTopBar(title: String, onBack: (() -> Unit)?, actions: @Composable () -> Unit) {
    TopAppBar(
        title = { Text(title, style = IosText.headline, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        navigationIcon = {
            if (onBack != null) {
                IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回") }
            }
        },
        actions = { actions() },
        colors = TopAppBarDefaults.topAppBarColors(containerColor = DK.canvas, scrolledContainerColor = DK.canvas),
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AutomationsPhoneList(
    link: AutomationsComputer,
    modifier: Modifier,
    onBack: (() -> Unit)?,
    switcher: @Composable () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val model = remember { AutomationsModel(scope, link.api) }
    var draft by remember { mutableStateOf<AutomationDraft?>(null) }
    var pickingTemplate by remember { mutableStateOf(false) }
    var detailId by rememberSaveable { mutableStateOf<String?>(null) }
    var query by rememberSaveable { mutableStateOf("") }
    var refreshing by remember { mutableStateOf(false) }
    val workspaces = link.workspaces

    LaunchedEffect(link.api) {
        model.attach(link.api)
        model.reload()
        while (true) {
            delay(15.seconds)
            model.reload()
        }
    }

    fun edit(def: AutomationDef) {
        draft = AutomationDraft(def, inferredWorkspace = inferAutomationWorkspace(workspaces, def.cwd))
    }

    fun startNew(template: AutomationTemplate?) {
        val workspace = workspaces.firstOrNull()
        val next = AutomationDraft(
            engineId = model.defaultEngineId, workspaceName = workspace?.name ?: "",
            cwd = workspace?.projects?.firstOrNull()?.path ?: "",
        )
        draft = if (template != null) next.apply(template) else next
    }

    Box(modifier.fillMaxSize()) {
        val detail = detailId
        if (detail != null) {
            BackHandler { detailId = null }
            val def = model.defs.firstOrNull { it.id == detail }
            LaunchedEffect(detail) { model.loadRuns(detail) }
            Scaffold(
                containerColor = DK.canvas,
                topBar = {
                    AutomationsTopBar(def?.name ?: "定时任务", onBack = { detailId = null }) {
                        if (def != null) {
                            IconButton(onClick = { model.requestRunNow(def.id) }, modifier = Modifier.testTag("automation.runNow")) {
                                Icon(Icons.Filled.PlayArrow, contentDescription = "立即运行")
                            }
                            IconButton(onClick = { edit(def) }, modifier = Modifier.testTag("automation.edit")) {
                                Icon(Icons.Filled.Edit, contentDescription = "编辑")
                            }
                        }
                    }
                },
            ) { padding ->
                if (def != null) {
                    AutomationDetailView(
                        def = def, engineLabel = model.engineLabel(def.engineId),
                        workspaceName = def.workspaceName ?: inferAutomationWorkspace(workspaces, def.cwd),
                        runs = model.runs,
                        onToggleEnabled = { model.requestSetEnabled(def, it) },
                        onRunNow = { model.requestRunNow(def.id) },
                        onEdit = { edit(def) },
                        modifier = Modifier.padding(padding), compact = true,
                    )
                } else {
                    UnavailableView("任务不存在", Icons.Filled.Schedule, Modifier.padding(padding))
                }
            }
        } else {
            Scaffold(
                containerColor = DK.canvas,
                topBar = {
                    AutomationsTopBar("定时任务", onBack) {
                        switcher()
                        var open by remember { mutableStateOf(false) }
                        Box {
                            IconButton(onClick = { open = true }, modifier = Modifier.testTag("automation.new")) {
                                Icon(Icons.Filled.Add, contentDescription = "新建任务")
                            }
                            DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                                DropdownMenuItem(
                                    text = { Text("空白任务") },
                                    leadingIcon = { Icon(Icons.Filled.EditNote, contentDescription = null) },
                                    onClick = {
                                        open = false
                                        startNew(null)
                                    },
                                )
                                DropdownMenuItem(
                                    text = { Text("从模板新建…") },
                                    leadingIcon = { Icon(Icons.Filled.GridView, contentDescription = null) },
                                    onClick = {
                                        open = false
                                        pickingTemplate = true
                                    },
                                )
                            }
                        }
                    }
                },
            ) { padding ->
                PullToRefreshBox(
                    isRefreshing = refreshing,
                    onRefresh = {
                        scope.launch {
                            refreshing = true
                            try {
                                model.reload()
                            } finally {
                                refreshing = false
                            }
                        }
                    },
                    modifier = Modifier.padding(padding).fillMaxSize(),
                ) {
                    val groups = automationGroups(model.defs, query)
                    LazyColumn(
                        Modifier.fillMaxSize(),
                        contentPadding = PaddingValues(start = DK.gutter, end = DK.gutter, bottom = 32.dp),
                        verticalArrangement = Arrangement.spacedBy(18.dp),
                    ) {
                        item(key = "search") {
                            SearchField(query, { query = it }, placeholder = "按名称或 Prompt 搜索", modifier = Modifier.fillMaxWidth())
                        }
                        val error = model.loadError
                        if (error != null && model.defs.isEmpty()) {
                            item(key = "error") {
                                FormSection(null) {
                                    Row(
                                        Modifier.padding(16.dp),
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Icon(Icons.Filled.Warning, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(20.dp))
                                        Text(error, color = DK.colors.secondary, style = IosText.body)
                                    }
                                }
                            }
                        } else if (model.loaded && model.defs.isEmpty()) {
                            item(key = "empty") {
                                FormSection(null) {
                                    Text(
                                        "还没有任务。点右上角「＋」从模板开始。", color = DK.colors.secondary,
                                        style = IosText.body, modifier = Modifier.padding(16.dp),
                                    )
                                }
                            }
                        }
                        for ((title, items) in groups) {
                            item(key = "group:$title") {
                                FormSection(title) {
                                    items.forEachIndexed { index, def ->
                                        if (index > 0) RowDivider()
                                        AutomationRow(
                                            def, model.lastRuns[def.id],
                                            onToggle = { model.requestSetEnabled(def, it) },
                                            modifier = Modifier.clickable { detailId = def.id },
                                            showsChevron = true,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        AutomationAlerts(model, Modifier.align(Alignment.BottomCenter))
    }

    draft?.let { current ->
        ModalBottomSheet(
            onDismissRequest = { draft = null },
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
            containerColor = DK.canvas,
        ) {
            AutomationEditorView(
                draft = current, onDraftChange = { draft = it }, engines = model.engines, workspaces = workspaces,
                saving = model.saving, onCancel = { draft = null },
                onSave = { model.requestSave(current) { draft = null } },
            )
        }
    }
    if (pickingTemplate) {
        ModalBottomSheet(
            onDismissRequest = { pickingTemplate = false },
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
            containerColor = DK.canvas,
        ) {
            Column {
                Box(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
                    TextButton(onClick = { pickingTemplate = false }, modifier = Modifier.align(Alignment.CenterStart)) { Text("取消") }
                    Text("从模板新建", style = IosText.headline, modifier = Modifier.align(Alignment.Center))
                }
                AutomationTemplateGallery(onPick = { template ->
                    pickingTemplate = false
                    startNew(template)
                })
            }
        }
    }
}

/** 列表分组：按名称 / Prompt 过滤后分「已开启」「已暂停」，空组不出。 */
fun automationGroups(defs: List<AutomationDef>, query: String): List<Pair<String, List<AutomationDef>>> {
    val needle = query.trimSpaces().lowercase()
    val filtered = if (needle.isEmpty()) defs else defs.filter { "${it.name}\n${it.prompt}".lowercase().contains(needle) }
    return listOf("已开启" to filtered.filter { it.enabled }, "已暂停" to filtered.filter { !it.enabled })
        .filter { it.second.isNotEmpty() }
}

/** 列表行：名称 + 「下次运行 · 日程」+ 上次运行状态；右侧启用开关。 */
@Composable
fun AutomationRow(
    def: AutomationDef,
    lastRun: AutomationRun?,
    onToggle: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    showsChevron: Boolean = false,
) {
    val schedule = AutomationSchedule.describe(def.schedule)
    val scheduleLine = if (def.enabled) "${AutomationSchedule.describeNextRun(def.nextRunAt)} · $schedule" else schedule
    Row(
        modifier.fillMaxWidth().padding(start = 16.dp, end = 10.dp, top = 8.dp, bottom = 8.dp).testTag("automation.row." + def.name),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(
                def.name.ifEmpty { "新建任务" }, style = IosText.body, maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = if (def.enabled) MaterialTheme.colorScheme.onSurface else DK.colors.secondary,
            )
            Text(scheduleLine, color = tertiaryText, style = IosText.caption, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (lastRun != null) {
                Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(6.dp).background(lastRun.tone.color, CircleShape))
                    Text(
                        "上次运行 · ${lastRun.label}", color = DK.colors.secondary, style = IosText.caption2,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Switch(def.enabled, onToggle, modifier = Modifier.semantics { contentDescription = "启用 ${def.name}" })
        if (showsChevron) {
            Icon(Icons.Filled.ChevronRight, contentDescription = null, tint = tertiaryText, modifier = Modifier.size(18.dp))
        }
    }
}

/** 操作失败弹窗 + 「已开始运行」提示。 */
@Composable
fun AutomationAlerts(model: AutomationsModel, modifier: Modifier = Modifier) {
    model.actionError?.let { message ->
        AlertDialog(
            onDismissRequest = { model.actionError = null },
            confirmButton = { TextButton(onClick = { model.actionError = null }) { Text("好") } },
            title = { Text("操作失败") },
            text = { Text(message) },
        )
    }
    model.notice?.let { notice ->
        LaunchedEffect(notice) {
            delay(2.seconds)
            model.notice = null
        }
        Text(
            notice, style = IosText.subheadline.copy(fontWeight = FontWeight.Medium),
            modifier = modifier
                .padding(bottom = 24.dp)
                .background(MaterialTheme.colorScheme.surfaceContainerHigh, CircleShape)
                .padding(horizontal = 16.dp, vertical = 10.dp),
        )
    }
}
