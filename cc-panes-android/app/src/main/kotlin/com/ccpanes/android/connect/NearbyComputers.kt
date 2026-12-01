package com.ccpanes.android.connect

import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.NorthWest
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.filled.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.ui.ButtonRow
import com.ccpanes.android.ui.FormDivider
import com.ccpanes.android.ui.FormRow
import com.ccpanes.android.ui.FormSection
import com.ccpanes.core.LanBrowser
import com.ccpanes.core.NearbyComputer
import com.ccpanes.core.design.DK
import com.ccpanes.core.platform.NsdLanBrowser

/**
 * 「附近的电脑」：浏览局域网 `_ccpanes._tcp`，点一项把 `http://IP:端口` 填进地址框。
 * 只在本节可见时浏览（离开页面即停），找不到 / 权限被拒时仍可手填。
 *
 * Android 17 起局域网访问是运行时权限（`ACCESS_LOCAL_NETWORK`）：没授权时显示一行「授权」，授权后自动开始搜索。
 */
@Composable
fun NearbyComputersSection(onPick: (String) -> Unit, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val browser: LanBrowser = remember { NsdLanBrowser(context) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) {
            browser.stop()
            browser.start()
        }
    }
    DisposableEffect(browser) {
        browser.start()
        onDispose { browser.stop() }
    }
    val status = browser.status
    val computers = browser.computers
    FormSection(
        modifier,
        header = "附近的电脑",
        footer = "电脑端需开启「Web 访问 → 允许其他设备连接」才会出现在这里。点一台自动填入地址，再输入配对码。",
    ) {
        computers.forEachIndexed { index, computer ->
            if (index > 0) FormDivider(inset = 50.dp)
            NearbyRow(computer) { computer.address?.let(onPick) }
        }
        when {
            status == LanBrowser.Status.Denied -> {
                if (computers.isNotEmpty()) FormDivider()
                FormRow {
                    Icon(Icons.Filled.WifiOff, contentDescription = null, tint = DK.colors.orange, modifier = Modifier.size(20.dp))
                    Text(
                        "没有本地网络权限：允许 CC-Panes 访问本地网络后才能发现和连接局域网里的电脑，或直接手填地址",
                        color = DK.colors.orange, style = IosText.footnote, modifier = Modifier.weight(1f),
                    )
                }
                if (Build.VERSION.SDK_INT >= LOCAL_NETWORK_SDK) {
                    FormDivider()
                    ButtonRow("允许访问本地网络", onClick = { permission.launch(NsdLanBrowser.LOCAL_NETWORK_PERMISSION) })
                }
            }
            status is LanBrowser.Status.Failed -> {
                if (computers.isNotEmpty()) FormDivider()
                FormRow {
                    Icon(Icons.Filled.Warning, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(20.dp))
                    Text(
                        "搜索失败：${status.message}（可直接手填地址）",
                        color = DK.colors.secondary, style = IosText.footnote, modifier = Modifier.weight(1f),
                    )
                }
            }
            computers.isEmpty() -> FormRow {
                CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                Text("正在搜索局域网…", color = DK.colors.secondary, style = IosText.footnote)
            }
        }
    }
}

/** `ACCESS_LOCAL_NETWORK` 成为运行时权限的系统版本（Android 17）。 */
const val LOCAL_NETWORK_SDK = 37

@Composable
private fun NearbyRow(computer: NearbyComputer, onClick: () -> Unit) {
    FormRow(onClick = onClick, enabled = computer.address != null) {
        Icon(Icons.Filled.Computer, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(22.dp))
        Column(Modifier.weight(1f)) {
            Text(computer.name, style = IosText.body, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                computer.host?.let { "$it:${computer.port}" }
                    ?: if (computer.resolveFailed) "拿不到局域网地址，请手填" else "正在解析地址…",
                color = DK.colors.secondary, style = IosText.caption.copy(fontFamily = FontFamily.Monospace), maxLines = 1,
            )
        }
        when {
            computer.resolveFailed ->
                Icon(Icons.Filled.ErrorOutline, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(18.dp))
            computer.address == null -> CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
            else -> Icon(Icons.Filled.NorthWest, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(14.dp))
        }
    }
}
