package com.ccpanes.android.home

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AddComment
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import androidx.navigation3.runtime.NavEntry
import androidx.navigation3.ui.NavDisplay
import com.ccpanes.android.AppContainer
import com.ccpanes.android.AppSession
import com.ccpanes.android.ComputerLink
import com.ccpanes.android.ComputerSheetPage
import com.ccpanes.android.HomeDestination
import com.ccpanes.android.HomeTab
import com.ccpanes.android.Screen
import com.ccpanes.android.tabschedules.chatScheduleExtras
import com.ccpanes.android.tabschedules.terminalScheduleAction
import com.ccpanes.android.TerminalRoute
import com.ccpanes.android.automations.AutomationsComputer
import com.ccpanes.android.automations.AutomationsPhoneView
import com.ccpanes.android.mirror.MirrorRoute
import com.ccpanes.android.mirror.MirrorTabState
import com.ccpanes.android.settings.ComputerDetailView
import com.ccpanes.android.settings.ComputersSheet
import com.ccpanes.android.settings.SettingsView
import com.ccpanes.android.transfer.TransfersView
import com.ccpanes.android.tabs.ChatScreenHost
import com.ccpanes.android.tabs.ChatTabView
import com.ccpanes.android.tabs.ContactsTab
import com.ccpanes.android.tabs.MirrorTab
import com.ccpanes.android.tabs.NewChatSheet
import com.ccpanes.android.tabs.SearchTab
import com.ccpanes.android.tabs.isLocal
import com.ccpanes.android.ui.PageTopBar
import com.ccpanes.android.workspace.WorkspaceTabState
import com.ccpanes.android.workspace.WorkspaceTabView
import com.ccpanes.chat.AcpHistoryEntry
import com.ccpanes.chat.ChatRoute
import com.ccpanes.contacts.ContactDestination
import com.ccpanes.contacts.ContactRoute
import com.ccpanes.core.design.DK
import com.ccpanes.local.ui.LocalChatScreen
import com.ccpanes.local.ui.LocalProvidersView
import com.ccpanes.terminal.TerminalKeyBarMode
import com.ccpanes.terminal.TerminalScreen
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/** 首页里跨 tab 切换 / 进出子页都要保留的界面状态（放在会话上，随进程存活）。 */
class HomeUiState(showLayoutPicker: Boolean) {
    val mirror = MirrorTabState(showPicker = showLayoutPicker)
    val workspace = WorkspaceTabState()
    var showNewChat by mutableStateOf(false)
    var resumeError by mutableStateOf<String?>(null)
}

/**
 * 已连接后的整个界面：根导航栈（首页 tab 外壳 + 推入的终端 / 对话 / Bot / 设置等全屏页）、
 * hub 的常驻刷新循环（App 在前台时运行，回前台立即全量刷新）、跨 tab 跳转、调试启动参数。
 */
