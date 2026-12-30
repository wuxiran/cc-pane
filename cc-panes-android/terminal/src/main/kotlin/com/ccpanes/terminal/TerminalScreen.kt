package com.ccpanes.terminal

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.OpenInFull
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.ccpanes.core.APIClient
import kotlin.time.Duration.Companion.milliseconds
import kotlinx.coroutines.delay

/** 外壳加进终端页菜单的一项。 */
data class TerminalMenuAction(val title: String, val icon: ImageVector, val onClick: () -> Unit)

/**
 * 终端页：顶栏（返回 / 标题 /「适配本机」/ 菜单）+ 状态条 + 终端。
 *
 * 会话状态机随页面创建：进入即 attach，离开 detach；切后台断开、回前台重连。
 *
 * @param api 会话所在电脑的 REST 客户端（WS 握手地址 / 令牌也从它取）。
 * @param canWrite 电脑端是否允许远程写入；否 = 只读（不发输入、不给「适配本机」）。
 * @param onClose 顶栏返回键；null = 不显示返回键（嵌在分屏里时）。
 * @param onImmersiveChange 进入 / 离开终端页时回调 true / false：外层据此隐藏底部 tab 栏与状态条。
 * @param focusRequest / onFocusConsumed / onTouch 多窗格用，见 [TerminalHost]。
 * @param keyBarMode 设置 →「按键栏」（[TerminalKeyBarMode.current]）。
 * @param extraMenu 外壳加进菜单的一项（定时任务）；null = 不显示。
 */
@Composable
fun TerminalScreen(
    sessionId: String,
    title: String,
    api: APIClient,
    canWrite: Boolean,
    modifier: Modifier = Modifier,
    onClose: (() -> Unit)? = null,
    onImmersiveChange: (Boolean) -> Unit = {},
    focusRequest: Int = 0,
    onFocusConsumed: ((Int) -> Unit)? = null,
    onTouch: (() -> Unit)? = null,
    keyBarPlacement: TerminalKeyBarPlacement = TerminalKeyBarPlacement.KeyboardAccessory,
    keyBarMode: TerminalKeyBarMode = TerminalKeyBarMode.Auto,
    extraMenu: TerminalMenuAction? = null,
) {
    val scope = rememberCoroutineScope()
    val session = remember(sessionId, api, canWrite) { TerminalSession(sessionId, api, canWrite, scope) }
    TerminalScreen(
        session = session,
        title = title,
        modifier = modifier,
        onClose = onClose,
        onImmersiveChange = onImmersiveChange,
        focusRequest = focusRequest,
        onFocusConsumed = onFocusConsumed,
        onTouch = onTouch,
        keyBarPlacement = keyBarPlacement,
        keyBarMode = keyBarMode,
        extraMenu = extraMenu,
    )
}

