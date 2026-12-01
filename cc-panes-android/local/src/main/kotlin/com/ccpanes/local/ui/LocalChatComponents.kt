package com.ccpanes.local.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.design.DK
import com.ccpanes.core.shortRelative
import com.ccpanes.local.LocalChatListItem
import com.ccpanes.local.LocalEnvironment

/** iOS 文字样式的对应字号（本模块的页面用）。 */
internal object LT {
    val title2 = TextStyle(fontSize = 22.sp, lineHeight = 28.sp)
    val headline = TextStyle(fontSize = 17.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold)
    val body = TextStyle(fontSize = 17.sp, lineHeight = 22.sp)
    val callout = TextStyle(fontSize = 16.sp, lineHeight = 21.sp)
    val subheadline = TextStyle(fontSize = 15.sp, lineHeight = 20.sp)
    val footnote = TextStyle(fontSize = 13.sp, lineHeight = 18.sp)
    val caption = TextStyle(fontSize = 12.sp, lineHeight = 16.sp)
    val caption2 = TextStyle(fontSize = 11.sp, lineHeight = 13.sp)
}

/** 「本机」芯片：本机对话在合并列表里的归属标注（与 ComputerChip 同形，图标为手机）。 */
@Composable
fun LocalChip(modifier: Modifier = Modifier) {
    val accent = MaterialTheme.colorScheme.primary
    Row(
        modifier.background(accent.copy(alpha = 0.12f), CircleShape).padding(horizontal = 6.dp, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(DK.deviceIcon, contentDescription = null, tint = accent, modifier = Modifier.size(11.dp))
        Text("本机", color = accent, style = LT.caption2.copy(fontWeight = FontWeight.Medium), maxLines = 1)
    }
}

/** 来源电脑芯片（与外壳的 ComputerChip 同形；那个在 `:app`，这里用不到）。 */
@Composable
internal fun SourceComputerChip(name: String, modifier: Modifier = Modifier) {
    val color = DK.colors.secondary
    Row(
        modifier
            .widthIn(max = 130.dp)
            .background(DK.colors.gray.copy(alpha = 0.12f), CircleShape)
            .padding(horizontal = 6.dp, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Filled.Computer, contentDescription = null, tint = color, modifier = Modifier.size(11.dp))
        Text(
            name, color = color, style = LT.caption2.copy(fontWeight = FontWeight.Medium),
            maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
    }
}

/** 本机对话的列表行（与 ChatSummaryRow 同版式）。 */
@Composable
fun LocalChatRow(item: LocalChatListItem, modifier: Modifier = Modifier) {
    val colors = DK.colors
    Row(
        modifier.fillMaxWidth().padding(vertical = 2.dp).semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            LocalChatIcon()
            val dot = if (item.isGenerating) colors.blue else if (item.hasError) colors.red else colors.green
            Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .offset(x = 3.dp, y = 3.dp)
                    .size(10.dp)
                    .background(dot, CircleShape)
                    .border(2.dp, DK.card, CircleShape),
            )
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    item.title, style = LT.body.copy(fontWeight = FontWeight.SemiBold), maxLines = 1,
                    overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                shortRelative(item.updatedAt)?.let { Text(it, style = LT.caption, color = colors.secondary, maxLines = 1) }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                LocalChip()
                Text(
                    "${item.providerName} · ${item.modelId}", style = LT.caption, color = colors.secondary, maxLines = 1,
                    overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                if (item.isGenerating) {
                    Text("生成中", style = LT.caption.copy(fontWeight = FontWeight.SemiBold), color = colors.blue)
                } else if (item.hasError) {
                    Text("失败", style = LT.caption.copy(fontWeight = FontWeight.SemiBold), color = colors.red)
                }
            }
        }
    }
}

@Composable
fun LocalChatIcon(modifier: Modifier = Modifier, size: Dp = 40.dp) {
    val colors = DK.colors
    Box(
        modifier
            .size(size)
            .background(Brush.linearGradient(listOf(colors.indigo, colors.blue)), RoundedCornerShape(size * 0.28f)),
        contentAlignment = Alignment.Center,
    ) {
        Icon(DK.deviceIcon, contentDescription = null, tint = Color.White, modifier = Modifier.size(size * 0.5f))
    }
}

/**
 * 新建对话页里「本机 Android」那一段：选供应商 + 模型（可手填模型 id）。
 * 状态由外壳持有（`providerId` / `modelId`）；切换供应商时模型自动换成它的默认模型。
 */