@Composable
fun HomeScene(container: AppContainer, session: AppSession, modifier: Modifier = Modifier) {
    val hub = session.hub
    val router = session.router
    val backStack = session.backStack
    val args = session.args
    val ui = session.ui
    val statusModel = remember(session) {
        HomeStatusModel(hub, router, session.local, session.scope, simulateOffline = args.bool("simulateOffline"))
    }

    // 同一页不在栈里出现两次（Bot 对话 ⇄ 详情互相跳转时回到已有的那一页；Navigation 3 的页面状态也按 key 存）
    fun push(screen: Screen) {
        val index = backStack.indexOf(screen)
        if (index < 0) {
            backStack.add(screen)
        } else {
            while (backStack.lastIndex > index) backStack.removeAt(backStack.lastIndex)
        }
    }

    fun pop() {
        if (backStack.size > 1) backStack.removeAt(backStack.lastIndex)
    }

    fun popToHome() {
        while (backStack.size > 1) backStack.removeAt(backStack.lastIndex)
    }

    fun openChat(route: ChatRoute) = push(if (route.isLocal()) Screen.LocalChat(route.chatId) else Screen.Chat(route))

    fun resume(entry: AcpHistoryEntry, computerId: String) {
        session.scope.launch {
            val chats = hub.link(computerId)?.chats ?: return@launch
            try {
                val route = chats.create(engineId = entry.engineId, cwd = entry.cwd, resume = entry.acpSessionId)
                push(Screen.Chat(ChatRoute(route.chatId, entry.title, entry.engineId, computerId)))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                ui.resumeError = e.message ?: e.toString()
            }
        }
    }

    // 常驻循环只在 App 前台时跑；回前台先立即全量刷新（重连离线电脑）。
    LaunchedEffect(hub) {
        var first = true
        ProcessLifecycleOwner.get().lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            if (!first) hub.refreshAll()
            first = false
            hub.run()
        }
    }
    LaunchedEffect(router.tab) { hub.setVisible(router.tab) }

    // 跨 tab 跳转（统一搜索、状态条「去处理」）：先回到首页，再按目标打开。项目留给「工作区」tab 自己取走。
    val pending = router.pending
    LaunchedEffect(pending) {
        when (pending) {
            null -> Unit
            is HomeDestination.Project -> popToHome()
            HomeDestination.ChatList -> {
                router.take(HomeTab.Chat)
                popToHome()
            }
            is HomeDestination.Chat -> {
                router.take(HomeTab.Chat)
                popToHome()
                openChat(pending.route)
            }
            is HomeDestination.Resume -> {
                router.take(HomeTab.Chat)
                popToHome()
                resume(pending.entry, pending.computerId)
            }
            is HomeDestination.Contact -> {
                router.take(HomeTab.Contacts)
                popToHome()
                push(Screen.Contact(if (pending.detail) ContactRoute.Detail(pending.id) else ContactRoute.Chat(pending.id)))
            }
            is HomeDestination.Terminal -> {
                router.take(HomeTab.Terminal)
                popToHome()
                push(Screen.Terminal(pending.route))
            }
        }
    }

    // `initialTab settings|localModels|automations`：打开电脑面板并进入对应子页（返回后面板还在，同 iOS 的面板内导航）。
    LaunchedEffect(router.sheet) {
        val page = router.sheet ?: return@LaunchedEffect
        if (page == ComputerSheetPage.Computers) return@LaunchedEffect
        router.sheet = ComputerSheetPage.Computers
        push(
            when (page) {
                ComputerSheetPage.Settings -> Screen.Settings
                ComputerSheetPage.Automations -> Screen.Automations
                // `localImportCode <6位>`：直接进导入页并带上导出码
                else -> Screen.LocalModels(startImport = session.takeArg("localImportCode") != null)
            },
        )
    }

    DebugLaunch(session, ::push)

    // 「收到文件」通知点按 / 调试 `--ez openTransfers true`：打开传输页
    LaunchedEffect(container.openTransfersRequested) {
        if (session.takeArg("openTransfers") == "true") container.openTransfersRequested = true
        if (!container.openTransfersRequested) return@LaunchedEffect
        container.openTransfersRequested = false
        popToHome()
        push(Screen.Transfers)
    }

    NavDisplay(
        backStack = backStack,
        modifier = modifier.fillMaxSize(),
        onBack = { pop() },
        entryProvider = { key ->
            NavEntry(key) { screen ->
                when (screen) {
                    Screen.Home -> HomeEntry(container, session, statusModel, ::push, ::openChat, ::resume)
                    is Screen.Terminal -> TerminalEntry(container, session, screen.route, ::pop)
                    is Screen.Chat -> ChatEntry(session, screen.route, ::push, ::pop)
                    is Screen.LocalChat -> {
                        // 调试 `localAutoSend <text>`：进入后发一条（只对第一次打开的本机对话生效）
                        val autoSend = remember { session.takeArg("localAutoSend") }
                        LocalChatScreen(
                            chatId = screen.chatId, env = session.local, onBack = ::pop, onDeleted = ::pop, autoSend = autoSend,
                        )
                    }
                    is Screen.Contact -> ContactEntry(session, screen.route, ::push, ::pop)
                    is Screen.Computer -> ComputerDetailView(session.model, hub, screen.computerId, onBack = ::pop)
                    Screen.Settings -> SettingsView(
                        appearance = container.appearance, prefs = container.prefs, version = appVersion(),
                        onOpenLocalModels = { push(Screen.LocalModels()) }, onBack = ::pop,
                    )
                    Screen.Transfers -> TransfersView(container.transfers, hub, onBack = ::pop)
                    Screen.Automations -> AutomationsPhoneView(
                        computers = hub.links.filter { it.status.isOnline }.map { link ->
                            AutomationsComputer(link.id, hub.name(link.id), link.api, link.workspaces?.workspaces.orEmpty())
                        },
                        onBack = ::pop,
                    )
                    is Screen.LocalModels -> LocalProvidersView(
                        env = session.local, targets = hub.importTargets(), onBack = ::pop,
                        startImport = screen.startImport, importCode = args.string("localImportCode").orEmpty(),
                    )
                }
            }
        },
    )

    ui.resumeError?.let { message ->
        AlertDialog(
            onDismissRequest = { ui.resumeError = null },
            title = { Text("续接失败") },
            text = { Text(message) },
            confirmButton = { TextButton(onClick = { ui.resumeError = null }) { Text("好") } },
        )
    }
}

@Composable
private fun appVersion(): String {
    val context = LocalContext.current
    return remember {
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull() ?: "-"
    }
}

