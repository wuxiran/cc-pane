package com.ccpanes.android.settings

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AddCircleOutline
import androidx.compose.material.icons.filled.Event
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.SwapVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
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
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.AppModel
import com.ccpanes.android.ComputerLink
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.HomeStatus
import com.ccpanes.android.connect.PairForm
import com.ccpanes.android.connect.rememberPairingScanner
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.LinkDot
import com.ccpanes.android.mirror.LinkStatusDot
import com.ccpanes.android.ui.ButtonRow
import com.ccpanes.android.ui.FormDivider
import com.ccpanes.android.ui.FormSection
import com.ccpanes.android.ui.NavRow
import com.ccpanes.android.ui.NoticeRow
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.Computer
import com.ccpanes.core.ComputerNaming
import com.ccpanes.core.DevicePairing
import com.ccpanes.core.PairingQRPayload
import com.ccpanes.core.addressString
import com.ccpanes.core.design.DK
import kotlinx.coroutines.launch

/** 界面用的状态点口径（`mirror.LinkDot`）。null = 已暂停。 */
fun ComputerLink.Status.dot(): LinkDot = when (this) {
    ComputerLink.Status.Connecting -> LinkDot.connecting
    ComputerLink.Status.Online -> LinkDot.online
    ComputerLink.Status.Offline -> LinkDot.offline
    is ComputerLink.Status.Failed -> LinkDot(LinkDot.Tone.Offline, label)
    ComputerLink.Status.Unauthorized, ComputerLink.Status.NeedsLogin -> LinkDot.warning(label)
}