@Composable
fun LocalNewChatSection(
    env: LocalEnvironment,
    providerId: String,
    onProviderIdChange: (String) -> Unit,
    modelId: String,
    onModelIdChange: (String) -> Unit,
    onManage: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val usable = env.providers.providers.filter { env.providers.hasKey(it.id) }
    val provider = usable.firstOrNull { it.id == providerId }
    if (usable.isEmpty()) {
        LocalFormSection(header = "本机模型", modifier = modifier) {
            Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("还没有本机模型", style = LT.subheadline.copy(fontWeight = FontWeight.SemiBold))
                Text(
                    "从电脑导入供应商（含 API Key），或手动填写，之后就能在${BuildTarget.deviceNoun}上直接对话。",
                    style = LT.footnote, color = DK.colors.secondary,
                )
            }
            FormDivider()
            FormActionRow("设置本机模型…", Icons.Filled.Key, onClick = onManage)
        }
    } else {
        LocalFormSection(
            header = "本机模型",
            footer = "直连供应商 API，不需要电脑在线；暂不支持工具调用与文件操作。",
            modifier = modifier,
        ) {
            FormPickerRow(
                label = "供应商",
                options = usable.map { it.id to it.name },
                selected = providerId,
                onSelect = { id ->
                    if (id != providerId) {
                        onProviderIdChange(id)
                        usable.firstOrNull { it.id == id }?.let { onModelIdChange(it.preferredModelId ?: "") }
                    }
                },
            )
            FormDivider()
            if (provider != null && provider.models.isNotEmpty()) {
                val options = provider.models.map { it.id to it.displayName } +
                    if (modelId.isNotEmpty() && provider.models.none { it.id == modelId }) listOf(modelId to modelId) else emptyList()
                FormPickerRow(label = "模型", options = options, selected = modelId, onSelect = onModelIdChange)
                FormDivider()
            }
            FormTextField(
                value = modelId, onValueChange = onModelIdChange, placeholder = "模型 id",
                textStyle = LT.callout.copy(fontFamily = FontFamily.Monospace),
            )
            FormDivider()
            FormActionRow("管理本机模型…", Icons.Filled.Tune, onClick = onManage)
        }
    }
}

// region 表单积木（对应 iOS Form 的分组样式：小标题 + 圆角卡 + 脚注）

@Composable
internal fun LocalFormSection(
    modifier: Modifier = Modifier,
    header: String? = null,
    footer: String? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(modifier.fillMaxWidth().padding(horizontal = DK.gutter, vertical = 8.dp)) {
        if (header != null) {
            Text(
                header, style = LT.footnote, color = DK.colors.secondary,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 6.dp),
            )
        }
        Column(Modifier.fillMaxWidth().clip(DK.cardShape).background(DK.card), content = content)
        if (footer != null) {
            Text(
                footer, style = LT.footnote, color = DK.colors.secondary,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 6.dp),
            )
        }
    }
}

@Composable
internal fun FormDivider() {
    HorizontalDivider(Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = DK.colors.gray.copy(alpha = 0.3f))
}

@Composable
internal fun FormRow(
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
    enabled: Boolean = true,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(enabled = enabled, onClick = onClick) else Modifier)
            .heightIn(min = 44.dp)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

/** 一行动作按钮（强调色图标 + 文字）。 */
@Composable
internal fun FormActionRow(
    title: String,
    icon: ImageVector?,
    onClick: () -> Unit,
    enabled: Boolean = true,
    trailing: @Composable (RowScope.() -> Unit)? = null,
) {
    val tint = if (enabled) MaterialTheme.colorScheme.primary else DK.colors.gray
    FormRow(onClick = onClick, enabled = enabled) {
        if (icon != null) Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(20.dp))
        Text(title, style = LT.body, color = tint)
        if (trailing != null) {
            Spacer(Modifier.weight(1f))
            trailing()
        }
    }
}

/** 「标签 … 当前值 ⌄」一行，点开下拉选一项（对应 iOS 的 Picker 菜单样式）。 */
@Composable
internal fun FormPickerRow(
    label: String,
    options: List<Pair<String, String>>,
    selected: String,
    onSelect: (String) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        FormRow(onClick = { expanded = true }) {
            Text(label, style = LT.body)
            Spacer(Modifier.weight(1f))
            Text(
                options.firstOrNull { it.first == selected }?.second ?: selected,
                style = LT.body, color = DK.colors.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(2f, fill = false),
            )
            Icon(Icons.Filled.UnfoldMore, contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(16.dp))
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            for ((id, title) in options) {
                DropdownMenuItem(
                    text = { Text(title, fontWeight = if (id == selected) FontWeight.SemiBold else FontWeight.Normal) },
                    onClick = {
                        expanded = false
                        onSelect(id)
                    },
                )
            }
        }
    }
}

/** 卡片里的一行输入框（无边框，带占位文字）。不自动大写、不自动纠错。 */
@Composable
internal fun FormTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    textStyle: TextStyle = LT.body,
    keyboardType: KeyboardType = KeyboardType.Ascii,
    singleLine: Boolean = true,
    minLines: Int = 1,
    maxLines: Int = if (singleLine) 1 else Int.MAX_VALUE,
    visualTransformation: VisualTransformation = VisualTransformation.None,
) {
    val color = MaterialTheme.colorScheme.onSurface
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        textStyle = textStyle.copy(color = color),
        cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = keyboardType,
        ),
        singleLine = singleLine,
        minLines = minLines,
        maxLines = maxLines,
        visualTransformation = visualTransformation,
        decorationBox = { inner ->
            Box {
                if (value.isEmpty()) Text(placeholder, style = textStyle, color = DK.colors.gray.copy(alpha = 0.7f))
                inner()
            }
        },
    )
}

// endregion
