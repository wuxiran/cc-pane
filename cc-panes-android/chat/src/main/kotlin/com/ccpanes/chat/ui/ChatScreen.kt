package com.ccpanes.chat.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.DesktopAccessDisabled
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.StopCircle
import androidx.compose.material.icons.filled.UnfoldLess
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import com.ccpanes.chat.AcpChatSession
import com.ccpanes.chat.AcpService
import com.ccpanes.chat.ChatColumn
import com.ccpanes.chat.ChatHeaderStatus
import com.ccpanes.chat.ChatMetrics
import com.ccpanes.chat.ChatRoute
import com.ccpanes.chat.ChatRowGroup
import com.ccpanes.chat.ChatToolFold
import com.ccpanes.chat.ChatTurnLayout
import com.ccpanes.chat.ChatUnavailableCopy
import com.ccpanes.chat.DockedCard
import com.ccpanes.chat.SpeechBackend
import kotlinx.coroutines.launch

/**
 * 创建并记住一个对话会话（绑定到当前组合的协程作用域：离开页面即停掉连接 / 重试）。
 * 屏幕旋转等配置变更会重建并从头续传；要跨配置变更保留，请由上层（ViewModel 等）持有 [AcpChatSession] 后传给 [ChatScreen]。
 */
@Composable
fun rememberAcpChatSession(chatId: String, service: AcpService, canWrite: Boolean): AcpChatSession {
    val scope = rememberCoroutineScope()
    return remember(chatId, service) { AcpChatSession(chatId, service, canWrite, scope) }
}

/** 外壳加进「更多」菜单的一项。 */
data class ChatMenuAction(val title: String, val icon: ImageVector, val onClick: () -> Unit)

/**
 * 外壳给对话页补充的内容（定时任务）。
 *
 * @param stopWarning 「结束对话」确认框里追加的一段。
 * @param onConfirmStop 确认框弹出时回调：外壳据此刷新 [stopWarning] 的来源。
 */
data class ChatScreenExtras(
    val menu: ChatMenuAction? = null,
    val stopWarning: String? = null,
    val onConfirmStop: () -> Unit = {},
)

/**
 * 对话页（对齐桌面 Agent Chat 标签）：顶部紧凑会话栏（返回 · 引擎 · 工作目录 · 状态；右侧工具卡折叠 / 更多）、
 * 阅读列（用户气泡 / 助手正文 / 思考 / 工具卡）、底部停靠卡 + 输入区。切后台断开、回前台按最后 seq 续传。
 *
 * @param desktopTabExists 电脑端布局里有这个 chatId 的 Agent 标签（镜像卡）。404 时据此判断是「还没开始」还是「真的不在了」。
 * @param onBack 返回上一页；null = 不显示返回键（内嵌在别的页面里时）。
 * @param onOpen 打开另一个对话（换引擎后的新对话 / 横幅「回到原对话」），由 `:app` 的导航处理。
 * @param startLogo 空会话首屏的 logo（App 图标）；不传用引擎徽标。
 */
@Composable
fun ChatScreen(
    route: ChatRoute,
    service: AcpService,
    canWrite: Boolean,
    modifier: Modifier = Modifier,
    desktopTabExists: Boolean = false,
    onBack: (() -> Unit)? = null,
    onOpen: (ChatRoute) -> Unit = {},
    startLogo: (@Composable () -> Unit)? = null,
    extras: ChatScreenExtras = ChatScreenExtras(),
) {
    val session = rememberAcpChatSession(route.chatId, service, canWrite)
    ChatScreen(route, session, modifier, desktopTabExists, onBack, onOpen, startLogo, extras = extras)
}

