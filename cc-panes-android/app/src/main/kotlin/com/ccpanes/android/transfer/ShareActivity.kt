package com.ccpanes.android.transfer

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.CCPanesApplication
import com.ccpanes.android.ui.FormRow
import com.ccpanes.core.TransferRules
import com.ccpanes.core.design.CCPanesTheme
import androidx.compose.foundation.isSystemInDarkTheme
import com.ccpanes.core.design.DK
import kotlinx.coroutines.launch

/**
 * 系统分享入口（其他应用 ▸ 分享 ▸ CC-Panes）：选一台已配对的电脑，把文件流式上传到电脑的 ~/.cc-panes/uploads/。
 * 只是一个对话框，不进首页；没有首页会话时自己按地址簿连。
 */
class ShareActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val container = (application as CCPanesApplication).container
        val center = container.transfers
        val files = sharedFiles(intent).map(center::outgoing) +
            listOfNotNull(sharedText(intent)?.let(center::outgoingText))
        setContent {
            CCPanesTheme(darkTheme = container.appearance.appearance.darkTheme ?: isSystemInDarkTheme()) {
                ShareDialog(center, container.session?.hub, files, onDone = ::finish)
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun sharedFiles(intent: Intent): List<Uri> = when (intent.action) {
        Intent.ACTION_SEND -> listOfNotNull(
            if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            else intent.getParcelableExtra(Intent.EXTRA_STREAM),
        )
        Intent.ACTION_SEND_MULTIPLE ->
            (if (Build.VERSION.SDK_INT >= 33) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
            else intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)).orEmpty()
        else -> emptyList()
    }

    /** 只分享了文字（没有文件）时把文字存成 .txt 发过去。 */
    private fun sharedText(intent: Intent): String? =
        intent.getStringExtra(Intent.EXTRA_TEXT)?.takeIf { it.isNotBlank() && sharedFiles(intent).isEmpty() }
}

@Composable
private fun ShareDialog(
    center: TransferCenter,
    hub: com.ccpanes.android.ConnectionHub?,
    files: List<OutgoingFile>,
    onDone: () -> Unit,
) {
    val engine = center.engine
    val scope = rememberCoroutineScope()
    var targets by remember { mutableStateOf<List<TransferTarget>?>(null) }
    var sending by remember { mutableStateOf<TransferTarget?>(null) }
    var result by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) { targets = center.availableTargets(hub) }

    val total = files.sumOf { maxOf(it.size, 0) }
    val summary = when (files.size) {
        0 -> "没有可发送的文件"
        1 -> files.single().name + (if (total > 0) " · ${TransferRules.humanSize(total)}" else "")
        else -> "${files.size} 个文件" + (if (total > 0) " · ${TransferRules.humanSize(total)}" else "")
    }

    AlertDialog(
        onDismissRequest = { if (sending == null || result != null) onDone() },
        icon = { if (result != null) Icon(Icons.Filled.CheckCircle, contentDescription = null) },
        title = { Text(if (result != null) "发送结果" else "发送到电脑") },
        text = {
            Column {
                Text(summary, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(bottom = 12.dp))
                val list = targets
                when {
                    result != null -> Text(result.orEmpty())
                    sending != null -> {
                        val active = engine.progress.values.firstOrNull()
                        Text("正在发送到 ${sending?.name}…", color = DK.colors.secondary)
                        if (active != null && active >= 0f) {
                            LinearProgressIndicator(progress = { active }, modifier = Modifier.fillMaxWidth().padding(top = 8.dp))
                        } else {
                            LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 8.dp))
                        }
                    }
                    files.isEmpty() -> Unit
                    list == null -> CircularProgressIndicator(Modifier.size(24.dp))
                    list.isEmpty() -> Text("没有能连上的已配对电脑。确认电脑上 CC-Panes 在运行、手机和电脑在同一网络（或 Tailscale）。")
                    else -> for (target in list) {
                        TargetRow(target) {
                            sending = target
                            scope.launch {
                                val failed = engine.send(target, files)
                                result = if (failed == 0) {
                                    "已发送到 ${target.name} 的 ~/.cc-panes/uploads/"
                                } else {
                                    val error = engine.records.firstOrNull { it.computerId == target.computerId }?.error
                                    "$failed 个文件发送失败" + (error?.let { "：$it" } ?: "")
                                }
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            if (result != null || files.isEmpty()) TextButton(onClick = onDone) { Text("完成") }
        },
        dismissButton = {
            if (sending == null && result == null && files.isNotEmpty()) TextButton(onClick = onDone) { Text("取消") }
        },
    )
}

@Composable
private fun TargetRow(target: TransferTarget, onClick: () -> Unit) {
    FormRow(onClick = onClick) {
        Icon(Icons.Filled.Computer, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(22.dp))
        Text(target.name, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}