/** 首页 tab 外壳 + 电脑面板 + 新建对话。 */
@Composable
private fun HomeEntry(
    container: AppContainer,
    session: AppSession,
    statusModel: HomeStatusModel,
    push: (Screen) -> Unit,
    openChat: (ChatRoute) -> Unit,
    resume: (AcpHistoryEntry, String) -> Unit,
) {
    val hub = session.hub
    val router = session.router
    val ui = session.ui
    val context = statusModel.context
    val avatar: @Composable () -> Unit = {
        ComputerAvatarButton(context.status.level, onClick = { router.sheet = ComputerSheetPage.Computers })
    }

    HomeView(hub, router, context) { tab ->
        when (tab) {
            HomeTab.Chat -> ChatTabView(
                hub, session.local, onOpen = openChat, onResume = resume,
                actions = {
                    IconButton(onClick = { ui.showNewChat = true }) { Icon(Icons.Filled.AddComment, contentDescription = "新建对话") }
                    avatar()
                },
            )
            HomeTab.Contacts -> ContactsTab(
                hub,
                onOpenChat = { push(Screen.Contact(ContactRoute.Chat(it.id))) },
                onOpenDetail = { push(Screen.Contact(ContactRoute.Detail(it.id))) },
                actions = { avatar() },
            )
            HomeTab.Terminal -> MirrorTab(
                hub, ui.mirror, container.prefs, session.args,
                onOpen = { route ->
                    when (route) {
                        is MirrorRoute.Terminal -> push(Screen.Terminal(route.route))
                        is MirrorRoute.Chat -> openChat(route.route)
                    }
                },
                actions = { avatar() },
            )
            HomeTab.Workspace -> WorkspaceTabView(
                hub, router, ui.workspace, container.prefs,
                onOpenTerminal = { push(Screen.Terminal(it)) },
                launchSheetProject = session.args.string("launchSheet"),
                workspaceOpen = session.args.string("workspaceOpen"),
                actions = { avatar() },
            )
            HomeTab.Search -> SearchTab(hub, session.local, session.args, onOpen = router::open, actions = { avatar() })
        }
    }

    if (router.sheet == ComputerSheetPage.Computers) {
        val count = session.local.providers.providers.size
        ComputersSheet(
            model = session.model,
            hub = hub,
            localSummary = if (count == 0) "未设置" else "$count 个供应商",
            onDismiss = { router.sheet = null },
            onOpenComputer = { push(Screen.Computer(it)) },
            onOpenLocalModels = { push(Screen.LocalModels()) },
            onOpenAutomations = { push(Screen.Automations) },
            onOpenSettings = { push(Screen.Settings) },
            onOpenTransfers = { push(Screen.Transfers) },
            transfersBadge = container.transfers.engine.unseen,
        )
    }

    if (ui.showNewChat) {
        NewChatSheet(
            hub = hub, local = session.local, prefs = container.prefs,
            onCreated = { route ->
                ui.showNewChat = false
                openChat(route)
            },
            onDismiss = { ui.showNewChat = false },
            onManageLocal = {
                ui.showNewChat = false
                push(Screen.LocalModels())
            },
        )
    }
}

/** 路由没带电脑（调试 `openSession`）时：按会话在各电脑的镜像里找，找不到用第一台在线的。 */
private fun AppSession.linkFor(route: TerminalRoute): ComputerLink? {
    if (route.computerId.isNotEmpty()) return hub.link(route.computerId)
    return hub.links.firstOrNull { link ->
        link.mirror?.state?.groups?.any { group -> group.cards.any { it.sessionId == route.sessionId } } == true
    } ?: hub.links.firstOrNull { it.status.isOnline }
}

@Composable
private fun TerminalEntry(container: AppContainer, session: AppSession, route: TerminalRoute, pop: () -> Unit) {
    // 进页时绑定一台电脑的客户端：之后列表刷新不重建终端会话
    val link = remember(route) { session.linkFor(route) } ?: session.linkFor(route)
    val api = link?.api
    if (link == null || api == null) {
        WaitingPage(route.title, pop)
    } else {
        TerminalScreen(
            sessionId = route.sessionId, title = route.title, api = api, canWrite = link.canWrite,
            onClose = pop, keyBarMode = TerminalKeyBarMode.current(container.prefs),
            extraMenu = terminalScheduleAction(link, route.sessionId, route.title),
        )
    }
}

/** 路由没带电脑（调试 `openChat`）时：按 chatId 在各电脑里找。 */
private fun AppSession.linkFor(route: ChatRoute): ComputerLink? {
    if (route.computerId.isNotEmpty()) return hub.link(route.computerId)
    return hub.links.firstOrNull { link -> link.chats?.chats?.any { it.chatId == route.chatId } == true }
        ?: hub.links.firstOrNull { it.status.isOnline && !it.chatsUnsupported }
}

