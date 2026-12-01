package com.ccpanes.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Cancel
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ccpanes.android.mirror.IosText
import com.ccpanes.android.mirror.tertiaryText
import com.ccpanes.core.design.DK

// iOS `Form`（inset grouped）的 Compose 对应：分组卡片 + 行 + 分隔线。外壳各表单页共用。

/** 宽屏时内容居中、不超过此宽度（iOS `readableContentWidth` / 连接页的 560pt）。 */
val ReadableWidth: Dp = 640.dp

/**
 * 一个分组：小标题 + 卡片（行之间自动加分隔线由调用方用 [FormDivider]）+ 脚注。
 * `plain` = 不画卡片底（品牌头、分段选择器这类行）。
 */
@Composable
fun FormSection(
    modifier: Modifier = Modifier,
    header: String? = null,
    footer: String? = null,
    plain: Boolean = false,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(modifier.fillMaxWidth().padding(horizontal = DK.gutter, vertical = 8.dp)) {
        if (header != null) {
            Text(
                header, color = DK.colors.secondary, style = IosText.footnote,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 7.dp),
            )
        }
        Column(
            if (plain) Modifier.fillMaxWidth() else Modifier.fillMaxWidth().clip(DK.cardShape).background(DK.card),
            content = content,
        )
        if (footer != null) {
            Text(
                footer, color = DK.colors.secondary, style = IosText.footnote,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 7.dp),
            )
        }
    }
}

/** 表单行：左右 16、最小高 48；`onClick` 非空时整行可点。 */
@Composable
fun FormRow(
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
    enabled: Boolean = true,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(enabled = enabled, onClick = onClick) else Modifier)
            .alpha(if (enabled) 1f else 0.45f)
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

@Composable
fun FormDivider(inset: Dp = 16.dp) {
    HorizontalDivider(Modifier.padding(start = inset), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
}

/** iOS `LabeledContent(label, value:)`：左标签、右侧次要色的值。 */
@Composable
fun LabeledRow(label: String, value: String, modifier: Modifier = Modifier) {
    FormRow(modifier) {
        Text(label, style = IosText.body)
        Text(
            value, color = DK.colors.secondary, style = IosText.body, textAlign = TextAlign.End,
            maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
    }
}

/** iOS `NavigationLink` 行：图标 + 标题 + 右侧摘要 + 箭头。 */
@Composable
fun NavRow(
    title: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    value: String? = null,
) {
    FormRow(modifier, onClick = onClick) {
        if (icon != null) Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(22.dp))
        Text(title, style = IosText.body, modifier = Modifier.weight(1f))
        if (value != null) Text(value, color = DK.colors.secondary, style = IosText.body, maxLines = 1)
        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, contentDescription = null, tint = tertiaryText, modifier = Modifier.size(20.dp))
    }
}

/** 着色的按钮行（iOS 表单里的 `Button`）。 */
@Composable
fun ButtonRow(
    title: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    color: Color = MaterialTheme.colorScheme.primary,
    icon: ImageVector? = null,
    trailing: (@Composable () -> Unit)? = null,
) {
    FormRow(modifier, onClick = onClick, enabled = enabled) {
        if (icon != null) Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(22.dp))
        Text(title, color = color, style = IosText.body, modifier = Modifier.weight(1f))
        trailing?.invoke()
    }
}

/**
 * 表单里的单行输入框（无边框，占满一行；编辑时带一键清除）。
 * 地址 / 配对码 / 名称输入都用它，键盘类型由调用方给。
 */
@Composable
fun FormTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    keyboardType: KeyboardType = KeyboardType.Text,
    imeAction: ImeAction = ImeAction.Done,
    onSubmit: () -> Unit = {},
    textStyle: TextStyle = IosText.body,
    visualTransformation: VisualTransformation = VisualTransformation.None,
    clearable: Boolean = true,
) {
    val color = LocalContentColor.current
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.weight(1f)) {
            if (value.isEmpty()) Text(placeholder, color = tertiaryText, style = textStyle, maxLines = 1, overflow = TextOverflow.Ellipsis)
            BasicTextField(
                value = value,
                onValueChange = onValueChange,
                singleLine = true,
                textStyle = textStyle.copy(color = color),
                cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                visualTransformation = visualTransformation,
                keyboardOptions = KeyboardOptions(
                    capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false,
                    keyboardType = keyboardType, imeAction = imeAction,
                ),
                keyboardActions = KeyboardActions(onAny = { onSubmit() }),
                modifier = Modifier.fillMaxWidth(),
            )
        }
        if (clearable && value.isNotEmpty()) {
            Icon(
                Icons.Filled.Cancel, contentDescription = "清除", tint = tertiaryText,
                modifier = Modifier.size(18.dp).clip(androidx.compose.foundation.shape.CircleShape).clickable { onValueChange("") },
            )
        }
    }
}

/** 表单页 / 推入页的顶栏：居中小标题 + 返回。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PageTopBar(
    title: String,
    onBack: (() -> Unit)?,
    modifier: Modifier = Modifier,
    actions: @Composable RowScope.() -> Unit = {},
) {
    CenterAlignedTopAppBar(
        title = { Text(title, style = IosText.headline, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        navigationIcon = {
            if (onBack != null) {
                IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回") }
            }
        },
        actions = actions,
        colors = TopAppBarDefaults.topAppBarColors(containerColor = DK.canvas, scrolledContainerColor = DK.canvas),
        modifier = modifier,
    )
}

/** 红色 / 橙色的一行提示。 */
@Composable
fun NoticeRow(text: String, modifier: Modifier = Modifier, icon: ImageVector? = null, color: Color = DK.colors.red) {
    CompositionLocalProvider(LocalContentColor provides color) {
        FormRow(modifier) {
            if (icon != null) Icon(icon, contentDescription = null, modifier = Modifier.size(20.dp))
            Text(text, style = IosText.subheadline, modifier = Modifier.weight(1f))
        }
    }
}

/** 内容列的统一宽度限制（居中）。 */
fun Modifier.readableWidth(): Modifier = widthIn(max = ReadableWidth).fillMaxWidth()
