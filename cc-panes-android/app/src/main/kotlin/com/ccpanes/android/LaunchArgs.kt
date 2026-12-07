package com.ccpanes.android

/**
 * 调试启动参数（对应 iOS 的 `-key value` 启动参数，那边经 `UserDefaults.standard` 读取）。
 * Android 用 MainActivity 的 intent extras 传：
 * `adb shell am start -n com.ccpanes.android/.MainActivity --es directAddress http://10.0.2.2:18081 --es acpMock YES`。
 * 布尔值接受 `YES` / `true` / `1`（`--ez key true` 也行）。纯数据，不依赖 Android。
 */
class LaunchArgs(values: Map<String, String> = emptyMap()) {
    val values: Map<String, String> = values.filterValues { it.isNotEmpty() }

    fun string(key: String): String? = values[key]

    fun bool(key: String): Boolean = when (values[key]?.lowercase()) {
        "yes", "true", "1" -> true
        else -> false
    }

    val isEmpty: Boolean get() = values.isEmpty()

    override fun equals(other: Any?): Boolean = other is LaunchArgs && other.values == values

    override fun hashCode(): Int = values.hashCode()

    companion object {
        val None = LaunchArgs()

        /** 支持的参数名（MainActivity 只读这些 extras）。 */
        val keys: List<String> = listOf(
            "pairAddress", "pairCode", "directAddress", "directOnly", "connectMode",
            "initialTab", "searchQuery", "openSession", "openChat", "openNewChat",
            "acpMock", "mockMirror", "mockContacts", "localMock", "openLocalChat", "localAutoSend", "localImportCode",
            "openContact", "contactDetail", "appearance", "simulateOffline",
            "layoutPicker", "layoutPickerQuery", "layoutPickerDetent", "mirrorLayout", "launchSheet", "workspaceOpen",
            "mockTermCols", "mockTermResizeAfter", "fitOnOpen", "terminalFocus", "openTransfers",
        )
    }
}
