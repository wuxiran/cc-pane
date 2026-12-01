package com.ccpanes.android.ui

import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import com.ccpanes.android.AppContainer
import com.ccpanes.android.AppSession
import com.ccpanes.android.connect.ConnectView
import com.ccpanes.android.connect.LOCAL_NETWORK_SDK
import com.ccpanes.android.home.HomeScene
import com.ccpanes.core.design.CCPanesTheme
import com.ccpanes.core.design.DK
import com.ccpanes.core.platform.NsdLanBrowser
import kotlinx.coroutines.launch

/**
 * 根界面：外观 → 主题；未连接 → 连接页；已连接（地址簿非空或只用本机）→ 首页。
 *
 * @param onDarkTheme 当前是否深色（Activity 据此设置系统栏图标深浅）。
 */
@Composable
fun CCPanesApp(container: AppContainer, session: AppSession, onDarkTheme: (Boolean) -> Unit) {
    val dark = container.appearance.appearance.darkTheme ?: isSystemInDarkTheme()
    LaunchedEffect(dark) { onDarkTheme(dark) }
    CCPanesTheme(darkTheme = dark) {
        LocalNetworkPermission(container, session)
        Surface(Modifier.fillMaxSize(), color = DK.canvas) {
            if (session.model.showsHome) {
                HomeScene(container, session)
            } else {
                ConnectView(session.model, session.args)
            }
        }
    }
}

/**
 * Android 17 起访问局域网（直连电脑、mDNS 发现）要运行时权限：每次进程启动问一次（没授权时），
 * 授权后立即重连。被拒后连接页「附近的电脑」里还有一个手动授权入口。
 */
@Composable
private fun LocalNetworkPermission(container: AppContainer, session: AppSession) {
    if (Build.VERSION.SDK_INT < LOCAL_NETWORK_SDK) return
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) scope.launch { session.hub.refreshAll() }
    }
    LaunchedEffect(Unit) {
        if (!container.localNetworkAsked && !NsdLanBrowser.hasLocalNetworkPermission(context)) {
            container.localNetworkAsked = true
            launcher.launch(NsdLanBrowser.LOCAL_NETWORK_PERMISSION)
        }
    }
}
