package com.ccpanes.terminal

// 终端软键盘上方的按键栏：esc / ⌃C / ⇧Tab / ⌃O / ⌃R / tab / ctrl / 符号 / F1–F8 / 方向键。
// 面向 Claude Code / Codex：⌃C、⇧Tab、⌃O、⌃R 一键可达，F 键收进「更多」页。
// 布局与字节映射是纯数据（`TerminalKeyBarLayout`），单测锁住；视图（TerminalKeyBar.kt）只负责摆放与派发。

/** 一个按键的动作。 */
sealed interface TerminalKeyAction {
    /** 原样发出的字节（控制字符 / 转义序列 / 可打印字符）。 */
    class Send(val bytes: ByteArray) : TerminalKeyAction {
        override fun equals(other: Any?): Boolean = other is Send && bytes.contentEquals(other.bytes)
        override fun hashCode(): Int = bytes.contentHashCode()
        override fun toString(): String = "Send(${bytes.joinToString(" ") { "%02x".format(it) }})"
    }

    /** ctrl 修饰键（粘滞：下一个按键带 ctrl，发送后自动复位）。 */
    data object CtrlModifier : TerminalKeyAction

    /** 方向键：按终端当前光标模式（DECCKM）由终端模拟器生成序列，长按连发。 */
    data class Arrow(val arrow: TerminalArrow) : TerminalKeyAction

    /** 切换中段按键页（常用 ⇄ 更多）。 */
    data class Page(val page: TerminalKeyPage) : TerminalKeyAction

    /** 触摸手势是否上报给程序（鼠标模式）。 */
    data object ToggleTouch : TerminalKeyAction

    /** 收起键盘。 */
    data object DismissKeyboard : TerminalKeyAction
}

enum class TerminalArrow { Left, Down, Up, Right }

enum class TerminalKeyPage { Primary, More }

data class TerminalKeySpec(
    val id: String,
    /** 按钮文字（有 symbol 时不显示）。 */
    val title: String,
    /** 图标名（沿用 iOS 的 SF Symbol 名，视图层映射成 Material 图标）。 */
    val symbol: String? = null,
    val accessibility: String,
    val action: TerminalKeyAction,
    /** 强调色（⌃C 中断）。 */
    val emphasized: Boolean = false,
)

/** 按键栏布局：左右两端固定、中段可横向滚动（窄屏放不下时滑动）。 */
object TerminalKeyBarLayout {
    const val esc: Byte = 0x1b

    /** ⌃<字母> 的控制字节（A=0x01 … Z=0x1a）。 */
    fun control(letter: Char): Byte = (letter.uppercaseChar().code and 0x1f).toByte()

    private fun bytes(vararg values: Int): ByteArray = ByteArray(values.size) { values[it].toByte() }

    fun key(
        id: String,
        title: String,
        accessibility: String,
        action: TerminalKeyAction,
        symbol: String? = null,
        emphasized: Boolean = false,
    ) = TerminalKeySpec(id = id, title = title, symbol = symbol, accessibility = accessibility, action = action, emphasized = emphasized)

    fun text(s: String, accessibility: String) = key(s, s, accessibility, TerminalKeyAction.Send(s.toByteArray(Charsets.UTF_8)))

    /** 左端固定：esc、⌃C（中断，最常用，任何宽度下都不滚走）。 */
    val leading: List<TerminalKeySpec> = listOf(
        key("esc", "esc", "Escape", TerminalKeyAction.Send(byteArrayOf(esc))),
        key("ctrl-c", "⌃C", "Control C，中断", TerminalKeyAction.Send(byteArrayOf(control('c'))), emphasized = true),
    )

