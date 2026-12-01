package com.ccpanes.android.settings

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ccpanes.android.AppAppearance
import com.ccpanes.android.AppearanceStore
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.ui.FormDivider
import com.ccpanes.android.ui.FormRow
import com.ccpanes.android.ui.FormSection
import com.ccpanes.android.ui.LabeledRow
import com.ccpanes.android.ui.NavRow
import com.ccpanes.android.ui.PageTopBar
import com.ccpanes.android.ui.readableWidth
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.design.DK
import com.ccpanes.terminal.TerminalKeyBarMode

/** 设置：外观 + 终端按键栏 + 本机模型入口 + 版本。电脑相关全在电脑面板。 */
@Composable
fun SettingsView(
    appearance: AppearanceStore,
    prefs: KeyValueStore,
    version: String,
    onOpenLocalModels: () -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var keyBarMode by remember { mutableStateOf(TerminalKeyBarMode.current(prefs)) }
    Scaffold(modifier = modifier, containerColor = DK.canvas, topBar = { PageTopBar("设置", onBack) }) { padding ->
        Box(Modifier.fillMaxSize().padding(padding), Alignment.TopCenter) {
            Column(Modifier.readableWidth().verticalScroll(rememberScrollState()).padding(bottom = 24.dp)) {
                FormSection(header = "外观") {
                    AppAppearance.entries.forEachIndexed { index, item ->
                        if (index > 0) FormDivider()
                        ChoiceRow(item.label, selected = appearance.appearance == item) { appearance.appearance = item }
                    }
                }
                FormSection(
                    header = "终端 · 按键栏",
                    footer = "按键栏提供 esc / ⌃C / ⇧Tab / 方向键等。连接蓝牙 / USB 等实体键盘时这些键可直接按，「自动」会收起按键栏。",
                ) {
                    TerminalKeyBarMode.entries.forEachIndexed { index, item ->
                        if (index > 0) FormDivider()
                        ChoiceRow(item.label, selected = keyBarMode == item) {
                            keyBarMode = item
                            prefs.set(TerminalKeyBarMode.key, item.rawValue)
                        }
                    }
                }
                FormSection(header = "本机模型") {
                    NavRow("本机模型（Provider）", onClick = onOpenLocalModels, icon = DK.deviceIcon)
                }
                FormSection { LabeledRow("版本", version) }
            }
        }
    }
}

/** 单选行（iOS 的 Picker 展开成几行，选中项打勾）。 */
@Composable
private fun ChoiceRow(label: String, selected: Boolean, onClick: () -> Unit) {
    FormRow(onClick = onClick) {
        Text(label, style = IosText.body, modifier = Modifier.weight(1f))
        if (selected) {
            Icon(Icons.Filled.Check, contentDescription = "已选", tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(20.dp))
        }
    }
}
