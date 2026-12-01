package com.ccpanes.chat.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.chat.ChatColumn
import com.ccpanes.chat.ChatMetrics
import com.ccpanes.chat.ChatToolFold
import com.ccpanes.core.design.DKColors
import com.ccpanes.core.design.LocalDKColors

/**
 * Agent 对话面板的视觉 token：1:1 取自桌面 `web/assets/index.css` 默认主题（light `:root` / dark）
 * 与 `agentChatAppearance.css`。只给对话面板用，其余页面仍走 `DK`（系统分组色）。
 * 混色 token（message / input）按 CSS `color-mix` 预先换算成实色。
 */
@Immutable
data class ChatColors(
    /** `--app-content` / `--app-panel-bg`：对话面板底色。 */
    val content: Color,
    /** `--app-overlay`：浮层（popover / 提问卡 / plan 卡）。 */
    val overlay: Color,
    /** `--agent-chat-message-bg`（text-primary 7% 混 content）：用户气泡 / 代码块。 */
    val messageBg: Color,
    /** `--agent-chat-input-bg`（text-primary 10% 混 content）：输入卡。 */
    val inputBg: Color,
    /** `--agent-chat-rule`（text-primary 10%）：输入卡下沿 / 聚焦描边。 */
    val rule: Color,
    val textPrimary: Color,
    val textSecondary: Color,
    val textTertiary: Color,
    val iconInactive: Color,
    val border: Color,
    val hover: Color,
    val activeBg: Color,
    val accent: Color,
    val success: Color,
    val warning: Color,
    val danger: Color,
) {
    companion object {
        val Light = ChatColors(
            content = Color(0xFFFFFFFF), overlay = Color(0xFFFFFFFF), messageBg = Color(0xFFEFEFEF),
            inputBg = Color(0xFFE8E8E9), rule = Color(0x1A1A1D21),
            textPrimary = Color(0xFF1A1D21), textSecondary = Color(0xFF5A626C), textTertiary = Color(0xFF6A717B),
            iconInactive = Color(0xFF8B929B),
            border = Color(0x17111827), hover = Color(0x0A111827), activeBg = Color(0x1A0E7490),
            accent = Color(0xFF0E7490), success = Color(0xFF1A7F37), warning = Color(0xFF9A6700), danger = Color(0xFFCF222E),
        )
        val Dark = ChatColors(
            content = Color(0xFF181818), overlay = Color(0xFF2F2F2F), messageBg = Color(0xFF272727),
            inputBg = Color(0xFF2D2D2D), rule = Color(0x1AECECEC),
            textPrimary = Color(0xFFECECEC), textSecondary = Color(0xFFA6A6A6), textTertiary = Color(0xFF969696),
            iconInactive = Color(0xFF7C7C7C),
            border = Color(0x17FFFFFF), hover = Color(0x0FFFFFFF), activeBg = Color(0x17FFFFFF),
            accent = Color(0xFF22D3EE), success = Color(0xFF3FB950), warning = Color(0xFFD6A625), danger = Color(0xFFFA7D76),
        )
    }
}

/** 显式指定对话色板；不提供时 [CT] 跟随 `CCPanesTheme` 的浅 / 深（见 [CT.colors]）。 */
val LocalChatColors = staticCompositionLocalOf<ChatColors?> { null }

/** 对话面板的版式尺寸（按容器宽切窄版）；[ChatScreen] 会按实测宽度下发。 */
val LocalChatMetrics = compositionLocalOf { ChatMetrics(narrow = true) }

/** 头部「全部展开 / 折叠工具卡」信号。 */
val LocalChatToolFold = compositionLocalOf { ChatToolFold() }

/** 正文列实测宽度（dp）；0 = 未测量（不在 [ChatColumnBox] 里），气泡回落到左侧留白 56dp。 */
val LocalChatColumnWidth = compositionLocalOf { 0f }

/** 对话面板 token 的入口（对应 iOS 的 `CT`）。 */
object CT {
    val colors: ChatColors
        @Composable @ReadOnlyComposable
        get() = LocalChatColors.current ?: if (LocalDKColors.current == DKColors.Dark) ChatColors.Dark else ChatColors.Light