/** 同上，会话由调用方持有（生命周期内本页负责 attach / detach / 前后台暂停恢复）。 */
@Composable
fun ChatScreen(
    route: ChatRoute,
    session: AcpChatSession,
    modifier: Modifier = Modifier,
    desktopTabExists: Boolean = false,
    onBack: (() -> Unit)? = null,
    onOpen: (ChatRoute) -> Unit = {},
    startLogo: (@Composable () -> Unit)? = null,
    speechBackend: SpeechBackend = rememberSystemSpeechBackend(),
    extras: ChatScreenExtras = ChatScreenExtras(),
) {
    val scope = rememberCoroutineScope()
    var draft by rememberSaveable(route.chatId) { mutableStateOf("") }
    var confirmStop by remember { mutableStateOf(false) }
    var toolFold by remember { mutableStateOf(ChatToolFold()) }

    DisposableEffect(session) {
        session.attach()
        onDispose { session.detach() }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_START) { session.resume() }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { session.suspend() }

    val state = session.state
    val engineId = state.snapshot?.engineId ?: route.engineId
    val status = ChatHeaderStatus.of(session.link, state.phase)

    BoxWithConstraints(modifier.fillMaxSize().background(CT.content)) {
        val metrics = ChatMetrics.forWidth(maxWidth.value)
        // 正文列宽 = 屏宽 − 两侧边距，超宽封顶；气泡按它的比例限宽
        val columnWidth = minOf(maxWidth.value - metrics.gutter * 2, ChatColumn.MAX_WIDTH).coerceAtLeast(0f)
        CompositionLocalProvider(
            LocalChatMetrics provides metrics,
            LocalChatToolFold provides toolFold,
            LocalChatColumnWidth provides columnWidth,
        ) {
            Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding().imePadding()) {
                ChatTopBar(
                    session = session, title = route.title, engineId = engineId, status = status, narrow = metrics.narrow,
                    toolFold = toolFold, onBack = onBack,
                    onToggleFold = { toolFold = ChatToolFold(seq = toolFold.seq + 1, expanded = !toolFold.expanded) },
                    menu = extras.menu,
                    onStop = {
                        confirmStop = true
                        extras.onConfirmStop()
                    },
                    onSwitched = { result ->
                        // 换引擎后打开新对话（原对话保持不动）
                        result.chatId?.let { onOpen(ChatRoute(it, route.title, result.targetEngineId, route.computerId)) }
                    },
                )
                ChatTranscript(session, engineId, desktopTabExists, startLogo, Modifier.weight(1f))
                Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
                    Column(
                        Modifier
                            .widthIn(max = (ChatColumn.MAX_WIDTH + metrics.gutter * 2).dp)
                            .fillMaxWidth()
                            .padding(
                                start = metrics.gutter.dp, end = metrics.gutter.dp,
                                top = if (metrics.narrow) 8.dp else 12.dp, bottom = if (metrics.narrow) 10.dp else 16.dp,
                            ),
                    ) {
                        val handoff = session.pendingHandoff
                        if (handoff != null && !state.phase.isTerminal) {
                            ChatHandoffBannerView(
                                handoff,
                                Modifier.padding(bottom = 8.dp),
                                onBack = {
                                    // 原对话没动过，直接打开（交接摘要仍留着，回来后照样带上）
                                    onOpen(
                                        ChatRoute(
                                            handoff.sourceChatId, handoff.sourceTitle.ifEmpty { route.title },
                                            handoff.sourceEngineId, route.computerId,
                                        ),
                                    )
                                },
                                onDismiss = { session.dismissHandoff() },
                            )
                        }
                        // 同一时刻只显示一张卡（t3code 做法）：审批优先，其次提问
                        AnimatedContent(
                            targetState = state.dockedCard,
                            contentKey = { card ->
                                when (card) {
                                    is DockedCard.Permission -> "p:" + card.request.requestKey
                                    is DockedCard.Question -> "q:" + card.question.requestKey
                                    null -> ""
                                }
                            },
                            transitionSpec = {
                                (slideInVertically { it / 2 } + fadeIn()) togetherWith (slideOutVertically { it / 2 } + fadeOut())
                            },
                            label = "docked-card",
                        ) { card ->
                            when (card) {
                                is DockedCard.Permission -> PermissionCard(
                                    card.request,
                                    queued = state.pendingPermissions.size - 1 + state.pendingQuestions.size,
                                    readOnly = session.readOnly,
                                    modifier = Modifier.padding(bottom = 8.dp),
                                ) { optionId -> scope.launch { session.respondPermission(card.request.requestKey, optionId) } }
                                is DockedCard.Question -> QuestionCardView(
                                    card.question, readOnly = session.readOnly, modifier = Modifier.padding(bottom = 8.dp),
                                ) { response ->
                                    scope.launch { session.respondQuestion(card.question.requestKey, response) }
                                }
                                null -> Spacer(Modifier.fillMaxWidth())
                            }
                        }
                        if (state.phase.isTerminal && state.items.isNotEmpty()) {
                            ChatEndedBar()
                        } else {
                            ChatComposer(session, draft, { draft = it }, speechBackend = speechBackend)
                        }
                    }
                }
            }
        }
    }

    session.actionError?.let { message ->
        AlertDialog(
            onDismissRequest = { session.clearActionError() },
            title = { Text("操作失败") },
            text = { Text(message) },
            confirmButton = { TextButton(onClick = { session.clearActionError() }) { Text("好") } },
        )
    }
    if (confirmStop) {
        AlertDialog(
            onDismissRequest = { confirmStop = false },
            title = { Text("结束此对话？") },
            text = {
                val message = "将停止 agent 进程；电脑端同一对话也会结束。"
                Text(
                    listOfNotNull(message, extras.stopWarning).joinToString("\n\n"),
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    confirmStop = false
                    scope.launch { session.stop() }
                }) { Text("结束对话", color = CT.danger) }
            },
            dismissButton = { TextButton(onClick = { confirmStop = false }) { Text("取消") } },
        )
    }
}

