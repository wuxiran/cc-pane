package com.ccpanes.terminal

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.compose.animation.core.AnimationState
import androidx.compose.animation.core.animateDecay
import androidx.compose.animation.splineBasedDecay
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.input.pointer.util.addPointerInputChange
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import com.ccpanes.core.CoreLog
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.connectbot.terminal.Terminal

private const val LOG = "terminal-host"

/**
 * 按键栏放哪：手机 = 软键盘上方（随键盘出现、横跨全屏）；
 * 分屏工作台 = 嵌在终端分屏底部（宽度与分屏一致，只在聚焦的分屏显示）。
 */
sealed interface TerminalKeyBarPlacement {
    data object KeyboardAccessory : TerminalKeyBarPlacement
    data class Inline(val visible: Boolean) : TerminalKeyBarPlacement

    val isInline: Boolean get() = this is Inline
}

/** 换模拟器会重建 termlib 的输入视图并顺带收起软键盘：这段时间内的「键盘已收起」不算用户收的。 */
private const val SWAP_IME_GRACE_MS = 1500L

/**
 * 终端视图：把 termlib 的 `Terminal` 绑定到 [TerminalSession]（对应 iOS 的 `TerminalHost` + `TerminalContainer`）。
 *
 * 共享 PTY 的网格属于 PTY（通常由电脑端决定）：本端终端的列数 / 行数**恒等于** PTY 网格，
 * 绝不按窗格宽度重新折行。字号取能完整放下 PTY 网格的最大值（[TerminalPaneLayout]）；到可读下限仍放不下时
 * 终端视图比窗格大，由这里的 viewport 横向 / 纵向滚动，并上报 overflow 让外层给出「适配本机」入口。
 *
 * @param focusRequest 一次性键盘请求的序号（多窗格切换后接住键盘）。0 = 没有请求；只在出现**新的非零序号**时抢焦点。
 * @param onFocusConsumed 抢到焦点后回报消费的序号，外层据此清掉请求。
 * @param onTouch 点到终端时通知外层（多窗格：把本窗格设为获焦）。
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TerminalHost(
    session: TerminalSession,
    modifier: Modifier = Modifier,
    focusRequest: Int = 0,
    onFocusConsumed: ((Int) -> Unit)? = null,
    onTouch: (() -> Unit)? = null,
    keyBarPlacement: TerminalKeyBarPlacement = TerminalKeyBarPlacement.KeyboardAccessory,
    keyBarMode: TerminalKeyBarMode = TerminalKeyBarMode.Auto,
) {
    val context = LocalContext.current
    val density = LocalDensity.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val host = remember(session) { TerminalHostState() }
    val interactive = session.isInteractive
    val currentOnTouch by rememberUpdatedState(onTouch)

    SideEffect {
        host.onInput = session::send
        host.onClipboardCopy = { text -> copyToClipboard(context, text) }
        host.isEditable = interactive
    }
    DisposableEffect(session, host) {
        session.sink = host
        onDispose {
            if (session.sink === host) session.sink = null
            host.dispose()
        }
    }

    // 软键盘：只在点按终端 / 外层请求时弹出，「收起」键或用户手势收起后不再自动弹回
    var wantsKeyboard by remember { mutableStateOf(false) }
    val focusRequester = remember { FocusRequester() }
    val imeVisible = WindowInsets.isImeVisible
    // 实体键盘接入 / 断开、或设置里改了「按键栏」：重算显隐
    val hardwareKeyboard = HardwareKeyboard.isConnected(LocalConfiguration.current)
    val keyBarAllowed = keyBarMode.showsKeyBar(hardwareKeyboard)

    var lastFocus by remember { mutableIntStateOf(0) }
    LaunchedEffect(focusRequest) {
        if (TerminalFocusGate.shouldFocus(request = focusRequest, last = lastFocus)) {
            lastFocus = focusRequest
            wantsKeyboard = true
            runCatching { focusRequester.requestFocus() }
            onFocusConsumed?.invoke(focusRequest)
        }
    }
    // 实体键盘直通：连上即把焦点给终端（不弹软键盘），Ctrl / Esc / 方向键 / Tab 由 termlib 直接送进 PTY
    LaunchedEffect(interactive, hardwareKeyboard, host.epoch) {
        if (interactive && hardwareKeyboard) runCatching { focusRequester.requestFocus() }
    }

    Column(modifier.background(TerminalColors.background)) {
        val padding = TerminalPadding.current
        // 终端内边距（边距区是容器自己的黑底，见 TerminalPadding）
        BoxWithConstraints(
            Modifier
                .weight(1f)
                .fillMaxWidth()
                .padding(start = padding.left.dp, top = padding.top.dp, end = padding.right.dp, bottom = padding.bottom.dp),
        ) {
            // 扣掉边距（与嵌入按键栏）后的终端可用区域，像素
            val area = PaneSize(
                width = if (constraints.hasBoundedWidth) constraints.maxWidth.toDouble() else 0.0,
                height = if (constraints.hasBoundedHeight) constraints.maxHeight.toDouble() else 0.0,
            )
            val scale = density.density.toDouble()
            val measure = remember(density) { AndroidCellMetrics.measure(density) }
            val emulator = host.emulator
            val grid = host.grid
            val lastFontSize = remember { doubleArrayOf(0.0) }
            val pane = remember(area, grid, density) {
                TerminalPaneLayout.compute(area, grid, scale, measure, previousFontSize = lastFontSize[0])
                    .also { if (area.width > 0 && area.height > 0) lastFontSize[0] = it.fontSize }
            }

            // 本机窗格以舒适字号能容纳的网格（「适配本机」用），布局变化时上报
            val comfortableGrid = remember(area, density) { TerminalPaneLayout.comfortableGrid(area, scale, measure) }
            LaunchedEffect(session, comfortableGrid) {
                val local = comfortableGrid ?: return@LaunchedEffect
                host.paneGrid = local
                if (keyBarPlacement.isInline) TerminalLaunchFit.notePaneGrid(local)
                session.localGridChanged(local)
            }
            // 只在翻转时回报；放到 effect 里，避免在组合 / 布局过程中改可观察状态
            LaunchedEffect(session, pane.underfills) { session.paneUnderfillChanged(pane.underfills) }
            LaunchedEffect(session, pane.overflows) { session.paneOverflowChanged(pane.overflows) }

            val scroll = remember { ViewportScroll() }
            val scope = rememberCoroutineScope()
            // 换网格 / 换字号后停在左下：TUI 的输入框与状态行在底部
            LaunchedEffect(host.epoch, pane.grid, pane.fontSize) { scroll.park() }

            Layout(
                modifier = Modifier
                    .fillMaxSize()
                    .clipToBounds()
                    .pointerInput(scroll) { viewportGestures(scroll, scope) },
                content = {
                    if (emulator != null) {
                        // 换下来的模拟器等 Terminal 离开组合后再关（它的协程 / 输入视图还可能访问）
                        DisposableEffect(emulator) {
                            host.attached = emulator
                            onDispose {
                                if (host.attached === emulator) host.attached = null
                                Handler(Looper.getMainLooper()).post { host.close(emulator) }
                            }
                        }
                        // key：termlib 的输入视图在创建时绑定模拟器，换模拟器必须整体重建；
                        // 网格已知 ⇄ 未知切换时也重建（resizeSuspended 期间它会冻结画笔）
                        key(host.epoch, grid != null) {
                            Terminal(
                                terminalEmulator = emulator,
                                typeface = AndroidCellMetrics.typeface,
                                initialFontSize = AndroidCellMetrics.fontSize(density, pane.fontSize),
                                backgroundColor = TerminalColors.background,
                                foregroundColor = TerminalColors.foreground,
                                keyboardEnabled = interactive,
                                showSoftKeyboard = wantsKeyboard,
                                focusRequester = focusRequester,
                                onTerminalTap = {
                                    if (session.isInteractive) wantsKeyboard = true
                                    currentOnTouch?.invoke()
                                },
                                onImeVisibilityChanged = { visible ->
                                    if (visible) {
                                        wantsKeyboard = true
                                    } else if (SystemClock.uptimeMillis() - host.lastSwapUptime > SWAP_IME_GRACE_MS) {
                                        wantsKeyboard = false
                                    }
                                },
                                modifierManager = host.modifiers,
                                onHyperlinkClick = { link -> openLink(context, link) },
                                onPasteRequest = { readClipboard(context)?.let(host::paste) },
                                // 网格已知：模拟器的网格只由会话（PTY）决定，绝不让视图按自己的尺寸去 resize 它；
                                // 网格未知（旧服务端）：交给 termlib 按窗格自适应
                                resizeSuspended = grid != null,
                            )
                        }
                    }
                },
            ) { measurables, constraints ->
                val viewportWidth = if (constraints.hasBoundedWidth) constraints.maxWidth else 0
                val viewportHeight = if (constraints.hasBoundedHeight) constraints.maxHeight else 0
                // 一律贴左上（只留固定内边距）：放不满时右侧 / 下方是同色黑底，不居中；放不下时由 viewport 滚动
                val contentWidth = if (pane.grid == null) viewportWidth else ceil(pane.gridSize.width).toInt()
                val contentHeight = if (pane.grid == null) viewportHeight else ceil(pane.gridSize.height).toInt()
                val placeable = measurables.firstOrNull()
                    ?.takeIf { contentWidth > 0 && contentHeight > 0 }
                    ?.measure(Constraints.fixed(contentWidth, contentHeight))
                scroll.maxX = maxOf(0, contentWidth - viewportWidth).toFloat()
                scroll.maxY = maxOf(0, contentHeight - viewportHeight).toFloat()
                layout(viewportWidth, viewportHeight) {
                    placeable?.place(-scroll.effectiveX.roundToInt(), -scroll.effectiveY.roundToInt())
                }
            }
        }

        // 按键栏：⌃C / ⇧Tab / ⌃O / ⌃R 一键可达，F 键收进「更多」（TerminalKeyBar.kt）。
        // 有实体键盘（设置为「自动」时）或设置为「始终隐藏」：两种放置都不挂栏。
        val dismissKeyboard = {
            wantsKeyboard = false
            keyboardController?.hide()
            Unit
        }
        when (keyBarPlacement) {
            TerminalKeyBarPlacement.KeyboardAccessory -> {
                // 挂在软键盘上方：随键盘出现；「始终显示」+ 实体键盘时没有软键盘也显示
                val visible = keyBarAllowed && (imeVisible || (keyBarMode == TerminalKeyBarMode.Always && hardwareKeyboard && interactive))
                if (visible) TerminalKeyBar(host = host, inline = false, onDismissKeyboard = dismissKeyboard)
            }
            is TerminalKeyBarPlacement.Inline -> {
                // 只要是嵌入模式就预留高度（按焦点显隐时「适配本机」网格不变，PTY 不会来回改尺寸）；
                // 按键栏整体关掉（实体键盘 / 设置）时不预留
                if (keyBarAllowed) {
                    if (keyBarPlacement.visible) {
                        TerminalKeyBar(host = host, inline = true, onDismissKeyboard = dismissKeyboard)
                    } else {
                        Spacer(Modifier.height(TerminalKeyBarMetrics.inlineHeight))
                    }
                }
            }
        }
    }
}

/**
 * 终端比窗格大时（已到最小字号）的滚动位置；放得下时 max = 0，不滚。
 * `stickBottom`：停在底部（TUI 的输入框与状态行在底部），窗格高度变化（软键盘弹出）时跟着贴底。
 */
