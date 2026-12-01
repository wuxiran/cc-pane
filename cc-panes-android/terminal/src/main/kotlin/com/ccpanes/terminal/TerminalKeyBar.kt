package com.ccpanes.terminal

import android.view.SoundEffectConstants
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardTab
import androidx.compose.material.icons.filled.ChevronLeft
import androidx.compose.material.icons.filled.East
import androidx.compose.material.icons.filled.KeyboardHide
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.North
import androidx.compose.material.icons.filled.South
import androidx.compose.material.icons.filled.TouchApp
import androidx.compose.material.icons.filled.West
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.core.BuildTarget
import kotlin.time.Duration.Companion.milliseconds
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 按键栏尺寸：手机 / 平板软键盘上方 / 平板分屏内。 */
internal object TerminalKeyBarMetrics {
    /** 嵌入终端分屏底部时的高度。 */
    val inlineHeight: Dp = 52.dp

    fun height(inline: Boolean): Dp = if (inline) inlineHeight else if (BuildTarget.isPad) 52.dp else 44.dp

    /** 嵌在分屏底部：分屏可能只有 400dp 宽，键距 / 键宽取手机与平板之间，保证两端固定键放得下。 */
    fun metric(inline: Boolean, phone: Dp, pad: Dp, inlineValue: Dp): Dp =
        if (inline) inlineValue else if (BuildTarget.isPad) pad else phone
}

/** 图标名（沿用 iOS 的 SF Symbol 名）→ Material 图标。方向键用不随 RTL 镜像的图标。 */
private fun keyIcon(symbol: String): ImageVector? = when (symbol) {
    "arrow.right.to.line" -> Icons.AutoMirrored.Filled.KeyboardTab
    "ellipsis" -> Icons.Filled.MoreHoriz
    "chevron.backward" -> Icons.Filled.ChevronLeft
    "hand.draw" -> Icons.Filled.TouchApp
    "arrow.left" -> Icons.Filled.West
    "arrow.down" -> Icons.Filled.South
    "arrow.up" -> Icons.Filled.North
    "arrow.right" -> Icons.Filled.East
    "keyboard.chevron.compact.down" -> Icons.Filled.KeyboardHide
    else -> null
}

/**
 * 按键栏视图：左右两端固定、中段可横向滚动（窄屏放不下时滑动，右缘渐隐提示还能滑）。
 * 布局与字节映射见 [TerminalKeyBarLayout]；这里只负责摆放与派发。
 *
 * @param inline 嵌在分屏底部而不是挂在软键盘上方：固定深色底（终端恒为黑底）。
 */
@Composable
internal fun TerminalKeyBar(
    host: TerminalHostState,
    inline: Boolean,
    onDismissKeyboard: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val dark = inline || isSystemInDarkTheme()
    val barColor = when {
        inline -> Color(0xFF1C1C1C)
        dark -> Color(0xFF2B2B2B)
        else -> Color(0xFFD1D1D1)
    }
    val spacing = TerminalKeyBarMetrics.metric(inline, 4.dp, 6.dp, 5.dp)
    var page by remember { mutableStateOf(TerminalKeyPage.Primary) }
    val controlLocked = host.modifiers.ctrl
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    val scrollState = rememberScrollState()
    // 长按方向键连发；按键栏离开组合时 scope 取消，连发随之停止（手指抬起事件可能永远不来）
    val repeatJob = remember { arrayOfNulls<Job>(1) }
    val currentDismiss by rememberUpdatedState(onDismissKeyboard)

    LaunchedEffect(page) { scrollState.scrollTo(0) }

    fun stopRepeat() {
        repeatJob[0]?.cancel()
        repeatJob[0] = null
    }

    /** 长按 0.5s 后每 0.1s 连发。 */
    fun startRepeat(arrow: TerminalArrow) {
        stopRepeat()
        repeatJob[0] = scope.launch {
            delay(500.milliseconds)
            while (true) {
                host.sendArrow(arrow)
                delay(100.milliseconds)
            }
        }
    }

    fun pressed(spec: TerminalKeySpec) {
        view.playSoundEffect(SoundEffectConstants.CLICK)
        when (val action = spec.action) {
            is TerminalKeyAction.Send -> host.sendKey(action.bytes)
            TerminalKeyAction.CtrlModifier -> host.toggleControl()
            is TerminalKeyAction.Arrow -> {
                host.sendArrow(action.arrow)
                host.consumeControl()
                startRepeat(action.arrow)
            }
            is TerminalKeyAction.Page -> page = action.page
            // termlib 不支持鼠标上报，这个键不显示（见下方 middle 过滤）
            TerminalKeyAction.ToggleTouch -> Unit
            TerminalKeyAction.DismissKeyboard -> currentDismiss()
        }
    }

    @Composable
    fun Keys(specs: List<TerminalKeySpec>, fireOnDown: Boolean) {
        for (spec in specs) {
            KeyButton(
                spec = spec,
                inline = inline,
                dark = dark,
                selected = spec.action == TerminalKeyAction.CtrlModifier && controlLocked,
                badge = TerminalKeyBarLayout.showsControlBadge(spec, page, controlLocked),
                fireOnDown = fireOnDown,
                onPress = { pressed(spec) },
                onRelease = { if (spec.action is TerminalKeyAction.Arrow) stopRepeat() },
            )
        }
    }

    Row(
        modifier = modifier
            .fillMaxWidth()
            .height(TerminalKeyBarMetrics.height(inline))
            .background(barColor)
            .testTag("terminal-key-bar")
            .padding(horizontal = 4.dp, vertical = 5.dp),
        horizontalArrangement = Arrangement.spacedBy(spacing),
    ) {
        // 两端的键按下即发（方向键还要长按连发）；中段在滚动容器里，抬起才发，免得横滑时误触
        Keys(TerminalKeyBarLayout.leading, fireOnDown = true)
        Box(Modifier.weight(1f).fillMaxHeight()) {
            Row(
                modifier = Modifier.fillMaxHeight().horizontalScroll(scrollState),
                horizontalArrangement = Arrangement.spacedBy(spacing),
            ) {
                // 「手势」键（触摸上报开关）依赖鼠标上报，termlib 没有这个能力：Android 上不显示
                Keys(TerminalKeyBarLayout.middle(page).filter { it.action != TerminalKeyAction.ToggleTouch }, fireOnDown = false)
            }
            // 中段右缘渐隐：提示还能横滑；内容放得下或已滑到底时不显示
            if (scrollState.canScrollForward) {
                Box(
                    Modifier
                        .align(Alignment.CenterEnd)
                        .width(18.dp)
                        .fillMaxHeight()
                        .background(Brush.horizontalGradient(listOf(barColor.copy(alpha = 0f), barColor))),
                )
            }
        }
        Keys(TerminalKeyBarLayout.trailing, fireOnDown = true)
    }
}

