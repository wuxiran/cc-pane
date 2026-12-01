package com.ccpanes.local.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.AddCircleOutline
import androidx.compose.material.icons.filled.ArrowCircleDown
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.KeyOff
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.design.DK
import com.ccpanes.local.LLMClient
import com.ccpanes.local.LLMError
import com.ccpanes.local.LLMProtocol
import com.ccpanes.local.LocalEnvironment
import com.ccpanes.local.LocalModel
import com.ccpanes.local.LocalProvider
import com.ccpanes.local.ProviderImportTarget
import kotlinx.coroutines.launch
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull

/**
 * 「本机模型」：手机直连用的供应商列表（名称 / 协议 / 地址 / 密钥状态），从电脑导入或手动添加。
 * 密钥只在密钥库；列表只显示「已存 / 没有」。
 *
 * 「从电脑导入」与编辑页在本页内以全屏弹层打开（iOS 是 push / sheet），外壳不需要为它们配路由。
 *
 * @param targets 可导入的电脑（在线且已配对）。
 * @param startImport 进来就打开导入页（对应 iOS 的 `-localImportCode`，配合 [importCode]）。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LocalProvidersView(
    env: LocalEnvironment,
    modifier: Modifier = Modifier,
    targets: List<ProviderImportTarget> = emptyList(),
    onBack: () -> Unit = {},
    startImport: Boolean = false,
    importCode: String = "",
) {
    var editing by remember { mutableStateOf<LocalProvider?>(null) }
    var adding by remember { mutableStateOf(false) }
    var importing by rememberSaveable { mutableStateOf(startImport) }
    val providers = env.providers.providers

    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = { FormTopBar(title = "本机模型", onBack = onBack) },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(rememberScrollState())) {
            LocalFormSection(
                header = "供应商",
                footer = "在「对话 → 新建 → 本机 ${BuildTarget.deviceName}」里使用。请求从这台 ${BuildTarget.deviceName} 直连供应商，不经过电脑；" +
                    "API Key 只保存在本机密钥库（不随备份迁移）。",
            ) {
                if (providers.isEmpty()) {
                    Text(
                        "还没有本机模型。从电脑导入，或手动填写 API Key。",
                        style = LT.footnote, color = DK.colors.secondary,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                    )
                }
                providers.forEachIndexed { index, provider ->
                    if (index > 0) FormDivider()
                    ProviderListRow(
                        provider = provider,
                        hasKey = env.providers.hasKey(provider.id),
                        onClick = { editing = provider },
                        onDelete = { env.providers.delete(provider.id) },
                    )
                }
            }
            LocalFormSection {
                FormActionRow("从电脑导入", Icons.Filled.Download, onClick = { importing = true })
                FormDivider()
                FormActionRow("手动添加", Icons.Filled.AddCircleOutline, onClick = { adding = true })
            }
            Spacer(Modifier.height(24.dp))
        }
    }

    if (importing) {
        FullScreenDialog(onDismiss = { importing = false }) {
            ProviderImportView(targets = targets, env = env, onBack = { importing = false }, initialCode = importCode)
        }
    }
    if (adding) {
        FullScreenDialog(onDismiss = { adding = false }) {
            LocalProviderEditor(provider = null, env = env, onDismiss = { adding = false })
        }
    }
    editing?.let { provider ->
        FullScreenDialog(onDismiss = { editing = null }) {
            LocalProviderEditor(provider = provider, env = env, onDismiss = { editing = null })
        }
    }
}

@Composable
internal fun FullScreenDialog(onDismiss: () -> Unit, content: @Composable () -> Unit) {
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxSize(), color = DK.canvas, content = content)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun FormTopBar(
    title: String,
    onBack: (() -> Unit)? = null,
    cancel: (() -> Unit)? = null,
    confirm: String? = null,
    confirmEnabled: Boolean = true,
    onConfirm: () -> Unit = {},
) {
    CenterAlignedTopAppBar(
        title = { Text(title, style = LT.headline, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        navigationIcon = {
            if (cancel != null) {
                TextButton(onClick = cancel) { Text("取消") }
            } else if (onBack != null) {
                IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回") }
            }
        },
        actions = {
            if (confirm != null) {
                TextButton(onClick = onConfirm, enabled = confirmEnabled) { Text(confirm, fontWeight = FontWeight.SemiBold) }
            }
        },
        colors = TopAppBarDefaults.topAppBarColors(containerColor = DK.canvas),
    )
}

/** 列表里的一行，点开编辑；长按出「删除」（iOS 是左滑删除）。 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ProviderListRow(provider: LocalProvider, hasKey: Boolean, onClick: () -> Unit, onDelete: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Box {
        Box(
            Modifier
                .fillMaxWidth()
                .combinedClickable(onClick = onClick, onLongClick = { menu = true }, onLongClickLabel = "删除")
                .padding(horizontal = 16.dp, vertical = 10.dp),
        ) { LocalProviderRow(provider, hasKey) }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            DropdownMenuItem(
                text = { Text("删除", color = DK.colors.red) },
                onClick = {
                    menu = false
                    onDelete()
                },
            )
        }
    }
}

@Composable
fun LocalProviderRow(provider: LocalProvider, hasKey: Boolean, modifier: Modifier = Modifier) {
    val colors = DK.colors
    val anthropic = provider.kind == LLMProtocol.Anthropic
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(
            Modifier.size(28.dp).background(if (anthropic) colors.orange else colors.teal, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Text(if (anthropic) "A" else "O", color = Color.White, style = LT.subheadline.copy(fontWeight = FontWeight.Bold))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(provider.name, style = LT.body, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                provider.sourceComputer?.let { SourceComputerChip(it) }
            }
            val host = provider.baseURL.toHttpUrlOrNull()?.host ?: provider.baseURL
            Text(
                "${provider.kind.shortLabel} · $host · ${provider.models.size} 个模型",
                style = LT.caption, color = colors.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
        Icon(
            if (hasKey) Icons.Filled.Key else Icons.Filled.KeyOff,
            contentDescription = if (hasKey) "密钥已存密钥库" else "没有密钥",
            tint = if (hasKey) colors.green else colors.orange,
            modifier = Modifier.size(14.dp),
        )
    }
}

/** 编辑页里的模型 id 列表：按换行 / 逗号切开，去空白、去空项。 */
internal fun parseModelIds(text: String): List<String> =
    text.split('\n', '\r', ',').map { it.trim() }.filter { it.isNotEmpty() }