private class ViewportScroll {
    private var x by mutableFloatStateOf(0f)
    private var y by mutableFloatStateOf(0f)
    private var stickBottom by mutableStateOf(true)

    /** 由布局写入（内容尺寸 − 窗格尺寸）。 */
    var maxX = 0f
    var maxY = 0f

    val effectiveX: Float get() = x.coerceIn(0f, maxX)
    val effectiveY: Float get() = if (stickBottom) maxY else y.coerceIn(0f, maxY)

    fun park() {
        x = 0f
        stickBottom = true
    }

    /** 手指向下拖（dy > 0）= 看上面的内容。 */
    fun canScrollY(dy: Float): Boolean = if (dy > 0) effectiveY > 0f else effectiveY < maxY

    /** 按手指位移滚动，返回实际消费的位移。 */
    fun scrollBy(dx: Float, dy: Float): Offset {
        val oldX = effectiveX
        val oldY = effectiveY
        val newX = (oldX - dx).coerceIn(0f, maxX)
        val newY = (oldY - dy).coerceIn(0f, maxY)
        x = newX
        y = newY
        if (dy != 0f) stickBottom = newY >= maxY - 0.5f
        return Offset(oldX - newX, oldY - newY)
    }

    var fling: Job? = null
}

/**
 * viewport 的拖动手势。在 Initial 阶段先于 termlib 看到事件：
 * - 横向拖动且内容比窗格宽 → 横向滚动 viewport（termlib 自己不处理横向）；
 * - 纵向拖动且 viewport 在该方向还能滚 → 滚 viewport；到头后放行，交给 termlib 翻本地回滚区；
 * - 其余（点按、长按选择、双指缩放）一律放行。
 * 认领后把事件 consume 掉，termlib 见到已消费的位移会取消自己的手势（它专门为外层认领留了这条路）。
 */