/** 会话栏：返回 · 引擎身份兼切换入口 · 工具卡全部展开 / 折叠 · 更多（复制会话 ID / 结束对话）。 */
@Composable
private fun ChatTopBar(
    session: AcpChatSession,
    title: String,
    engineId: String,
    status: ChatHeaderStatus,
    narrow: Boolean,
    toolFold: ChatToolFold,
    onBack: (() -> Unit)?,
    onToggleFold: () -> Unit,
    menu: ChatMenuAction?,
    onStop: () -> Unit,
    onSwitched: (com.ccpanes.chat.ChatHandoffResult) -> Unit,
) {
    val context = LocalContext.current
    var moreOpen by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().height(48.dp).padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onBack != null) {
            ChatHeaderIcon(
                Icons.AutoMirrored.Filled.ArrowBack, "返回",
                Modifier.clip(CircleShape).clickable(role = Role.Button, onClick = onBack),
            )
        } else {
            Spacer(Modifier.size(12.dp))
        }
        // 引擎身份兼切换入口：选另一个引擎即自动做上下文交接（桌面 ChatEngineSwitch）
        ChatEngineSwitcher(
            session, title, engineId, session.state.snapshot?.cwd, status,
            Modifier.weight(1f, fill = false), narrow = narrow,
        ) { _, result -> onSwitched(result) }
        Spacer(Modifier.weight(1f))
        ChatHeaderIcon(
            if (toolFold.expanded) Icons.Filled.UnfoldLess else Icons.Filled.UnfoldMore,
            if (toolFold.expanded) "折叠全部工具卡" else "展开全部工具卡",
            Modifier.clip(CircleShape).clickable(role = Role.Button, onClick = onToggleFold),
        )
        Box {
            ChatHeaderIcon(
                Icons.Filled.MoreHoriz, "更多操作",
                Modifier.clip(CircleShape).clickable(role = Role.Button) { moreOpen = true },
            )
            ChatPopover(moreOpen, { moreOpen = false }, width = 208.dp) {
                val sessionId = session.state.snapshot?.acpSessionId
                ChatPopoverRow(title = "复制会话 ID", icon = Icons.Filled.ContentCopy, disabled = sessionId == null) {
                    moreOpen = false
                    sessionId?.let { copyToClipboard(context, it) }
                }
                if (menu != null) {
                    ChatPopoverRow(title = menu.title, icon = menu.icon) {
                        moreOpen = false
                        menu.onClick()
                    }
                }
                ChatPopoverRow(
                    title = "结束对话", icon = Icons.Filled.StopCircle, tint = CT.danger,
                    disabled = session.readOnly || session.state.phase.isTerminal,
                ) {
                    moreOpen = false
                    onStop()
                }
            }
        }
    }
}

