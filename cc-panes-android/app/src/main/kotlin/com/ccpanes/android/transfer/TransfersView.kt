package com.ccpanes.android.transfer

import android.Manifest
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CloudOff
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.FileDownload
import androidx.compose.material.icons.filled.FileUpload
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.ui.FormDivider
import com.ccpanes.android.ui.FormRow
import com.ccpanes.android.ui.FormSection
import com.ccpanes.android.ui.NoticeRow
import com.ccpanes.android.ui.PageTopBar
import com.ccpanes.android.ui.readableWidth
import com.ccpanes.core.TransferRules
import com.ccpanes.core.design.DK
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlinx.coroutines.launch

/** 传输页（电脑面板 ▸ 传输）：收到 / 发出两栏，进度、打开、分享、删除；右上角「发送文件到电脑」。 */
@Composable
fun TransfersView(center: TransferCenter, hub: ConnectionHub, onBack: () -> Unit, modifier: Modifier = Modifier) {
    val engine = center.engine
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var tab by remember { mutableStateOf(0) }
    var picked by remember { mutableStateOf<List<OutgoingFile>?>(null) }
    var message by remember { mutableStateOf<String?>(null) }

    val notifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    LaunchedEffect(Unit) {
        engine.markSeen()
        center.pollSoon()
        if (Build.VERSION.SDK_INT >= 33) notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
    // 停在本页时新收到的也算看过
    LaunchedEffect(engine.unseen) { if (engine.unseen > 0) engine.markSeen() }

    val targets = center.onlineTargets(hub).filter { it.computerId !in engine.unsupported }
    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) picked = uris.map(center::outgoing)
    }

    fun send(target: TransferTarget, files: List<OutgoingFile>) {
        tab = 1
        scope.launch {
            val failed = engine.send(target, files)
            message = if (failed == 0) "已发送 ${files.size} 个文件到 ${target.name}" else "$failed 个文件发送失败"
        }
    }

    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = {
            PageTopBar("传输", onBack) {
                IconButton(onClick = { pickFiles.launch(arrayOf("*/*")) }, enabled = targets.isNotEmpty()) {
                    Icon(Icons.Filled.FileUpload, contentDescription = "发送文件到电脑")
                }
            }
        },
    ) { padding ->
        Box(Modifier.fillMaxSize().padding(padding), Alignment.TopCenter) {
            Column(Modifier.readableWidth().verticalScroll(rememberScrollState()).padding(bottom = 24.dp)) {
                FormSection(plain = true) {
                    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                        listOf("收到", "发出").forEachIndexed { index, label ->
                            SegmentedButton(
                                selected = tab == index, onClick = { tab = index },
                                shape = SegmentedButtonDefaults.itemShape(index, 2),
                            ) { Text(label) }
                        }
                    }
                }
                val unsupportedNames = hub.links.filter { it.id in engine.unsupported }.map { hub.name(it.id) }
                if (unsupportedNames.isNotEmpty()) {
                    FormSection {
                        NoticeRow(
                            "${unsupportedNames.joinToString("、")} 的 CC-Panes 版本太旧，不支持文件传输，请升级电脑端",
                            icon = Icons.Filled.CloudOff, color = DK.colors.orange,
                        )
                    }
                }
                message?.let { FormSection { NoticeRow(it, color = DK.colors.secondary) } }

                val list = engine.records.filter { it.isReceived == (tab == 0) }
                if (list.isEmpty()) {
                    FormSection(
                        footer = if (tab == 0) {
                            "电脑上右键文件选「发到手机」，或让 Claude 调用 send_to_phone，文件会自动下载到「下载/CC-Panes/<电脑名>」。"
                        } else {
                            "点右上角上传按钮选文件，或在其他应用里「分享 → CC-Panes」，文件会存到电脑的 ~/.cc-panes/uploads/。"
                        },
                    ) {
                        FormRow { Text(if (tab == 0) "还没有收到文件" else "还没有发出文件", color = DK.colors.secondary, style = IosText.body) }
                    }
                } else {
                    FormSection {
                        list.forEachIndexed { index, record ->
                            if (index > 0) FormDivider(inset = 50.dp)
                            TransferRow(
                                record, engine.progress[record.id],
                                onOpen = { center.open(context, record) },
                                onShare = { center.share(context, record) },
                                onDelete = {
                                    scope.launch { engine.remove(record, hub.link(record.computerId)?.api) }
                                },
                            )
                        }
                    }
                }
            }
        }
    }

    picked?.let { files ->
        when {
            targets.isEmpty() -> {
                picked = null
                message = "没有在线的电脑"
            }
            targets.size == 1 -> {
                picked = null
                send(targets.single(), files)
            }
            else -> AlertDialog(
                onDismissRequest = { picked = null },
                title = { Text("发送到哪台电脑？") },
                text = {
                    Column {
                        for (target in targets) {
                            TextButton(onClick = {
                                picked = null
                                send(target, files)
                            }) { Text(target.name) }
                        }
                    }
                },
                confirmButton = {},
                dismissButton = { TextButton(onClick = { picked = null }) { Text("取消") } },
            )
        }
    }
}

