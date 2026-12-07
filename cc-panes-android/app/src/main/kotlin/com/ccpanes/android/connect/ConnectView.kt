package com.ccpanes.android.connect

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.KeyOff
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.AppModel
import com.ccpanes.android.LaunchArgs
import com.ccpanes.android.R
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.LinkDot
import com.ccpanes.android.mirror.LinkStatusDot
import com.ccpanes.android.tabs.AppLogo
import com.ccpanes.android.ui.ButtonRow
import com.ccpanes.android.ui.FormDivider
import com.ccpanes.android.ui.FormRow
import com.ccpanes.android.ui.FormSection
import com.ccpanes.android.ui.FormTextField
import com.ccpanes.android.ui.NoticeRow
import com.ccpanes.android.ui.readableWidth
import com.ccpanes.core.AddressBook
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.Computer
import com.ccpanes.core.DevicePairing
import com.ccpanes.core.design.DK
import com.ccpanes.core.shortRelative
import kotlinx.coroutines.launch

/** 连接页的两种添加方式。 */
enum class ConnectMode(val rawValue: String, val label: String) {
    Pair("pair", "配对码"),
    Direct("direct", "直连"),
}

/** 连接页：已保存的电脑（点按连接）+ 「配对码」/「直连」两种添加方式。 */
@Composable
fun ConnectView(model: AppModel, args: LaunchArgs, modifier: Modifier = Modifier) {
    val scope = rememberCoroutineScope()
    // 调试：`connectMode direct|pair`；默认「配对码」。
    var mode by rememberSaveable {
        mutableStateOf(ConnectMode.entries.firstOrNull { it.rawValue == args.string("connectMode") } ?: ConnectMode.Pair)
    }
    var pairAddress by rememberSaveable { mutableStateOf("") }
    var pairCode by rememberSaveable { mutableStateOf("") }
    var username by rememberSaveable { mutableStateOf("admin") }
    var password by remember { mutableStateOf("") }
    val connecting = model.state == AppModel.State.Connecting

    LaunchedEffect(Unit) { model.refreshReachability() }
    LaunchedEffect(model.state) {
        if (model.state == AppModel.State.TokenRejected) {
            // 令牌失效：切到配对并预填这台电脑的地址
            mode = ConnectMode.Pair
            pairCode = ""
            model.current?.let { current ->
                pairAddress = current.lastAddress ?: AddressBook.ordered(current.addresses).firstOrNull().orEmpty()
            }
        }
    }

    Box(modifier.fillMaxSize().background(DK.canvas).windowInsetsPadding(WindowInsets.safeDrawing).imePadding(), Alignment.TopCenter) {
        Column(Modifier.readableWidth().verticalScroll(rememberScrollState()).padding(vertical = 8.dp)) {
            BrandHeader(Modifier.padding(vertical = 12.dp))
            if (model.computers.isNotEmpty()) {
                FormSection(header = "已保存的电脑") {
                    model.computers.forEachIndexed { index, computer ->
                        if (index > 0) FormDivider(inset = 38.dp)
                        FormRow(onClick = { scope.launch { model.switchTo(computer.id) } }, enabled = !connecting) {
                            ComputerRow(
                                computer, model.reachability[computer.id] ?: AppModel.Reachability.Unknown,
                                isCurrent = computer.id == model.currentId,
                            )
                        }
                    }
                }
            }
            FormSection(plain = true) {
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    ConnectMode.entries.forEachIndexed { index, item ->
                        SegmentedButton(
                            selected = mode == item,
                            onClick = { mode = item },
                            shape = SegmentedButtonDefaults.itemShape(index, ConnectMode.entries.size),
                        ) { Text(item.label) }
                    }
                }
            }
            when (mode) {
                ConnectMode.Pair -> PairForm(model, pairAddress, { pairAddress = it }, pairCode, { pairCode = it })
                ConnectMode.Direct -> {
                    NearbyComputersSection(onPick = { model.serverURL = it })
                    FormSection(
                        header = "电脑地址",
                        footer = "用账号密码登录（或电脑端未设密码时免登录）。局域网访问需在电脑端开启「允许局域网访问」；模拟器可用 10.0.2.2 访问宿主机。",
                    ) {
                        FormRow {
                            FormTextField(
                                model.serverURL, { model.serverURL = it }, "http://192.168.1.10:18080",
                                Modifier.weight(1f), keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go,
                                onSubmit = { scope.launch { model.connectDirect() } },
                            )
                        }
                        FormDivider()
                        ButtonRow("连接", onClick = { scope.launch { model.connectDirect() } }, enabled = !connecting) {
                            if (connecting) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        }
                    }
                    if (model.state == AppModel.State.NeedsLogin) {
                        FormSection(header = "登录") {
                            FormRow {
                                FormTextField(username, { username = it }, "用户名", Modifier.weight(1f), imeAction = ImeAction.Next)
                            }
                            FormDivider()
                            FormRow {
                                FormTextField(
                                    password, { password = it }, "密码", Modifier.weight(1f),
                                    keyboardType = KeyboardType.Password, visualTransformation = PasswordVisualTransformation(),
                                    onSubmit = { if (password.isNotEmpty()) scope.launch { model.login(username, password) } },
                                )
                            }
                            model.loginError?.let {
                                FormDivider()
                                NoticeRow(it, icon = Icons.Filled.ErrorOutline)
                            }
                            FormDivider()
                            ButtonRow("登录", onClick = { scope.launch { model.login(username, password) } }, enabled = password.isNotEmpty())
                        }
                    }
                }
            }
            when (val state = model.state) {
                AppModel.State.TokenRejected -> FormSection(
                    footer = "在电脑端「设置 → Web 访问 → 其他设备」生成新的配对码，填入上方后重新配对。",
                ) { NoticeRow("令牌失效，请重新配对", icon = Icons.Filled.KeyOff) }
                is AppModel.State.Failed -> FormSection { NoticeRow(state.message) }
                else -> Unit
            }
            FormSection(
                footer = "在「电脑 → 本机模型」里填 API Key 或从电脑导入后，就能在${BuildTarget.deviceNoun}上直接对话。",
            ) {
                ButtonRow("先在本机使用（直连模型 API，不连电脑）", onClick = { model.localOnly = true }, icon = DK.deviceIcon)
            }
        }
    }
}

