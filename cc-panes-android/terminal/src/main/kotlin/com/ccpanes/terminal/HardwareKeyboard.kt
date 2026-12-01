package com.ccpanes.terminal

import android.content.res.Configuration

/**
 * 实体键盘是否在场（对应 iOS 的 `GCKeyboard.coalesced != nil`）。
 * 接入 / 断开会触发 Configuration 变化，Compose 里读 `LocalConfiguration.current` 即可随之重组。
 */
object HardwareKeyboard {
    fun isConnected(configuration: Configuration): Boolean =
        configuration.keyboard != Configuration.KEYBOARD_NOKEYS &&
            configuration.keyboard != Configuration.KEYBOARD_UNDEFINED &&
            configuration.hardKeyboardHidden != Configuration.HARDKEYBOARDHIDDEN_YES
}