    /**
     * 中段「常用」页：Claude Code / Codex 的组合键在前（窄屏不滑动也能看到 ⇧Tab / ⌃O / ⌃R），
     * 符号键在后，最后是「更多」。
     */
    val primary: List<TerminalKeySpec> = listOf(
        key("shift-tab", "⇧Tab", "Shift Tab，切换权限模式", TerminalKeyAction.Send(bytes(0x1b, 0x5b, 0x5a))), // ESC [ Z
        key("ctrl-o", "⌃O", "Control O，展开详情", TerminalKeyAction.Send(byteArrayOf(control('o')))),
        key("ctrl-r", "⌃R", "Control R，搜索历史", TerminalKeyAction.Send(byteArrayOf(control('r')))),
        key("tab", "tab", "Tab", TerminalKeyAction.Send(bytes(0x09)), symbol = "arrow.right.to.line"),
        key("ctrl", "ctrl", "Control 修饰键", TerminalKeyAction.CtrlModifier),
        key("ctrl-d", "⌃D", "Control D", TerminalKeyAction.Send(byteArrayOf(control('d')))),
        key("ctrl-l", "⌃L", "Control L，清屏", TerminalKeyAction.Send(byteArrayOf(control('l')))),
        text("~", "波浪号"),
        text("|", "竖线"),
        text("/", "斜杠"),
        text("-", "减号"),
        key("more", "更多", "更多按键", TerminalKeyAction.Page(TerminalKeyPage.More), symbol = "ellipsis"),
    )

    /** 中段「更多」页：F1–F8 与触摸上报开关（对这类 CLI 不常用）。 */
    val more: List<TerminalKeySpec> = listOf(
        key("back", "返回", "返回常用按键", TerminalKeyAction.Page(TerminalKeyPage.Primary), symbol = "chevron.backward"),
    ) + (1..8).map { n ->
        key("f$n", "F$n", "F$n", TerminalKeyAction.Send(functionKey(n)))
    } + listOf(
        key("touch", "手势", "触摸手势上报开关", TerminalKeyAction.ToggleTouch, symbol = "hand.draw"),
    )

    /** 右端固定：方向键（选项菜单必需）+ 收键盘。 */
    val trailing: List<TerminalKeySpec> = listOf(
        key("left", "←", "左", TerminalKeyAction.Arrow(TerminalArrow.Left), symbol = "arrow.left"),
        key("down", "↓", "下", TerminalKeyAction.Arrow(TerminalArrow.Down), symbol = "arrow.down"),
        key("up", "↑", "上", TerminalKeyAction.Arrow(TerminalArrow.Up), symbol = "arrow.up"),
        key("right", "→", "右", TerminalKeyAction.Arrow(TerminalArrow.Right), symbol = "arrow.right"),
        key("hide", "收起", "收起键盘", TerminalKeyAction.DismissKeyboard, symbol = "keyboard.chevron.compact.down"),
    )

    fun middle(page: TerminalKeyPage): List<TerminalKeySpec> = if (page == TerminalKeyPage.Primary) primary else more

    val all: List<TerminalKeySpec> get() = leading + primary + more + trailing

    fun spec(id: String): TerminalKeySpec? = all.firstOrNull { it.id == id }

    /**
     * 粘滞 ctrl 作用到按键栏自己的键上：单字节可打印字符（0x20–0x7e）按 `& 0x1f` 折成控制字节
     * （`/` → 0x0f、`-` → 0x0d…），多字节序列（⇧Tab、F 键）与本身已是控制字节的键原样发。
     */
    fun applyingControl(bytes: ByteArray): ByteArray {
        if (bytes.size != 1) return bytes
        val byte = bytes[0].toInt() and 0xff
        if (byte !in 0x20..0x7e) return bytes
        return byteArrayOf((byte and 0x1f).toByte())
    }

    /** ctrl 已锁定、但当前页看不到 ctrl 键（在「更多」页）时，在翻页键（更多 / 返回）上挂锁定标记。 */
    fun showsControlBadge(spec: TerminalKeySpec, page: TerminalKeyPage, controlLocked: Boolean): Boolean {
        if (!controlLocked || spec.action !is TerminalKeyAction.Page) return false
        return middle(page).none { it.action == TerminalKeyAction.CtrlModifier }
    }

    /** xterm 的 F1–F12：F1–F4 = SS3 P/Q/R/S，F5 起 CSI n ~。 */
    fun functionKey(n: Int): ByteArray = when (n) {
        in 1..4 -> bytes(0x1b, 0x4f, 0x50 + n - 1)
        else -> {
            val code = mapOf(5 to "15", 6 to "17", 7 to "18", 8 to "19", 9 to "20", 10 to "21", 11 to "23", 12 to "24")[n] ?: "15"
            bytes(0x1b, 0x5b) + code.toByteArray(Charsets.US_ASCII) + bytes(0x7e)
        }
    }
}
