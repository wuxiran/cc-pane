package com.ccpanes.terminal

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import com.ccpanes.core.CoreLog
import com.ccpanes.core.TerminalGeometry
import org.connectbot.terminal.ModifierManager
import org.connectbot.terminal.TerminalEmulator
import org.connectbot.terminal.TerminalEmulatorFactory
import org.connectbot.terminal.VTermKey

private const val LOG = "terminal-host"

/** 终端恒为黑底、浅灰字（与 iOS 同色）。 */
internal object TerminalColors {
    val background = Color.Black
    val foreground = Color(0xFFE6E6E6)
}

/**
 * 粘滞 ctrl：按键栏的 ctrl 键点亮后，下一个按键（软键盘 / 按键栏）带 ctrl，发出后自动复位。
 * termlib 的键盘处理在每次按键后调 [clearTransients]。
 */
@Stable
internal class StickyModifiers : ModifierManager {
    var ctrl by mutableStateOf(false)

    override fun isCtrlActive(): Boolean = ctrl
    override fun isAltActive(): Boolean = false
    override fun isShiftActive(): Boolean = false
    override fun clearTransients() {
        if (ctrl) ctrl = false
    }
}

/**
 * 终端渲染端（对应 iOS 的 `TerminalContainer`）：持有 termlib 的 [TerminalEmulator]（libvterm，无本地 PTY），
 * 把 [TerminalSession] 写来的 VT 文本喂给它，把它吐出的键盘字节回给会话。
 *
 * 网格：模拟器的列数 / 行数**恒等于** PTY 网格，由 [reset] / [resize] 同步设定——不依赖 Compose 布局，
 * 所以快照先于首次布局到达也按 PTY 网格解析回放。字号 / 滚动由 [TerminalHost] 按窗格尺寸决定。
 *
 * 只在主线程使用。
 */
@Stable
internal class TerminalHostState : TerminalSink {
    var onInput: (String) -> Unit = {}
    var onClipboardCopy: (String) -> Unit = {}
    var isEditable = false

    /** 当前模拟器；[reset] 之前为 null（黑屏）。 */
    var emulator: TerminalEmulator? by mutableStateOf(null)
        private set

    /** 每换一个模拟器加一：视图据此重建 termlib 的 `Terminal`（它的输入视图绑定在旧模拟器上）。 */
    var epoch by mutableIntStateOf(0)
        private set

    /** 模拟器当前的网格；null = 未知（旧服务端），由视图按窗格自适应。 */
    var grid: TerminalGeometry? by mutableStateOf(null)
        private set

    /** 本机窗格以舒适字号能容纳的网格（视图布局时写入）：网格未知时新模拟器以它起步。 */
    var paneGrid: TerminalGeometry? = null

    /** 已被视图接管的模拟器：换下来时由视图在离开组合后关闭；没上过屏的在 [reset] 里直接关。 */
    var attached: TerminalEmulator? = null

    /** 最近一次换模拟器的时刻（视图据此忽略重建输入视图引起的键盘收起）。 */
    var lastSwapUptime = 0L
        private set

    val modifiers = StickyModifiers()

    // region TerminalSink

    override fun reset(geometry: TerminalGeometry?) {
        // 每次 attach 换一个全新的模拟器：避免旧屏幕 / 滚动区 / 解析器状态残留
        val old = emulator
        val initial = geometry ?: paneGrid ?: TerminalGeometry(cols = 80, rows = 24)
        emulator = TerminalEmulatorFactory.create(
            looper = Looper.getMainLooper(),
            initialRows = initial.rows,
            initialCols = initial.cols,
            defaultForeground = TerminalColors.foreground,
            defaultBackground = TerminalColors.background,
            onKeyboardInput = ::keyboardOutput,
            onClipboardCopy = { text -> onClipboardCopy(text) },
        )
        grid = geometry
        epoch += 1
        lastSwapUptime = SystemClock.uptimeMillis()
        if (old != null && old !== attached) close(old)
    }

    override fun resize(geometry: TerminalGeometry) {
        // 同步换网格：紧随其后的 write 必须按新网格解析
        grid = geometry
        guarded { emulator?.resize(geometry.rows, geometry.cols) }
    }

    override fun write(text: String) {
        val bytes = text.toByteArray(Charsets.UTF_8)
        guarded { emulator?.writeInput(bytes, 0, bytes.size) }
    }

    // endregion

    // region 输入

    /** 模拟器吐出的键盘字节（用户按键，或它对终端查询的自动应答）。 */
    private fun keyboardOutput(data: ByteArray) {
        deliver(String(data, Charsets.UTF_8))
    }

    private fun deliver(text: String) {
        if (!isEditable || text.isEmpty()) return
        if (TerminalReplyFilter.isAutomaticReply(text)) return
        onInput(text)
    }

    /** 按键栏的键：粘滞 ctrl 由按键栏自己的键消费（termlib 只在键盘输入时消费它）。 */
    fun sendKey(bytes: ByteArray) {
        val out = if (modifiers.ctrl) TerminalKeyBarLayout.applyingControl(bytes) else bytes
        deliver(String(out, Charsets.UTF_8))
        consumeControl()
    }

    /** 方向键：交给模拟器按当前光标模式（DECCKM）生成序列。 */
    fun sendArrow(arrow: TerminalArrow) {
        if (!isEditable) return
        val key = when (arrow) {
            TerminalArrow.Left -> VTermKey.LEFT
            TerminalArrow.Down -> VTermKey.DOWN
            TerminalArrow.Up -> VTermKey.UP
            TerminalArrow.Right -> VTermKey.RIGHT
        }
        guarded { emulator?.dispatchKey(0, key) }
    }

    fun toggleControl() {
        modifiers.ctrl = !modifiers.ctrl
    }

    /** 按键栏的键发出后复位粘滞 ctrl。 */
    fun consumeControl() {
        modifiers.clearTransients()
    }

    /** 粘贴：走模拟器的粘贴通道（程序开了 bracketed paste 时自动加括号）。 */
    fun paste(text: String) {
        if (!isEditable || text.isEmpty()) return
        guarded { emulator?.pasteText(text) }
    }

    // endregion

    /** 视图离开：关掉当前模拟器。 */
    fun dispose() {
        // 推迟一拍：等 termlib 的 Terminal 在同一轮组合里完成自己的收尾
        emulator?.let { target -> Handler(Looper.getMainLooper()).post { close(target) } }
        emulator = null
        attached = null
    }

    fun close(target: TerminalEmulator) {
        guarded { target.close() }
    }

    /** 模拟器已关闭后的调用会抛 IllegalStateException（迟到的写入 / 按键）：丢弃即可。 */
    private inline fun guarded(action: () -> Unit) {
        try {
            action()
        } catch (e: IllegalStateException) {
            CoreLog.error(LOG, "emulator call dropped: ${e.javaClass.simpleName}")
        }
    }
}
