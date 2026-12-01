package com.ccpanes.core.design

import android.provider.Settings
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AdsClick
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.DataObject
import androidx.compose.material.icons.filled.Diamond
import androidx.compose.material.icons.filled.Feedback
import androidx.compose.material.icons.filled.Flight
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material.icons.filled.StopCircle
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.core.SessionPhase

// 各 tab 共用的设计语言：相位色、卡片底、CLI 徽标、小标签。
// 规则：分组底色 = canvas，卡片 = card + 16dp 圆角；
// 相位色只有四种（等待=橙 / 运行=蓝 / 空闲=绿 / 结束=灰），「等待输入」一律加描边强调。
// 色值取 iOS 系统色的浅 / 深两套，Android 端与 iOS 端观感一致。

/** 设计色板（浅 / 深各一套），经 [CCPanesTheme] 下发。 */
@Immutable
data class DKColors(
    /** 分组列表的页面底色（iOS systemGroupedBackground）。 */
    val canvas: Color,
    /** 卡片底色（secondarySystemGroupedBackground）。 */
    val card: Color,
    /** 卡片内的凹陷底（tertiarySystemFill）。 */
    val inset: Color,
    /** 次要文字（secondaryLabel）。 */
    val secondary: Color,
    val orange: Color,
    val blue: Color,
    val green: Color,
    val gray: Color,
    val teal: Color,
    val purple: Color,
    val indigo: Color,
    val mint: Color,
    val cyan: Color,
    val red: Color,
) {
    companion object {
        val Light = DKColors(
            canvas = Color(0xFFF2F2F7), card = Color(0xFFFFFFFF), inset = Color(0x1F767680),
            secondary = Color(0x993C3C43),
            orange = Color(0xFFFF9500), blue = Color(0xFF007AFF), green = Color(0xFF34C759), gray = Color(0xFF8E8E93),
            teal = Color(0xFF30B0C7), purple = Color(0xFFAF52DE), indigo = Color(0xFF5856D6),
            mint = Color(0xFF00C7BE), cyan = Color(0xFF32ADE6), red = Color(0xFFFF3B30),
        )
        val Dark = DKColors(
            canvas = Color(0xFF000000), card = Color(0xFF1C1C1E), inset = Color(0x3D767680),
            secondary = Color(0x99EBEBF5),
            orange = Color(0xFFFF9F0A), blue = Color(0xFF0A84FF), green = Color(0xFF30D158), gray = Color(0xFF8E8E93),
            teal = Color(0xFF40C8E0), purple = Color(0xFFBF5AF2), indigo = Color(0xFF5E5CE6),
            mint = Color(0xFF63E6E2), cyan = Color(0xFF64D2FF), red = Color(0xFFFF453A),
        )
    }
}

val LocalDKColors = staticCompositionLocalOf { DKColors.Light }

/** 设计常量与当前色板的入口（对应 iOS 的 `DK`）。 */
object DK {
    val cardRadius: Dp = 16.dp
    val gutter: Dp = 16.dp
    val cardShape = RoundedCornerShape(cardRadius)

    val colors: DKColors
        @Composable @ReadOnlyComposable get() = LocalDKColors.current
    val canvas: Color
        @Composable @ReadOnlyComposable get() = colors.canvas
    val card: Color
        @Composable @ReadOnlyComposable get() = colors.card
    val inset: Color
        @Composable @ReadOnlyComposable get() = colors.inset

    /** iOS `.caption.weight(.semibold)`。 */
    val caption = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.SemiBold)

    /** iOS `.footnote.weight(.semibold)`。 */
    val footnote = TextStyle(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold)

    /** 本机设备图标。 */
    val deviceIcon: ImageVector get() = Icons.Filled.Smartphone
}

/**
 * 全 App 的主题：Material 3 配色对齐 iOS 的分组列表观感（页面底 = canvas，容器 = card，强调色 = 系统蓝），
 * 并下发 [DKColors]。`darkTheme` 由设置页「外观」决定（默认跟随系统）。
 */