@Composable
private fun ChatEntry(session: AppSession, route: ChatRoute, push: (Screen) -> Unit, pop: () -> Unit) {
    val link = session.linkFor(route)
    val chats = link?.chats
    if (link == null || chats == null) {
        WaitingPage(route.title, pop)
    } else {
        ChatScreenHost(
            route = route, service = chats.service, canWrite = link.canWrite,
            desktopTabExists = link.hasDesktopChatTab(route.chatId), onBack = pop,
            // 换引擎后的新对话在同一台电脑上
            onOpen = { next -> push(Screen.Chat(if (next.computerId.isEmpty()) next.copy(computerId = link.id) else next)) },
            extras = chatScheduleExtras(link, route),
        )
    }
}

@Composable
private fun ContactEntry(session: AppSession, route: ContactRoute, push: (Screen) -> Unit, pop: () -> Unit) {
    val hub = session.hub
    // 从 Bot 对话返回：刷新一轮后把它记为已读（含刚才自己这轮产生的事件）
    DisposableEffect(route) {
        onDispose {
            if (route is ContactRoute.Chat) {
                session.scope.launch { hub.contacts.markChatsSeen(listOf(route.contactId)) { hub.refreshAll() } }
            }
        }
    }
    ContactDestination(
        route = route,
        model = hub.contacts,
        onOpenChat = { push(Screen.Contact(ContactRoute.Chat(it.id))) },
        onOpenDetail = { push(Screen.Contact(ContactRoute.Detail(it.id))) },
        onBack = pop,
    ) { chatRoute, service ->
        // Bot 所在电脑只读时对话也只读；电脑不在 hub 里（mock 通讯录）按可写
        val link = hub.contacts.contact(route.contactId)?.let { hub.link(it.nodeId) }
        ChatScreenHost(
            route = chatRoute, service = service, canWrite = link?.canWrite ?: true, desktopTabExists = false, onBack = pop,
            extras = chatScheduleExtras(link, chatRoute),
        )
    }
}

@Composable
private fun WaitingPage(title: String, onBack: () -> Unit) {
    Scaffold(containerColor = DK.canvas, topBar = { PageTopBar(title, onBack) }) { padding ->
        Box(Modifier.fillMaxSize().padding(padding), Alignment.Center) { CircularProgressIndicator() }
    }
}

/**
 * 一次性的调试启动参数：`openSession` / `openChat` / `openLocalChat` / `openContact` / `contactDetail` /
 * `openNewChat`。每个参数每个会话只生效一次。
 */
@Composable
private fun DebugLaunch(session: AppSession, push: (Screen) -> Unit) {
    val hub = session.hub
    val args = session.args
    LaunchedEffect(session) {
        // `openSession <sessionId>`：连接后直接进入该会话终端（按会话所在电脑自动匹配）
        session.takeArg("openSession")?.let { sessionId ->
            launch {
                snapshotFlow { hub.links.any { it.status.isOnline && it.mirror?.loaded == true } }.first { it }
                push(Screen.Terminal(TerminalRoute(sessionId = sessionId, title = "会话")))
            }
        }
        // `openChat <chatId>`：对话列表到达后进入该对话（补上真实标题 / 引擎 / 电脑）
        session.takeArg("openChat")?.let { chatId ->
            launch {
                val route = snapshotFlow {
                    val loaded = hub.links.filter { it.chats?.loaded == true }
                    loaded.firstNotNullOfOrNull { link ->
                        link.chats?.chats?.firstOrNull { it.chatId == chatId }?.let { link.chats?.route(it) }
                    } ?: loaded.firstOrNull()?.let { ChatRoute(chatId, "调试对话", "claude", it.id) }
                }.filterNotNull().first()
                push(Screen.Chat(route))
            }
        }
        // `openLocalChat <chatId|new|latest>`：直接进入本机对话（new = 用第一个可用模型新建）
        session.takeArg("openLocalChat")?.let { id ->
            val env = session.local
            val chat = when (id) {
                "new" -> env.defaultSelection()?.let { env.chats.create(providerId = it.provider.id, modelId = it.model) }
                "latest" -> env.chats.chats.firstOrNull()
                else -> env.chats.chat(id)
            }
            chat?.let { push(Screen.LocalChat(it.id)) }
        }
        // `openContact <电脑id/botId>` / `contactDetail <电脑id/botId>`
        session.takeArg("openContact")?.let { push(Screen.Contact(ContactRoute.Chat(it))) }
        session.takeArg("contactDetail")?.let { push(Screen.Contact(ContactRoute.Detail(it))) }
        if (args.bool("openNewChat") && session.takeArg("openNewChat") != null) session.ui.showNewChat = true
    }
}
