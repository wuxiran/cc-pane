package com.ccpanes.android.tabs

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ccpanes.android.R
import com.ccpanes.chat.AcpService
import com.ccpanes.chat.ChatRoute
import com.ccpanes.chat.ui.ChatScreen
import com.ccpanes.chat.ui.ChatScreenExtras

/** App 图标（连接页品牌头、空对话首屏共用）：圆角底 + 启动图标前景。 */
@Composable
fun AppLogo(size: Dp, modifier: Modifier = Modifier) {
    Box(modifier.size(size).clip(RoundedCornerShape(size * 0.22f)).background(Color(0xFF16181D)), Alignment.Center) {
        // 前景按自适应图标 108dp 画布绘制，内容在中央 2/3：放大到 1.5 倍后裁掉留白
        Image(painterResource(R.drawable.ic_launcher_foreground), contentDescription = null, modifier = Modifier.requiredSize(size * 1.5f))
    }
}

/**
 * 对话页的接入点（电脑上的 Agent 对话、Bot 对话共用）：`:chat` 的 [ChatScreen]，
 * 空会话首屏用 App 图标，换引擎后的新对话交回外壳的导航。
 *
 * @param onOpen 打开另一个对话（换引擎后的新对话 / 「回到原对话」）。
 */
@Composable
fun ChatScreenHost(
    route: ChatRoute,
    service: AcpService,
    canWrite: Boolean,
    desktopTabExists: Boolean,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    onOpen: (ChatRoute) -> Unit = {},
    extras: ChatScreenExtras = ChatScreenExtras(),
) {
    ChatScreen(
        route = route,
        service = service,
        canWrite = canWrite,
        modifier = modifier,
        desktopTabExists = desktopTabExists,
        onBack = onBack,
        onOpen = onOpen,
        startLogo = { AppLogo(72.dp) },
        extras = extras,
    )
}