@Composable
fun CCPanesTheme(darkTheme: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    val dk = if (darkTheme) DKColors.Dark else DKColors.Light
    val scheme = if (darkTheme) {
        darkColorScheme(
            primary = dk.blue, onPrimary = Color.White, secondary = dk.blue, tertiary = dk.orange, error = dk.red,
            background = dk.canvas, onBackground = Color.White,
            surface = dk.canvas, onSurface = Color.White, onSurfaceVariant = dk.secondary,
            surfaceVariant = dk.card,
            surfaceContainerLowest = dk.canvas, surfaceContainerLow = dk.card, surfaceContainer = dk.card,
            surfaceContainerHigh = Color(0xFF2C2C2E), surfaceContainerHighest = Color(0xFF3A3A3C),
            outline = Color(0xFF545458), outlineVariant = Color(0xFF38383A),
        )
    } else {
        lightColorScheme(
            primary = dk.blue, onPrimary = Color.White, secondary = dk.blue, tertiary = dk.orange, error = dk.red,
            background = dk.canvas, onBackground = Color.Black,
            surface = dk.canvas, onSurface = Color.Black, onSurfaceVariant = dk.secondary,
            surfaceVariant = dk.card,
            surfaceContainerLowest = dk.card, surfaceContainerLow = dk.card, surfaceContainer = dk.card,
            surfaceContainerHigh = Color(0xFFE5E5EA), surfaceContainerHighest = Color(0xFFD1D1D6),
            outline = Color(0xFFC6C6C8), outlineVariant = Color(0xFFE5E5EA),
        )
    }
    CompositionLocalProvider(LocalDKColors provides dk) {
        MaterialTheme(colorScheme = scheme, content = content)
    }
}

// region 相位

fun SessionPhase.color(colors: DKColors): Color = when (this) {
    SessionPhase.Waiting -> colors.orange
    SessionPhase.Running -> colors.blue
    SessionPhase.Idle -> colors.green
    SessionPhase.Exited -> colors.gray
}

val SessionPhase.color: Color
    @Composable @ReadOnlyComposable get() = color(LocalDKColors.current)

val SessionPhase.icon: ImageVector
    get() = when (this) {
        SessionPhase.Waiting -> Icons.Filled.Feedback
        SessionPhase.Running -> Icons.Filled.Bolt
        SessionPhase.Idle -> Icons.Filled.CheckCircle
        SessionPhase.Exited -> Icons.Filled.StopCircle
    }

/** 系统「移除动画」（动画时长缩放为 0）时不做循环动画，对应 iOS 的「减弱动态效果」。 */
@Composable
private fun reduceMotion(): Boolean {
    val resolver = LocalContext.current.contentResolver
    return remember(resolver) {
        Settings.Global.getFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
    }
}

/** 状态点；运行中 / 等待输入带呼吸光晕（尊重「移除动画」）。 */
@Composable
fun PhaseDot(phase: SessionPhase, modifier: Modifier = Modifier, size: Dp = 8.dp) {
    val color = phase.color
    val pulsing = (phase == SessionPhase.Running || phase == SessionPhase.Waiting) && !reduceMotion()
    val halo = if (pulsing) {
        val progress by rememberInfiniteTransition(label = "phase-dot").animateFloat(
            initialValue = 0f, targetValue = 1f,
            animationSpec = infiniteRepeatable(tween(1400, easing = LinearOutSlowInEasing), RepeatMode.Restart),
            label = "pulse",
        )
        Modifier.drawBehind {
            // 光晕从 1× 放大到 2.2×，同时淡出
            drawCircle(color.copy(alpha = 0.35f * (1f - progress)), radius = this.size.minDimension / 2 * (1f + 1.2f * progress))
        }
    } else {
        Modifier
    }
    Box(modifier.size(size).then(halo).background(color, CircleShape).clearAndSetSemantics {})
}