/** 新增 / 编辑一个本机供应商。密钥框留空 = 不改（编辑时）。 */
@Composable
fun LocalProviderEditor(provider: LocalProvider?, env: LocalEnvironment, onDismiss: () -> Unit, modifier: Modifier = Modifier) {
    val original = provider
    var name by rememberSaveable { mutableStateOf(original?.name ?: "") }
    var kind by rememberSaveable { mutableStateOf(original?.kind ?: LLMProtocol.Anthropic) }
    var baseURL by rememberSaveable { mutableStateOf(original?.baseURL ?: LLMProtocol.Anthropic.defaultBaseURL) }
    var apiKey by remember { mutableStateOf("") } // 密钥不进 saved state
    var modelsText by rememberSaveable { mutableStateOf(original?.models?.joinToString("\n") { it.id } ?: "claude-opus-5-5") }
    var defaultModel by rememberSaveable {
        mutableStateOf(original?.defaultModelId ?: original?.models?.firstOrNull()?.id ?: "claude-opus-5-5")
    }
    var fetching by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    val models = parseModelIds(modelsText)
    val hasKey = original?.let { env.providers.hasKey(it.id) } ?: false
    val canSave = name.isNotBlank() && models.isNotEmpty() &&
        runCatching { LLMClient.endpoint(kind, baseURL) }.isSuccess &&
        (hasKey || apiKey.isNotBlank())

    fun save() {
        val base = original ?: LocalProvider(name = name, kind = kind, baseURL = baseURL)
        val labels = original?.models.orEmpty().associate { it.id to it.label }
        val updated = base.copy(
            name = name, kind = kind, baseURL = baseURL,
            models = models.map { LocalModel(id = it, label = labels[it]) },
            defaultModelId = if (defaultModel in models) defaultModel else models.firstOrNull(),
        )
        try {
            env.providers.save(updated, apiKey = apiKey.ifEmpty { null })
            onDismiss()
        } catch (e: Exception) {
            error = "保存失败：${e.message ?: e.javaClass.simpleName}"
        }
    }

    fun fetchModels() {
        val key = apiKey.ifEmpty { original?.let { env.providers.apiKey(it.id) } } ?: return
        fetching = true
        scope.launch {
            try {
                val list = env.chats.client.listModels(kind = kind, baseURL = baseURL, apiKey = key)
                if (list.isEmpty()) {
                    error = "服务端没有返回模型"
                } else {
                    modelsText = list.joinToString("\n") { it.id }
                    if (list.none { it.id == defaultModel }) defaultModel = list[0].id
                    error = null
                }
            } catch (e: LLMError) {
                error = "拉取失败：${e.errorDescription}"
            } finally {
                fetching = false
            }
        }
    }

    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = {
            FormTopBar(
                title = if (original == null) "添加本机模型" else "编辑",
                cancel = onDismiss, confirm = "保存", confirmEnabled = canSave, onConfirm = ::save,
            )
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).imePadding().verticalScroll(rememberScrollState())) {
            LocalFormSection(header = "名称") {
                FormTextField(value = name, onValueChange = { name = it }, placeholder = "如：我的中转站", keyboardType = KeyboardType.Text)
            }
            LocalFormSection(
                header = "接口",
                footer = if (kind == LLMProtocol.Anthropic) {
                    "填根地址（如 https://api.anthropic.com 或中转站地址），会请求 /v1/messages。"
                } else {
                    "填到 /v1 级（如 https://api.openai.com/v1），会请求 /chat/completions。"
                },
            ) {
                FormPickerRow(
                    label = "协议",
                    options = LLMProtocol.entries.map { it.rawValue to it.label },
                    selected = kind.rawValue,
                    onSelect = { raw ->
                        val next = LLMProtocol.fromRawValue(raw) ?: return@FormPickerRow
                        if (next != kind) {
                            if (baseURL.isEmpty() || baseURL == kind.defaultBaseURL) baseURL = next.defaultBaseURL
                            kind = next
                        }
                    },
                )
                FormDivider()
                FormTextField(value = baseURL, onValueChange = { baseURL = it }, placeholder = "Base URL", keyboardType = KeyboardType.Uri)
            }
            LocalFormSection(header = "API Key", footer = "只保存在本机密钥库，不写入文件、不随备份迁移。") {
                FormTextField(
                    value = apiKey, onValueChange = { apiKey = it },
                    placeholder = if (hasKey) "已存密钥库（留空不改）" else "粘贴 API Key",
                    keyboardType = KeyboardType.Password,
                    visualTransformation = PasswordVisualTransformation(),
                )
            }
            LocalFormSection(header = "模型") {
                FormTextField(
                    value = modelsText, onValueChange = { modelsText = it }, placeholder = "每行一个模型 id",
                    textStyle = LT.callout.copy(fontFamily = FontFamily.Monospace),
                    singleLine = false, minLines = 2, maxLines = 8,
                )
                if (models.isNotEmpty()) {
                    FormDivider()
                    FormPickerRow(label = "默认模型", options = models.map { it to it }, selected = defaultModel, onSelect = { defaultModel = it })
                }
                FormDivider()
                FormActionRow(
                    "从服务端拉取模型列表", Icons.Filled.ArrowCircleDown, onClick = ::fetchModels,
                    enabled = !fetching && (apiKey.isNotEmpty() || hasKey),
                    trailing = if (fetching) {
                        { CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp) }
                    } else {
                        null
                    },
                )
            }
            error?.let {
                Text(it, style = LT.footnote, color = DK.colors.red, modifier = Modifier.padding(horizontal = 32.dp, vertical = 8.dp))
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}
