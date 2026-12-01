package com.ccpanes.terminal

import com.ccpanes.core.KeyValueStore

// 实体键盘（蓝牙 / USB 键盘）在场时，终端按键栏的 esc / ⌃C / 方向键 / tab 键盘上都有，
// 再挂一条栏只是挤占终端高度。按键直通由终端视图负责（Ctrl / Esc / 方向键 / Tab），
// 这里只决定按键栏显不显示。实体键盘探测见 HardwareKeyboard.kt。

/** 设置 →「按键栏」。 */
enum class TerminalKeyBarMode(val rawValue: String, val label: String) {
    /** 按是否连接实体键盘：有键盘隐藏，没有显示（默认）。 */
    Auto("auto", "自动（有实体键盘时隐藏）"),
    Always("always", "始终显示"),
    Never("never", "始终隐藏"),
    ;

    val id: String get() = rawValue

    fun showsKeyBar(hardwareKeyboard: Boolean): Boolean = when (this) {
        Auto -> !hardwareKeyboard
        Always -> true
        Never -> false
    }

    companion object {
        /** 持久化键（与 iOS 的 UserDefaults 键同名）。 */
        const val key = "terminal.keyBarMode"

        fun of(rawValue: String?): TerminalKeyBarMode? = entries.firstOrNull { it.rawValue == rawValue }

        fun current(store: KeyValueStore): TerminalKeyBarMode = of(store.string(key)) ?: Auto
    }
}