@Composable
private fun KeyButton(
    spec: TerminalKeySpec,
    inline: Boolean,
    dark: Boolean,
    selected: Boolean,
    badge: Boolean,
    fireOnDown: Boolean,
    onPress: () -> Unit,
    onRelease: () -> Unit,
) {
    val tint = MaterialTheme.colorScheme.primary
    // 键帽底色：浅色白、深色灰（贴近系统键盘）
    val background = when {
        selected -> tint
        dark -> Color(0xFF6B6B6B)
        else -> Color.White
    }
    val foreground = when {
        selected -> Color.White
        spec.emphasized -> if (dark) Color(0xFFFF453A) else Color(0xFFFF3B30)
        dark -> Color.White
        else -> Color.Black
    }
    val icon = spec.symbol?.let(::keyIcon)
    val inset = TerminalKeyBarMetrics.metric(inline, 5.dp, 10.dp, 7.dp)
    val currentPress by rememberUpdatedState(onPress)
    val currentRelease by rememberUpdatedState(onRelease)
    // 图标键定宽，文字键只定最小宽度
    val width = if (icon != null) {
        Modifier.width(TerminalKeyBarMetrics.metric(inline, 34.dp, 48.dp, 40.dp))
    } else {
        Modifier.widthIn(min = TerminalKeyBarMetrics.metric(inline, 32.dp, 44.dp, 38.dp))
    }
    val input = if (fireOnDown) {
        Modifier
            .pointerInput(spec.id) {
                awaitEachGesture {
                    awaitFirstDown()
                    currentPress()
                    waitForUpOrCancellation()
                    currentRelease()
                }
            }
            .semantics {
                onClick {
                    currentPress()
                    currentRelease()
                    true
                }
            }
    } else {
        Modifier.clickable(onClick = { currentPress() })
    }
    Box(
        modifier = Modifier
            .fillMaxHeight()
            .then(width)
            .clip(RoundedCornerShape(6.dp))
            .background(background)
            .testTag("key-" + spec.id)
            .semantics {
                contentDescription = spec.accessibility
                role = Role.Button
                if (badge) stateDescription = "Control 已锁定"
            }
            .then(input),
        contentAlignment = Alignment.Center,
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, tint = foreground, modifier = Modifier.size(if (BuildTarget.isPad) 20.dp else 18.dp))
        } else {
            // 系统字体：等宽字体里 ⌃ 会画成 ^、O 像 0
            Text(
                text = spec.title,
                color = foreground,
                fontSize = if (BuildTarget.isPad) 16.sp else 14.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                softWrap = false,
                overflow = TextOverflow.Clip,
                modifier = Modifier.padding(horizontal = inset),
            )
        }
        // 翻页键右上角的「⌃」小角标：ctrl 锁定且 ctrl 键不在当前页时显示
        if (badge) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(1.dp)
                    .size(14.dp)
                    .clip(CircleShape)
                    .background(tint),
                contentAlignment = Alignment.Center,
            ) {
                Text("⌃", color = Color.White, fontSize = if (BuildTarget.isPad) 11.sp else 10.sp, fontWeight = FontWeight.Bold)
            }
        }
    }
}