/** 同上，会话由调用方持有（[TerminalSession] 的 scope 须在主线程，且至少活到本页离开）。本页负责 attach / detach。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TerminalScreen(
    session: TerminalSession,
    title: String,
    modifier: Modifier = Modifier,
    onClose: (() -> Unit)? = null,
    onImmersiveChange: (Boolean) -> Unit = {},
    focusRequest: Int = 0,
    onFocusConsumed: ((Int) -> Unit)? = null,
    onTouch: (() -> Unit)? = null,
    keyBarPlacement: TerminalKeyBarPlacement = TerminalKeyBarPlacement.KeyboardAccessory,
    keyBarMode: TerminalKeyBarMode = TerminalKeyBarMode.Auto,
    extraMenu: TerminalMenuAction? = null,
) {
    // 调试：TerminalDebug.terminalFocus 进页即弹键盘（截图验证按键栏）
    val effectiveFocusRequest = if (focusRequest == 0 && TerminalDebug.terminalFocus) 1 else focusRequest

    Column(modifier.fillMaxSize().background(Color.Black)) {
        // 终端恒为黑底：顶栏也固定深色，浅色模式下不出现白条压黑屏
        TopAppBar(
            title = { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontSize = 17.sp, fontWeight = FontWeight.SemiBold) },
            navigationIcon = {
                if (onClose != null) {
                    IconButton(onClick = onClose) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回") }
                }
            },
            actions = {
                if (session.suggestsFitLocal) {
                    // 跟随电脑尺寸但明显放不满，或字号到了可读下限仍放不下：小胶囊入口，一点即开「适配本机尺寸」（只读时不出现）
                    OutlinedButton(
                        onClick = { session.setFitsLocal(true) },
                        shape = CircleShape,
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 0.dp),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = Color.White),
                        modifier = Modifier.height(30.dp).testTag("terminal.fitLocal"),
                    ) {
                        Icon(Icons.Filled.OpenInFull, contentDescription = null, modifier = Modifier.size(14.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("适配本机", fontSize = 12.sp, fontWeight = FontWeight.Medium)
                    }
                }
                TerminalMenu(session, extraMenu)
            },
            colors = TopAppBarDefaults.topAppBarColors(
                containerColor = Color.Black,
                scrolledContainerColor = Color.Black,
                titleContentColor = Color.White,
                navigationIconContentColor = Color.White,
                actionIconContentColor = Color.White,
            ),
        )
        StatusBanner(session)
        TerminalHost(
            session = session,
            // 底部让出导航条与软键盘（按键栏随之贴在软键盘上方）；外层已消费这些 inset 时为 0
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal)),
            focusRequest = effectiveFocusRequest,
            onFocusConsumed = onFocusConsumed,
            onTouch = onTouch,
            keyBarPlacement = keyBarPlacement,
            keyBarMode = keyBarMode,
        )
    }

    // 以下 effect 写在 TerminalHost 之后：它在自己的 effect 里把渲染端绑到会话上，attach 必须在那之后
    // （mock 会话在 attach 里同步写屏）。
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(session, lifecycleOwner) {
        // 切后台断开、回前台重连（iOS：scenePhase .background / .active）
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_STOP -> session.suspend()
                Lifecycle.Event.ON_START -> session.resume()
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        session.attach()
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            session.detach()
        }
    }

    val currentImmersive by rememberUpdatedState(onImmersiveChange)
    DisposableEffect(Unit) {
        currentImmersive(true)
        onDispose { currentImmersive(false) }
    }

    // 调试：TerminalDebug.fitOnOpen 连上后自动打开「适配本机尺寸」（无界面验证用）
    LaunchedEffect(session) {
        if (!TerminalDebug.fitOnOpen) return@LaunchedEffect
        while (!session.isInteractive) delay(200.milliseconds)
        delay(500.milliseconds)
        session.setFitsLocal(true)
    }
}

@Composable
private fun TerminalMenu(session: TerminalSession, extra: TerminalMenuAction?) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { expanded = true }) { Icon(Icons.Filled.MoreVert, contentDescription = "更多") }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            // 开：PTY 改成本机窗格网格（CLI 在本机原生排版，电脑端同会话随之变窄）；
            // 电脑端重新聚焦该会话会按它的尺寸改回，此时自动关闭。关：不主动改回。
            DropdownMenuItem(
                text = { Text("适配本机尺寸") },
                leadingIcon = { Icon(Icons.Filled.OpenInFull, contentDescription = null) },
                trailingIcon = { if (session.fitsLocal) Icon(Icons.Filled.Check, contentDescription = "已开启") },
                enabled = session.isInteractive,
                onClick = {
                    session.setFitsLocal(!session.fitsLocal)
                    expanded = false
                },
            )
            DropdownMenuItem(
                text = { Text("重新连接") },
                leadingIcon = { Icon(Icons.Filled.Refresh, contentDescription = null) },
                onClick = {
                    session.attach()
                    expanded = false
                },
            )
            if (extra != null) {
                DropdownMenuItem(
                    text = { Text(extra.title) },
                    leadingIcon = { Icon(extra.icon, contentDescription = null) },
                    onClick = {
                        expanded = false
                        extra.onClick()
                    },
                )
            }
            session.ptyGeometry?.let { g ->
                DropdownMenuItem(
                    text = { Text("PTY ${g.cols}×${g.rows}${if (session.fitsLocal) " · 本机" else ""}") },
                    enabled = false,
                    onClick = {},
                )
            }
        }
    }
}

@Composable
private fun StatusBanner(session: TerminalSession) {
    when (val phase = session.phase) {
        TerminalSession.Phase.Connected ->
            if (!session.canWrite) Banner("只读模式：电脑端未允许远程写入", Color(0xFFFF9500))
        TerminalSession.Phase.Connecting -> Banner("连接中…", Color(0xFF8E8E93))
        TerminalSession.Phase.Reconnecting -> Banner("连接中断，正在重试…", Color(0xFFFF9500))
        TerminalSession.Phase.Suspended -> Banner("已暂停（后台）", Color(0xFF8E8E93))
        is TerminalSession.Phase.Exited -> Banner("会话已退出${phase.code?.let { "（$it）" } ?: ""}", Color(0xFF8E8E93))
        is TerminalSession.Phase.Failed -> Banner(phase.message, Color(0xFFFF3B30))
    }
}

@Composable
private fun Banner(text: String, color: Color) {
    Text(
        text = text,
        color = Color.White,
        fontSize = 13.sp,
        textAlign = TextAlign.Center,
        modifier = Modifier
            .fillMaxWidth()
            .background(color.copy(alpha = 0.25f))
            .padding(vertical = 4.dp),
    )
}
