package com.ccpanes.core

import kotlinx.serialization.Serializable

/**
 * `/api/device/info` 的 `macPrivacy` 字段（cc-panes-web routes/device.rs）：这台电脑上的
 * CC-Panes 是否有 macOS「完全磁盘访问权限」。非 macOS 与旧服务端缺失。
 */
@Serializable
data class MacPrivacyInfo(
    /** `granted` / `denied` / `unknown`；未知值按 unknown 处理。 */
    val fullDiskAccess: String? = null,
)

/** 远程端看不到 Mac 屏幕上的系统隐私弹窗：电脑端没授权时给一次性轻提示（不阻断）。提示行 UI 在 `:app`。 */
object MacPrivacyHint {
    const val title = "电脑端可能弹出隐私确认框"
    const val message = "这台 Mac 上的 CC-Panes 没有「完全磁盘访问权限」。会话里的 CLI 访问桌面、文稿、下载、iCloud Drive 或外接盘时，Mac 会在电脑屏幕上弹系统确认框，在这里看不到——会话可能一直卡住或报「无权限」。需要时在电脑上：系统设置 → 隐私与安全性 → 完全磁盘访问权限，打开 CC-Panes。"

    fun needsHint(info: DeviceInfo?): Boolean = info?.macPrivacy?.fullDiskAccess == "denied"

    /** 「知道了」的持久化键（存 [KeyValueStore]）。 */
    fun dismissKey(computerId: String): String = "macPrivacyHint.dismissed.$computerId"
}