private suspend fun PointerInputScope.viewportGestures(scroll: ViewportScroll, scope: CoroutineScope) {
    val decay = splineBasedDecay<Float>(this)
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        scroll.fling?.cancel()
        if (scroll.maxX <= 0f && scroll.maxY <= 0f) return@awaitEachGesture
        val tracker = VelocityTracker()
        tracker.addPointerInputChange(down)
        var total = Offset.Zero
        var horizontal: Boolean? = null
        while (true) {
            val event = awaitPointerEvent(PointerEventPass.Initial)
            if (horizontal == null && event.changes.count { it.pressed } > 1) return@awaitEachGesture
            val change = event.changes.firstOrNull { it.id == down.id } ?: return@awaitEachGesture
            tracker.addPointerInputChange(change)
            val claimed = horizontal
            if (!change.pressed) {
                if (claimed != null) {
                    change.consume()
                    val velocity = tracker.calculateVelocity()
                    scroll.fling = scope.launch {
                        var last = 0f
                        AnimationState(initialValue = 0f, initialVelocity = if (claimed) velocity.x else velocity.y)
                            .animateDecay(decay) {
                                val step = value - last
                                last = value
                                val used = if (claimed) scroll.scrollBy(step, 0f).x else scroll.scrollBy(0f, step).y
                                if (abs(step - used) > 0.5f) cancelAnimation()
                            }
                    }
                }
                return@awaitEachGesture
            }
            val delta = change.positionChange()
            total += delta
            if (horizontal == null && total.getDistance() > viewConfiguration.touchSlop) {
                horizontal = if (abs(total.x) > abs(total.y)) {
                    if (scroll.maxX > 0f) true else return@awaitEachGesture
                } else {
                    if (scroll.canScrollY(total.y)) false else return@awaitEachGesture
                }
            }
            when (horizontal) {
                true -> {
                    scroll.scrollBy(delta.x, 0f)
                    change.consume()
                }
                false -> {
                    scroll.scrollBy(0f, delta.y)
                    change.consume()
                }
                null -> Unit
            }
        }
    }
}

private fun copyToClipboard(context: Context, text: String) {
    runCatching {
        context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("terminal", text))
    }
}

private fun readClipboard(context: Context): String? = runCatching {
    context.getSystemService(ClipboardManager::class.java)?.primaryClip
        ?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
}.getOrNull()

/** 终端里的超链接：只开 http(s)。 */
private fun openLink(context: Context, link: String) {
    val uri = runCatching { Uri.parse(link) }.getOrNull() ?: return
    if (uri.scheme?.lowercase() !in setOf("http", "https")) return
    runCatching {
        context.startActivity(Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }.onFailure { CoreLog.error(LOG, "open link failed: ${it.javaClass.simpleName}") }
}