/**
 * 电脑面板（右上角电脑按钮）：全部电脑的实时状态 / 线路 / 保持连接开关，配对新电脑，进入本机模型 / 定时任务 / 设置。
 * 子页（电脑详情、设置等）是根导航栈上的全屏页：从 [onOpen…] 回调推入，返回后面板仍在。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ComputersSheet(
    model: AppModel,
    hub: ConnectionHub,
    localSummary: String,
    onDismiss: () -> Unit,
    onOpenComputer: (String) -> Unit,
    onOpenLocalModels: () -> Unit,
    onOpenAutomations: () -> Unit,
    onOpenSettings: () -> Unit,
    onOpenTransfers: () -> Unit = {},
    transfersBadge: Int = 0,
) {
    val scope = rememberCoroutineScope()
    var pairing by remember { mutableStateOf(false) }
    // 「扫码添加电脑」：扫到的地址 / 配对码交给配对弹窗（带码则自动配对，进度和错误都在弹窗里）
    var scanned by remember { mutableStateOf<PairingQRPayload?>(null) }
    val startScan = rememberPairingScanner { scanned = it }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(),
        containerColor = DK.canvas,
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 12.dp)) {
            Box(Modifier.fillMaxWidth().padding(horizontal = 8.dp)) {
                IconButton(onClick = { scope.launch { hub.refreshAll() } }, modifier = Modifier.align(Alignment.CenterStart)) {
                    Icon(Icons.Filled.Refresh, contentDescription = "刷新")
                }
                Text("电脑", style = IosText.headline, modifier = Modifier.align(Alignment.Center))
                TextButton(onClick = onDismiss, modifier = Modifier.align(Alignment.CenterEnd)) { Text("完成") }
            }
            FormSection(
                header = "电脑",
                footer = "开着「保持连接」的电脑同时在线，对话 / 终端 / 工作区汇总显示。点进去可改名、管理地址、重新配对；长按可删除。",
            ) {
                for (computer in model.computers) {
                    ComputerPanelRow(
                        computer, hub,
                        onOpen = { onOpenComputer(computer.id) },
                        onToggle = { model.setKeepConnected(computer.id, it) },
                        onDelete = { model.remove(computer.id) },
                    )
                    FormDivider(inset = 38.dp)
                }
                ButtonRow("配对新电脑", onClick = { pairing = true }, icon = Icons.Filled.AddCircleOutline)
                FormDivider(inset = 50.dp)
                ButtonRow("扫码添加电脑", onClick = startScan, icon = Icons.Filled.QrCodeScanner)
            }
            FormSection(footer = "电脑发来的文件自动存到「下载/CC-Panes」；也可以从手机把文件发到电脑。") {
                NavRow(
                    "传输", onClick = onOpenTransfers, icon = Icons.Filled.SwapVert,
                    value = if (transfersBadge > 0) "$transfersBadge 个新文件" else null,
                )
            }
            FormSection(
                header = "本机 ${BuildTarget.deviceName}",
                footer = "${BuildTarget.deviceNoun}直连模型 API 的对话不经过电脑。供应商可从已配对的电脑导入，或手动添加。",
            ) {
                NavRow("本机模型", onClick = onOpenLocalModels, icon = DK.deviceIcon, value = localSummary)
            }
            FormSection {
                // 定时任务（桌面活动栏底部「定时任务」，docs/95）：在电脑端按日程派 Agent
                NavRow("定时任务", onClick = onOpenAutomations, icon = Icons.Filled.Event)
                FormDivider(inset = 50.dp)
                NavRow("设置", onClick = onOpenSettings, icon = Icons.Filled.Settings)
            }
        }
    }
    if (pairing) PairSheet(model, onDismiss = { pairing = false })
    scanned?.let { payload ->
        PairSheet(
            model, onDismiss = { scanned = null },
            initialAddress = payload.address, initialCode = payload.code.orEmpty(), autoPair = payload.code != null,
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ComputerPanelRow(
    computer: Computer,
    hub: ConnectionHub,
    onOpen: () -> Unit,
    onToggle: (Boolean) -> Unit,
    onDelete: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val name = hub.name(computer.id)
    Box {
        Row(
            Modifier
                .fillMaxWidth()
                .combinedClickable(onClick = onOpen, onLongClick = { menu = true }, onLongClickLabel = "删除")
                .padding(horizontal = 16.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            ComputerStatusRow(name, computer, hub.link(computer.id), Modifier.weight(1f))
            Switch(
                checked = computer.isEnabled, onCheckedChange = onToggle,
                modifier = Modifier.semantics { contentDescription = "保持连接 $name" },
            )
        }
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

/** 电脑行：状态点 + 名称 + 「线路 · 状态 · host:port」。 */
@Composable
fun ComputerStatusRow(name: String, computer: Computer, link: ComputerLink?, modifier: Modifier = Modifier) {
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        LinkStatusDot(if (computer.isEnabled) link?.status?.dot() else null)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(name, style = IosText.body, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                if (computer.isPaired) {
                    Icon(
                        Icons.Filled.Key, contentDescription = null, tint = DK.colors.secondary,
                        modifier = Modifier.size(12.dp).semantics { contentDescription = "已配对" },
                    )
                }
            }
            Text(
                computerStatusSubtitle(computer, link), color = DK.colors.secondary, style = IosText.caption,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

private fun computerStatusSubtitle(computer: Computer, link: ComputerLink?): String {
    val address = ComputerNaming.hostPort(link?.api?.baseURL?.addressString ?: ComputerNaming.primaryAddress(computer)) ?: "-"
    if (!computer.isEnabled) return "已暂停 · $address"
    link ?: return address
    val parts = mutableListOf<String>()
    if (link.status.isOnline) {
        HomeStatus.routeLabel(link.via)?.let(parts::add)
        if (link.chatsUnsupported) parts += "版本较旧"
        if (link.hostDown) parts += "CC-Panes 未运行"
    } else {
        parts += link.status.label
    }
    parts += address
    return parts.joinToString(" · ")
}

/** 配对弹窗（复用连接页的 PairForm）：配对成功后自动关闭。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PairSheet(
    model: AppModel,
    onDismiss: () -> Unit,
    initialAddress: String = "",
    initialCode: String = "",
    autoPair: Boolean = false,
) {
    var address by remember { mutableStateOf(initialAddress) }
    var code by remember { mutableStateOf(initialCode) }
    var started by remember { mutableStateOf(false) }
    val busy = model.pairingBusy
    LaunchedEffect(Unit) {
        if (autoPair && address.isNotEmpty() && DevicePairing.normalizeCode(code) != null) model.pair(address, code)
    }
    LaunchedEffect(busy) {
        if (busy) started = true else if (started && model.pairError == null) onDismiss()
    }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = DK.canvas,
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 12.dp)) {
            Box(Modifier.fillMaxWidth().padding(horizontal = 8.dp)) {
                TextButton(onClick = onDismiss, modifier = Modifier.align(Alignment.CenterStart)) { Text("取消") }
                Text("配对电脑", style = IosText.headline, modifier = Modifier.align(Alignment.Center))
            }
            PairForm(model, address, { address = it }, code, { code = it })
            model.pairError?.let { message -> FormSection { NoticeRow(message) } }
        }
    }
}
