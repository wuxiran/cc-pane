package com.ccpanes.android

/** 外观：跟随系统 / 浅色 / 深色（设置页可改；调试 `--es appearance light|dark`）。 */
enum class AppAppearance(val rawValue: String, val label: String) {
    System("system", "跟随系统"),
    Light("light", "浅色"),
    Dark("dark", "深色"),
    ;

    /** null = 跟随系统。 */
    val darkTheme: Boolean?
        get() = when (this) {
            System -> null
            Light -> false
            Dark -> true
        }

    companion object {
        /** 持久化键（与 iOS `@AppStorage("appearance")` 同名）。 */
        const val KEY = "appearance"

        /** 与 iOS 一样默认深色。 */
        val default = Dark

        fun of(rawValue: String?): AppAppearance? = entries.firstOrNull { it.rawValue == rawValue }
    }
}