@Composable
private fun ChatTranscript(
    session: AcpChatSession,
    engineId: String,
    desktopTabExists: Boolean,
    startLogo: (@Composable () -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val metrics = LocalChatMetrics.current
    val state = session.state
    val items = state.items
    val generating = session.isGenerating
    val groups = remember(items) { ChatRowGroup.build(items) }
    val layout = remember(groups, generating) { ChatTurnLayout(groups, generating) }
    val listState = rememberLazyListState()
    val showsGenerating = generating && layout.showsGenerating
    // 末尾锚点（1dp 占位）的下标
    FollowBottom(listState, bottomIndex = groups.size + if (showsGenerating) 1 else 0, items.lastOrNull(), state.dockedCard, generating)

    if (items.isEmpty()) {
        Box(modifier.fillMaxWidth().padding(horizontal = metrics.gutter.dp), contentAlignment = Alignment.Center) {
            ChatEmptyState(session, engineId, desktopTabExists, startLogo)
        }
        return
    }
    LazyColumn(
        modifier.fillMaxWidth(),
        state = listState,
        contentPadding = PaddingValues(top = metrics.scrollTop.dp, bottom = metrics.scrollBottom.dp),
    ) {
        itemsIndexed(groups, key = { _, group -> group.id }) { index, group ->
            ChatColumnFrame(gutter = metrics.gutter) {
                Column(Modifier.padding(top = if (index == 0) 0.dp else layout.spacing(index, metrics).dp)) {
                    ChatGroupView(group, state.terminals)
                    layout.replyEnding(index)?.let { reply -> ChatTurnMeta(reply, Modifier.padding(top = 6.dp)) }
                }
            }
        }
        if (showsGenerating) {
            item(key = "chat-generating") {
                ChatColumnFrame(gutter = metrics.gutter) {
                    GeneratingIndicator(Modifier.padding(top = if (groups.isEmpty()) 0.dp else metrics.blockGap.dp))
                }
            }
        }
        item(key = "chat-bottom") { Spacer(Modifier.height(1.dp)) }
    }
}

/**
 * 新内容到达时跟到底部；用户自己往上翻了就不打扰，回到底部后恢复跟随。
 */
@Composable
private fun FollowBottom(listState: LazyListState, bottomIndex: Int, lastItem: Any?, dockedCard: Any?, generating: Boolean) {
    var follow by remember { mutableStateOf(true) }
    LaunchedEffect(listState) {
        snapshotFlow { listState.isScrollInProgress }.collect { scrolling ->
            if (!scrolling) follow = !listState.canScrollForward
        }
    }
    LaunchedEffect(lastItem, dockedCard, generating) {
        // 列表还没排版时也可以先记下目标位置（首次进入直接落在底部）；越界的下标会被收到最后一项
        if (follow) listState.scrollToItem(bottomIndex)
    }
}

@Composable
private fun ChatEmptyState(
    session: AcpChatSession,
    engineId: String,
    desktopTabExists: Boolean,
    startLogo: (@Composable () -> Unit)?,
) {
    when (val link = session.link) {
        AcpChatSession.Link.HostUnavailable -> ChatUnavailable(
            Icons.Filled.DesktopAccessDisabled, "电脑端未运行", "打开电脑上的 CC-Panes 后会自动重连",
        )
        is AcpChatSession.Link.Failed -> {
            val copy = ChatUnavailableCopy.resolve(link.message, session.chatNotFound, desktopTabExists)
            ChatUnavailable(
                if (copy.symbol == "chat") Icons.Filled.Forum else Icons.Filled.ErrorOutline, copy.title, copy.message,
                action = if (copy.offersReconnect) ({ session.reconnect() }) else null,
            )
        }
        AcpChatSession.Link.Connecting, AcpChatSession.Link.Reconnecting -> GeneratingIndicator(text = "正在连接对话…")
        else -> ChatStartHero(engineId, session.state.snapshot?.cwd, logo = startLogo)
    }
}

/** 空态说明（iOS `ContentUnavailableView`）：图标 + 标题 + 说明 + 可选「重新连接」。 */
@Composable
fun ChatUnavailable(
    icon: ImageVector,
    title: String,
    message: String,
    modifier: Modifier = Modifier,
    action: (() -> Unit)? = null,
) {
    Column(
        modifier.padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(icon, contentDescription = null, tint = CT.textTertiary, modifier = Modifier.size(44.dp))
        Text(title, fontSize = 20.sp, fontWeight = FontWeight.SemiBold, color = CT.textPrimary, textAlign = TextAlign.Center)
        Text(message, fontSize = 14.sp, lineHeight = 20.sp, color = CT.textSecondary, textAlign = TextAlign.Center)
        if (action != null) {
            Row(
                Modifier
                    .padding(top = 6.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(CT.activeBg)
                    .clickable(role = Role.Button, onClick = action)
                    .padding(horizontal = 14.dp, vertical = 9.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Filled.Refresh, contentDescription = null, tint = CT.accent, modifier = Modifier.size(16.dp))
                Text("重新连接", fontSize = 14.sp, fontWeight = FontWeight.Medium, color = CT.accent)
            }
        }
    }
}
