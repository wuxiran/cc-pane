package com.ccpanes.android.launch

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.ccpanes.android.mirror.IosText
import com.ccpanes.core.DeviceInfo
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.MacPrivacyHint
import com.ccpanes.core.design.DK

// 判定与文案在 `:core` 的 MacPrivacyHint；这里只有两种行的界面。

/** 该电脑的提示是否还该显示（需要提示且没点过「知道了」）。列表据此决定要不要放这一行。 */
fun macPrivacyHintVisible(computerId: String, info: DeviceInfo?, store: KeyValueStore): Boolean =
    MacPrivacyHint.needsHint(info) && !store.bool(MacPrivacyHint.dismissKey(computerId))

/**
 * 列表顶部的一次性提示行（每台电脑点「知道了」后不再出现）。不需要时什么都不渲染。
 *
 * @param store 「知道了」的持久化（iOS 的 `@AppStorage`）。
 */
@Composable
fun MacPrivacyHintRow(
    computerId: String,
    name: String,
    info: DeviceInfo?,
    store: KeyValueStore,
    modifier: Modifier = Modifier,
) {
    val key = MacPrivacyHint.dismissKey(computerId)
    var dismissed by remember(key, store) { mutableStateOf(store.bool(key)) }
    if (!MacPrivacyHint.needsHint(info) || dismissed) return
    Column(
        modifier
            .fillMaxWidth()
            .background(DK.colors.orange.copy(alpha = 0.12f), RoundedCornerShape(12.dp))
            .padding(start = 12.dp, end = 12.dp, top = 12.dp, bottom = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.Shield, contentDescription = null, modifier = Modifier.size(16.dp))
            Text("$name：${MacPrivacyHint.title}", style = IosText.footnote.copy(fontWeight = FontWeight.SemiBold))
        }
        Text(MacPrivacyHint.message, color = DK.colors.secondary, style = IosText.footnote)
        TextButton(
            onClick = {
                store.setBool(key, true)
                dismissed = true
            },
            contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 0.dp),
        ) { Text("知道了", style = IosText.footnote) }
    }
}

/** 电脑详情「连接」分节里的常驻状态行（找回入口，不受「知道了」影响）。 */
@Composable
fun MacPrivacyStatusRow(info: DeviceInfo?, modifier: Modifier = Modifier) {
    if (MacPrivacyHint.needsHint(info)) {
        Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Filled.Shield, contentDescription = null, tint = DK.colors.orange, modifier = Modifier.size(18.dp))
                Text("完全磁盘访问权限：未授权", color = DK.colors.orange, style = IosText.body)
            }
            Text(MacPrivacyHint.message, color = DK.colors.secondary, style = IosText.footnote)
        }
    } else if (info?.macPrivacy?.fullDiskAccess == "granted") {
        Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("完全磁盘访问权限", style = IosText.body, modifier = Modifier.weight(1f))
            Text("已授权", color = DK.colors.secondary, style = IosText.body)
        }
    }
}
