package com.ccpanes.android.settings

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.DesktopAccessDisabled
import androidx.compose.material.icons.filled.RemoveCircleOutline
import androidx.compose.material.icons.filled.Upgrade
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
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
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.ccpanes.android.AppModel
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.HomeStatus
import com.ccpanes.android.launch.MacPrivacyStatusRow
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.UnavailableView
import com.ccpanes.android.ui.ButtonRow
import com.ccpanes.android.ui.FormDivider
import com.ccpanes.android.ui.FormRow
import com.ccpanes.android.ui.FormSection
import com.ccpanes.android.ui.FormTextField
import com.ccpanes.android.ui.LabeledRow
import com.ccpanes.android.ui.NoticeRow
import com.ccpanes.android.ui.PageTopBar
import com.ccpanes.android.ui.readableWidth
import com.ccpanes.core.AddressBook
import com.ccpanes.core.Computer
import com.ccpanes.core.ComputerNaming
import com.ccpanes.core.addressString
import com.ccpanes.core.design.DK
import kotlinx.coroutines.launch

/** 单台电脑：改名、连接信息、地址增删、保持连接、重新连接、重新配对、删除。 */
@Composable
fun ComputerDetailView(model: AppModel, hub: ConnectionHub, computerId: String, onBack: () -> Unit, modifier: Modifier = Modifier) {
    val computer = model.computers.firstOrNull { it.id == computerId }
    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = { PageTopBar(if (computer == null) "电脑" else hub.name(computerId), onBack) },
    ) { padding ->
        if (computer == null) {
            UnavailableView("电脑已删除", Icons.Filled.DesktopAccessDisabled, Modifier.padding(padding))
        } else {
            Box(Modifier.fillMaxSize().padding(padding).imePadding(), Alignment.TopCenter) {
                ComputerDetailForm(model, hub, computer, onDeleted = onBack)
            }
        }
    }
}

@Composable
private fun ComputerDetailForm(model: AppModel, hub: ConnectionHub, computer: Computer, onDeleted: () -> Unit) {
    val scope = rememberCoroutineScope()
    val id = computer.id
    var name by remember(id) { mutableStateOf(if (ComputerNaming.isAutoName(computer)) "" else computer.name) }
    var newAddress by remember { mutableStateOf("") }
    var addError by remember { mutableStateOf<String?>(null) }
    var repair by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }
    // 离开页面时保存改过的名字（同 iOS onDisappear）
    val latestName by rememberUpdatedState(name)
    DisposableEffect(id) {
        onDispose { if (latestName.isNotBlank()) model.rename(id, latestName) }
    }

    Column(Modifier.readableWidth().verticalScroll(rememberScrollState()).padding(bottom = 24.dp)) {
        FormSection(header = "名称") {
            FormRow {
                FormTextField(name, { name = it }, hub.name(id), Modifier.weight(1f), onSubmit = { model.rename(id, name) })
            }
        }
        ConnectionSection(hub, computer)
        FormSection(header = "地址", footer = "连接时并发探测全部地址：局域网优先（领跑 0.5 秒），Tailscale 等兜底。") {
            val ordered = AddressBook.ordered(computer.addresses)
            for (address in ordered) {
                FormRow {
                    Text(address, style = IosText.body, modifier = Modifier.weight(1f))
                    Text(AddressBook.kind(address).label, color = DK.colors.secondary, style = IosText.subheadline)
                    if (computer.addresses.size > 1) {
                        IconButton(onClick = { model.removeAddress(id, address) }, modifier = Modifier.size(28.dp)) {
                            Icon(Icons.Filled.RemoveCircleOutline, contentDescription = "删除地址 $address", tint = DK.colors.red)
                        }
                    }
                }
                FormDivider()
            }
            FormRow {
                FormTextField(
                    newAddress, { newAddress = it }, "如 http://100.101.102.103:18080", Modifier.weight(1f),
                    keyboardType = KeyboardType.Uri,
                )
                TextButton(
                    onClick = {
                        addError = if (model.addAddress(id, newAddress)) null else "地址无效或已存在"
                        if (addError == null) newAddress = ""
                    },
                    enabled = newAddress.isNotEmpty(),
                ) { Text("添加") }
            }
            addError?.let { NoticeRow(it) }
        }
        FormSection(footer = if (computer.isPaired) "删除会同时移除本机保存的设备令牌。电脑端可在「其他设备」里吊销。" else null) {
            FormRow {
                Text("保持连接", style = IosText.body, modifier = Modifier.weight(1f))
                Switch(checked = computer.isEnabled, onCheckedChange = { model.setKeepConnected(id, it) })
            }
            if (computer.isEnabled) {
                FormDivider()
                ButtonRow("重新连接", onClick = { scope.launch { hub.reconnect(id) } })
            }
            FormDivider()
            ButtonRow(if (computer.isPaired) "重新配对" else "用配对码配对", onClick = { repair = true })
            FormDivider()
            ButtonRow("删除这台电脑", onClick = { confirmDelete = true }, color = DK.colors.red)
        }
    }

    if (repair) {
        PairSheet(
            model, onDismiss = { repair = false },
            initialAddress = computer.lastAddress ?: AddressBook.ordered(computer.addresses).firstOrNull().orEmpty(),
        )
    }
    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text("删除「${computer.name}」？") },
            confirmButton = {
                TextButton(onClick = {
                    confirmDelete = false
                    name = "" // 不要在离开时又把名字写回去
                    model.remove(id)
                    onDeleted()
                }) { Text("删除", color = DK.colors.red) }
            },
            dismissButton = { TextButton(onClick = { confirmDelete = false }) { Text("取消") } },
        )
    }
}

/** 连接信息（每台电脑各一份）。 */
@Composable
private fun ConnectionSection(hub: ConnectionHub, computer: Computer) {
    val link = hub.link(computer.id)
    FormSection(header = "连接") {
        LabeledRow("状态", if (computer.isEnabled) link?.status?.label ?: "-" else "已暂停")
        if (link != null && link.status.isOnline) {
            FormDivider()
            LabeledRow("线路", HomeStatus.routeLabel(link.via) ?: "-")
            FormDivider()
            LabeledRow("地址", link.api?.baseURL?.addressString ?: "-")
            FormDivider()
            LabeledRow("鉴权", if (link.api?.token != null) "设备令牌" else link.auth?.username ?: "-")
            FormDivider()
            LabeledRow("写权限", if (link.canWrite) "允许" else "只读")
            link.info?.let { info ->
                info.hostname?.let {
                    FormDivider()
                    LabeledRow("机器名", it)
                }
                info.appVersion?.let {
                    FormDivider()
                    LabeledRow("CC-Panes", it + if (ComputerNaming.isDev(info)) "（开发版）" else "")
                }
                if (info.macPrivacy?.fullDiskAccess == "denied" || info.macPrivacy?.fullDiskAccess == "granted") {
                    FormDivider()
                    FormRow { MacPrivacyStatusRow(info, Modifier.weight(1f)) }
                }
            }
            if (link.chatsUnsupported) {
                FormDivider()
                NoticeRow(
                    "这台电脑的 CC-Panes 版本较旧：没有对话 / Bot，终端与工作区可用",
                    icon = Icons.Filled.Upgrade, color = DK.colors.secondary,
                )
            }
        }
    }
}