/** 配对码表单：附近的电脑 + 地址 + 6 位码 → POST /api/device/pair。连接页与配对弹窗共用。 */
@Composable
fun PairForm(
    model: AppModel,
    address: String,
    onAddressChange: (String) -> Unit,
    code: String,
    onCodeChange: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val scope = rememberCoroutineScope()
    val codeFocus = remember { FocusRequester() }
    val canPair = !model.pairingBusy && model.state != AppModel.State.Connecting &&
        DevicePairing.normalizeCode(code) != null && address.isNotEmpty()
    // 扫到带配对码的码直接配对；旧版桌面端只编码地址，则填好地址等用户输码
    val startScan = rememberPairingScanner { payload ->
        onAddressChange(payload.address)
        val scanned = payload.code
        if (scanned != null) {
            onCodeChange(scanned)
            scope.launch { model.pair(payload.address, scanned) }
        } else {
            onCodeChange("")
            runCatching { codeFocus.requestFocus() }
        }
    }
    Column(modifier) {
        FormSection(footer = "电脑端「设置 → Web 访问 → 其他设备」生成配对码后会显示二维码，扫一下自动填好地址和配对码。") {
            ButtonRow(
                "扫描电脑上的二维码", onClick = startScan, icon = Icons.Filled.QrCodeScanner,
                enabled = !model.pairingBusy && model.state != AppModel.State.Connecting,
            )
        }
        NearbyComputersSection(onPick = { picked ->
            onAddressChange(picked)
            runCatching { codeFocus.requestFocus() }
        })
        FormSection(
            header = "配对新电脑",
            footer = "在电脑端打开「设置 → Web 访问 → 其他设备 → 允许其他设备连接」，生成 6 位配对码（5 分钟内有效）。令牌只保存在本机（系统密钥库加密）。",
        ) {
            FormRow {
                FormTextField(
                    address, onAddressChange, "http://192.168.1.10:18080", Modifier.weight(1f),
                    keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next,
                    onSubmit = { runCatching { codeFocus.requestFocus() } },
                )
            }
            FormDivider()
            FormRow {
                FormTextField(
                    code, { value -> onCodeChange(value.filter { it in '0'..'9' }.take(6)) }, "6 位配对码",
                    Modifier.weight(1f).focusRequester(codeFocus),
                    keyboardType = KeyboardType.NumberPassword, imeAction = ImeAction.Done,
                    textStyle = IosText.title3.copy(fontFeatureSettings = "tnum"),
                    onSubmit = { if (canPair) scope.launch { model.pair(address, code) } },
                )
            }
            FormDivider()
            ButtonRow("配对并连接", onClick = { scope.launch { model.pair(address, code) } }, enabled = canPair) {
                if (model.pairingBusy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            }
        }
    }
}

@Composable
fun BrandHeader(modifier: Modifier = Modifier) {
    Column(modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
        AppLogo(88.dp)
        Text("CC-Panes", style = IosText.title2.copy(fontWeight = FontWeight.Bold))
        Text("连接电脑上的 CC-Panes", color = DK.colors.secondary, style = IosText.subheadline)
    }
}

/** 一台电脑的行：在线点 + 名称 + 地址摘要 + 当前标记。 */
@Composable
fun ComputerRow(computer: Computer, reachability: AppModel.Reachability, isCurrent: Boolean, modifier: Modifier = Modifier) {
    val dot = when (reachability) {
        AppModel.Reachability.Online -> LinkDot.online
        AppModel.Reachability.Offline -> LinkDot.offline
        AppModel.Reachability.Checking -> LinkDot(LinkDot.Tone.Connecting, "检测中")
        AppModel.Reachability.Unknown -> LinkDot(LinkDot.Tone.Paused, "未知")
    }
    androidx.compose.foundation.layout.Row(
        modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        LinkStatusDot(dot)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            androidx.compose.foundation.layout.Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(computer.name, style = IosText.body, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                if (computer.isPaired) {
                    Icon(
                        Icons.Filled.Key, contentDescription = null, tint = DK.colors.secondary,
                        modifier = Modifier.size(12.dp).semantics { contentDescription = "已配对" },
                    )
                }
            }
            Text(computerSubtitle(computer), color = DK.colors.secondary, style = IosText.caption, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (isCurrent) {
            Icon(
                Icons.Filled.Check, contentDescription = "当前电脑", tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

private fun computerSubtitle(computer: Computer): String {
    val first = AddressBook.ordered(computer.addresses).firstOrNull()?.let(AddressBook::normalize)?.host ?: "-"
    val extra = if (computer.addresses.size > 1) " 等 ${computer.addresses.size} 个地址" else ""
    val seen = shortRelative(computer.lastSeen) ?: return first + extra
    return "$first$extra · $seen"
}