/** 相位胶囊：等待输入为实心橙（最显眼），其余为浅底彩字。 */
@Composable
fun PhaseCapsule(phase: SessionPhase, modifier: Modifier = Modifier, text: String? = null) {
    val color = phase.color
    val waiting = phase == SessionPhase.Waiting
    val content = if (waiting) Color.White else color
    Row(
        modifier
            .background(if (waiting) color else color.copy(alpha = 0.14f), CircleShape)
            .padding(horizontal = 8.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (waiting) {
            Icon(phase.icon, contentDescription = null, tint = content, modifier = Modifier.size(12.dp))
        } else {
            PhaseDot(phase, size = 6.dp)
        }
        Text(text ?: phase.label, color = content, style = DK.caption, maxLines = 1, softWrap = false)
    }
}

// endregion

// region CLI 徽标

/** CLI / 引擎徽标：品牌色圆角方块 + 图标。 */
@Composable
fun CLIGlyph(tool: String?, modifier: Modifier = Modifier, size: Dp = 32.dp) {
    val tint = CLIGlyph.tint(tool, DK.colors)
    Box(
        modifier
            .size(size)
            .background(tint.copy(alpha = 0.15f), RoundedCornerShape(size * 0.28f))
            .clearAndSetSemantics {},
        contentAlignment = Alignment.Center,
    ) {
        Icon(CLIGlyph.icon(tool), contentDescription = null, tint = tint, modifier = Modifier.size(size * 0.56f))
    }
}

/** [CLIGlyph] 的图标 / 品牌色映射（引擎 id 不区分大小写）。 */
object CLIGlyph {
    fun icon(tool: String?): ImageVector = when (val id = tool?.lowercase()) {
        null, "", "none", "shell", "terminal" -> Icons.Filled.Terminal
        else -> engineIcon(id)
    }

    /** ACP 引擎 id → 图标（内置几家；自定义引擎用通用图标）。 */
    fun engineIcon(id: String): ImageVector = when (id) {
        "claude" -> Icons.Filled.AutoAwesome
        "codex" -> Icons.Filled.Code
        "gemini" -> Icons.Filled.Diamond
        "grok" -> Icons.Filled.Bolt
        "cursor-agent" -> Icons.Filled.AdsClick
        "copilot" -> Icons.Filled.Flight
        "opencode" -> Icons.Filled.DataObject
        else -> Icons.Filled.Forum
    }

    fun tint(tool: String?, colors: DKColors): Color = when (tool?.lowercase()) {
        "claude" -> Color(red = 0.85f, green = 0.47f, blue = 0.34f) // Claude 陶土橙
        "codex" -> colors.teal
        "gemini" -> colors.blue
        "grok" -> colors.purple
        "cursor-agent", "cursor" -> colors.indigo
        "copilot" -> colors.mint
        "opencode", "qwen", "kimi" -> colors.cyan
        else -> colors.gray
    }
}

// endregion

// region 卡片

/** 卡片底：圆角卡 + 可选强调描边（等待输入 / 选中）。 */
fun Modifier.cardSurface(stroke: Color? = null, padding: Dp = 14.dp): Modifier = composed {
    fillMaxWidth()
        .background(DK.card, DK.cardShape)
        .then(if (stroke != null) Modifier.border(1.5.dp, stroke, DK.cardShape) else Modifier)
        .padding(padding)
}

/** 列表行变成「间距卡片」：统一左右边距与上下间距（LazyColumn 的 item 上用）。 */
fun Modifier.cardRow(top: Dp = 5.dp, bottom: Dp = 5.dp): Modifier =
    padding(start = DK.gutter, end = DK.gutter, top = top, bottom = bottom)

/** 卡片按压反馈：轻微缩放 + 变暗（替代列表行高亮 / 水波纹）。 */
fun Modifier.pressableCard(enabled: Boolean = true, onClick: () -> Unit): Modifier = composed {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val scale by animateFloatAsState(if (pressed) 0.98f else 1f, tween(150), label = "card-press")
    graphicsLayer {
        scaleX = scale
        scaleY = scale
        alpha = if (pressed) 0.92f else 1f
    }
        .clip(DK.cardShape)
        .clickable(interactionSource = interaction, indication = null, enabled = enabled, onClick = onClick)
}

/** 分节小标题（卡片列表里代替系统分组头）。 */
@Composable
fun SectionLabel(
    title: String,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    trailing: String? = null,
    tint: Color = DK.colors.secondary,
) {
    CompositionLocalProvider(LocalContentColor provides tint) {
        Row(modifier, horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            if (icon != null) Icon(icon, contentDescription = null, modifier = Modifier.size(14.dp))
            Text(title, style = DK.footnote, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.weight(1f))
            if (trailing != null) {
                Text(trailing, style = DK.footnote.copy(fontFeatureSettings = "tnum"))
            }
        }
    }
}

// endregion