@Composable
private fun TransferRow(
    record: TransferRecord,
    progress: Float?,
    onOpen: () -> Unit,
    onShare: () -> Unit,
    onDelete: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val openable = record.isReceived && record.state == TransferRecord.State.Done && record.uri != null
    FormRow(onClick = if (openable) onOpen else null) {
        Icon(
            when (record.state) {
                TransferRecord.State.Failed, TransferRecord.State.Expired -> Icons.Filled.ErrorOutline
                TransferRecord.State.Downloading -> Icons.Filled.FileDownload
                TransferRecord.State.Uploading -> Icons.Filled.FileUpload
                TransferRecord.State.Done -> Icons.Filled.Description
            },
            contentDescription = null,
            tint = if (record.state == TransferRecord.State.Failed || record.state == TransferRecord.State.Expired) DK.colors.red
            else MaterialTheme.colorScheme.primary,
            modifier = Modifier.size(22.dp),
        )
        Column(Modifier.weight(1f)) {
            Text(record.fileName, style = IosText.body, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(subtitle(record), color = DK.colors.secondary, style = IosText.caption, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (progress != null) {
                if (progress >= 0f) LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth().padding(top = 4.dp))
                else LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 4.dp))
            }
        }
        Box {
            IconButton(onClick = { menu = true }) { Icon(Icons.Filled.MoreVert, contentDescription = "更多") }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                if (openable) {
                    DropdownMenuItem(text = { Text("打开") }, onClick = { menu = false; onOpen() })
                    DropdownMenuItem(text = { Text("分享") }, onClick = { menu = false; onShare() })
                }
                DropdownMenuItem(
                    text = { Text(if (record.isReceived) "删除（含文件）" else "删除记录", color = DK.colors.red) },
                    onClick = { menu = false; onDelete() },
                )
            }
        }
    }
}

private val timeFormat = SimpleDateFormat("M月d日 HH:mm", Locale.CHINA)

private fun subtitle(record: TransferRecord): String {
    val parts = mutableListOf<String>()
    parts += if (record.isReceived) "来自 ${record.computerName}" else "发到 ${record.computerName}"
    if (record.size > 0) parts += TransferRules.humanSize(record.size)
    parts += when (record.state) {
        TransferRecord.State.Downloading -> "下载中"
        TransferRecord.State.Uploading -> "上传中"
        TransferRecord.State.Done -> timeFormat.format(Date(record.createdAt))
        TransferRecord.State.Failed -> record.error ?: "失败"
        TransferRecord.State.Expired -> "已过期"
    }
    val line = parts.joinToString(" · ")
    val extra = record.note?.takeIf { it.isNotBlank() } ?: record.remotePath?.takeIf { !record.isReceived && record.state == TransferRecord.State.Done }
    return if (extra != null) "$line\n$extra" else line
}