    val content: Color @Composable @ReadOnlyComposable get() = colors.content
    val overlay: Color @Composable @ReadOnlyComposable get() = colors.overlay
    val messageBg: Color @Composable @ReadOnlyComposable get() = colors.messageBg
    val inputBg: Color @Composable @ReadOnlyComposable get() = colors.inputBg
    val rule: Color @Composable @ReadOnlyComposable get() = colors.rule
    val textPrimary: Color @Composable @ReadOnlyComposable get() = colors.textPrimary
    val textSecondary: Color @Composable @ReadOnlyComposable get() = colors.textSecondary
    val textTertiary: Color @Composable @ReadOnlyComposable get() = colors.textTertiary
    val iconInactive: Color @Composable @ReadOnlyComposable get() = colors.iconInactive
    val border: Color @Composable @ReadOnlyComposable get() = colors.border
    val hover: Color @Composable @ReadOnlyComposable get() = colors.hover
    val activeBg: Color @Composable @ReadOnlyComposable get() = colors.activeBg
    val accent: Color @Composable @ReadOnlyComposable get() = colors.accent
    val success: Color @Composable @ReadOnlyComposable get() = colors.success
    val warning: Color @Composable @ReadOnlyComposable get() = colors.warning
    val danger: Color @Composable @ReadOnlyComposable get() = colors.danger

    /** `--app-status-*-bg`（10%）。 */
    fun statusBg(color: Color): Color = color.copy(alpha = 0.10f)

    /** `--app-status-*-border`（30%）。 */
    fun statusBorder(color: Color): Color = color.copy(alpha = 0.30f)

    // 字号（px → sp 1:1）
    val micro: TextUnit = 10.sp
    val caption: TextUnit = 11.sp
    val small: TextUnit = 12.sp
    val row: TextUnit = 13.sp
    val title: TextUnit = 15.sp

    fun font(size: TextUnit, weight: FontWeight = FontWeight.Normal): TextStyle =
        TextStyle(fontSize = size, fontWeight = weight, lineHeight = size * 1.4f)

    fun mono(size: TextUnit): TextStyle =
        TextStyle(fontSize = size, fontFamily = FontFamily.Monospace, lineHeight = size * 1.45f)
}

/** 强制对话面板用浅 / 深色板（不传则跟随 `CCPanesTheme`）。 */
@Composable
fun ChatTheme(dark: Boolean, content: @Composable () -> Unit) {
    CompositionLocalProvider(LocalChatColors provides if (dark) ChatColors.Dark else ChatColors.Light, content = content)
}

/**
 * 把内容放进正文列：先封顶 [ChatColumn.MAX_WIDTH]，再在整格里居中铺开；
 * 同时把实测列宽下发（[LocalChatColumnWidth]），供气泡算比例。
 * @param gutter 列两侧边距（dp）。
 */
@Composable
fun ChatColumnBox(gutter: Float, modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    var width by remember { mutableFloatStateOf(0f) }
    val density = LocalDensity.current
    Box(modifier.fillMaxWidth().padding(horizontal = gutter.dp), contentAlignment = Alignment.TopCenter) {
        Box(
            Modifier
                .widthIn(max = ChatColumn.MAX_WIDTH.dp)
                .fillMaxWidth()
                .onSizeChanged { width = with(density) { it.width.toDp().value } },
        ) {
            CompositionLocalProvider(LocalChatColumnWidth provides width, content = content)
        }
    }
}

/** 正文列的外框（封顶 + 居中 + 两侧边距），不测量：列宽已由上层算好下发时用。 */
@Composable
internal fun ChatColumnFrame(gutter: Float, modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    Box(modifier.fillMaxWidth().padding(horizontal = gutter.dp), contentAlignment = Alignment.TopCenter) {
        Box(Modifier.widthIn(max = ChatColumn.MAX_WIDTH.dp).fillMaxWidth()) { content() }
    }
}

/** 写系统剪贴板（纯文本）。 */
internal fun copyToClipboard(context: Context, text: String) {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    clipboard.setPrimaryClip(ClipData.newPlainText("CC-Panes", text))
}
