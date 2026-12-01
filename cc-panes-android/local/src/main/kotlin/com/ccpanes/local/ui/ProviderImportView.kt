package com.ccpanes.local.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.KeyOff
import androidx.compose.material.icons.filled.RemoveCircleOutline
import androidx.compose.material.icons.filled.Sync
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.design.DK
import com.ccpanes.local.LocalEnvironment
import com.ccpanes.local.LocalProviderStore
import com.ccpanes.local.ProviderExportClient
import com.ccpanes.local.ProviderImportError
import com.ccpanes.local.ProviderImportTarget
import kotlinx.coroutines.launch

/** 导出码输入框的过滤：只留数字，最多 6 位。 */
internal fun filterExportCode(raw: String): String = raw.filter { it in '0'..'9' }.take(6)

/**
 * 从电脑导入供应商（docs/112 §6）：电脑端「设置 → 供应商 → 导出到手机」生成 6 位导出码，
 * 这里选一台已配对的电脑、输码，经设备令牌连接领取（含密钥），密钥直接写进密钥库。
 *
 * @param initialCode 调试用（对应 iOS 的 `-localImportCode`）：预填导出码，够 6 位且有目标电脑时自动提交一次。
 */
@Composable
fun ProviderImportView(
    targets: List<ProviderImportTarget>,
    env: LocalEnvironment,
    modifier: Modifier = Modifier,
    onBack: () -> Unit = {},
    initialCode: String = "",
) {
    var targetId by remember { mutableStateOf(targets.firstOrNull()?.id ?: "") }
    var code by remember { mutableStateOf(filterExportCode(initialCode)) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var summary by remember { mutableStateOf<LocalProviderStore.ImportSummary?>(null) }
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    val target = targets.firstOrNull { it.id == targetId }

    suspend fun redeem() {
        val current = targets.firstOrNull { it.id == targetId } ?: return
        busy = true
        error = null
        try {
            val payload = ProviderExportClient.redeem(current, code)
            summary = env.providers.importPayload(payload, computerId = current.id, computerName = current.name)
            code = ""
            focus.clearFocus()
        } catch (e: ProviderImportError) {
            error = e.errorDescription
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            error = "保存失败：${e.message ?: e.javaClass.simpleName}"
        } finally {
            busy = false
        }
    }

    // 电脑连上前 targets 可能为空：到达后补选第一台
    val ids = targets.map { it.id }
    LaunchedEffect(ids) {
        if (targetId !in ids) targetId = ids.firstOrNull() ?: ""
    }
    LaunchedEffect(targetId) {
        if (initialCode.isNotEmpty() && code.length == 6 && target != null && summary == null && !busy) redeem()
    }

    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = { FormTopBar(title = "从电脑导入", onBack = onBack) },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).imePadding().verticalScroll(rememberScrollState())) {
            if (targets.isEmpty()) {
                LocalFormSection {
                    IconLine(
                        Icons.Filled.KeyOff,
                        "没有在线且已配对的电脑。导出密钥只对用配对码配对过的连接开放（直连 / 网页登录不行）。",
                        DK.colors.secondary,
                    )
                }
            } else {
                LocalFormSection(
                    header = "导出码",
                    footer = "在电脑上打开「设置 → 供应商 → 导出到手机」，勾选要带到${BuildTarget.deviceNoun}的供应商并生成导出码（5 分钟内有效、只能用一次）。",
                ) {
                    if (targets.size > 1) {
                        FormPickerRow(label = "电脑", options = targets.map { it.id to it.name }, selected = targetId, onSelect = { targetId = it })
                        FormDivider()
                    } else if (target != null) {
                        FormRow {
                            Text("电脑", style = LT.body)
                            Spacer(Modifier.weight(1f))
                            Text(target.name, style = LT.body, color = DK.colors.secondary, maxLines = 1)
                        }
                        FormDivider()
                    }
                    FormTextField(
                        value = code, onValueChange = { code = filterExportCode(it) }, placeholder = "6 位导出码",
                        textStyle = LT.title2.copy(fontFeatureSettings = "tnum"), keyboardType = KeyboardType.Number,
                    )
                }
                LocalFormSection {
                    FormActionRow(
                        "导入", icon = null, onClick = { scope.launch { redeem() } },
                        enabled = !busy && code.length == 6 && target != null,
                        trailing = if (busy) {
                            { CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp) }
                        } else {
                            null
                        },
                    )
                }
            }
            error?.let { message ->
                LocalFormSection { IconLine(Icons.Filled.Warning, message, DK.colors.red) }
            }
            summary?.let { ResultSection(it) }
            Spacer(Modifier.height(24.dp))
        }
    }
}

@Composable
private fun IconLine(icon: ImageVector, text: String, color: Color, textColor: Color = color) {
    Row(
        Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(18.dp))
        Text(text, style = LT.footnote, color = textColor)
    }
}

@Composable
private fun ResultSection(summary: LocalProviderStore.ImportSummary) {
    val colors = DK.colors
    LocalFormSection(header = "导入结果") {
        for (name in summary.added) IconLine(Icons.Filled.CheckCircle, "$name（新增）", colors.green)
        for (name in summary.updated) IconLine(Icons.Filled.Sync, "$name（已更新）", colors.blue)
        for (item in summary.skipped) {
            Column {
                IconLine(Icons.Filled.RemoveCircleOutline, item.name, colors.secondary)
                Text(
                    item.reason, style = LT.caption, color = colors.secondary,
                    modifier = Modifier.padding(start = 44.dp, end = 16.dp, bottom = 8.dp),
                )
            }
        }
        if (summary.added.isEmpty() && summary.updated.isEmpty()) {
            Text(
                "没有可在${BuildTarget.deviceNoun}直连的供应商", style = LT.body, color = colors.secondary,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
            )
        }
    }
}
