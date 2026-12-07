package com.ccpanes.android

import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.android.ui.CCPanesApp

/**
 * 唯一的 Activity（edge-to-edge，Compose）。调试启动参数走 intent extras（[LaunchArgs.keys]）：
 *
 * ```
 * adb shell am start -n com.ccpanes.android/.MainActivity --es directAddress http://10.0.2.2:18081 --es initialTab terminal
 * ```
 *
 * 进程还在时再次带不同参数启动，会按新参数重建会话（[AppContainer.session]）。
 */
class MainActivity : ComponentActivity() {
    private var session by mutableStateOf<AppSession?>(null)

    private val container: AppContainer get() = (application as CCPanesApplication).container

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        applySystemBars(dark = true)
        session = container.session(launchArgs(intent), fresh = savedInstanceState == null)
        consumeOpenTransfers(intent)
        setContent {
            val current = session ?: return@setContent
            // 会话换了（带新调试参数重新启动）就整棵重建
            key(current) { CCPanesApp(container, current, onDarkTheme = ::applySystemBars) }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        session = container.session(launchArgs(intent), fresh = true)
        consumeOpenTransfers(intent)
    }

    /** 「收到文件」通知点按：打开传输页（不是调试参数，不会重建会话）。 */
    private fun consumeOpenTransfers(intent: Intent?) {
        if (intent?.getBooleanExtra(EXTRA_OPEN_TRANSFERS, false) != true) return
        intent.removeExtra(EXTRA_OPEN_TRANSFERS)
        container.openTransfersRequested = true
    }

    private fun applySystemBars(dark: Boolean) {
        val style = if (dark) SystemBarStyle.dark(Color.TRANSPARENT) else SystemBarStyle.light(Color.TRANSPARENT, Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = style, navigationBarStyle = style)
    }

    companion object {
        const val EXTRA_OPEN_TRANSFERS = "com.ccpanes.android.openTransfers"
    }

    private fun launchArgs(intent: Intent?): LaunchArgs {
        val extras = intent?.extras ?: return LaunchArgs.None
        val values = LaunchArgs.keys.mapNotNull { key ->
            @Suppress("DEPRECATION") // 值可能是 String（--es）或 Boolean（--ez）
            extras.get(key)?.toString()?.let { key to it }
        }.toMap()
        return LaunchArgs(values)
    }
}
