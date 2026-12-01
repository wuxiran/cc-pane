package com.ccpanes.contacts

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.AccountCircle
import androidx.compose.material.icons.filled.PersonOff
import androidx.compose.material.icons.filled.WifiOff
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.chat.AcpService
import com.ccpanes.chat.ChatRoute
import com.ccpanes.chat.ui.ChatScreen
import com.ccpanes.core.design.DK

/**
 * Bot 对话：先拿到连向 Bot 所在电脑的 [AcpService]（其他电脑要探测地址），再复用 `:chat` 的 [ChatScreen]。
 * 连接中 / 连不上时自己画整页（标题栏 + 状态）；连上后整页交给 [chat]。
 *
 * @param canWrite 沿用该电脑连接的读写权限（被拒时对话页自行切只读）。
 * @param onShowDetail 「Bot 详情」入口。连接中 / 连不上时在标题栏右侧；连上后 [ChatScreen] 的会话栏
 *   目前没有放自定义按钮的位置，默认的 [chat] 不显示它——要显示请传自己的 [chat]。
 * @param onOpen 对话页要打开另一个对话时（见 [ChatScreen]）。
 * @param chat 对话页；默认就是 [ChatScreen]（`chatId = bot-{id}`）。
 */
@Composable
fun BotChatContainer(
    contact: BotContact,
    model: ContactsModel,
    canWrite: Boolean,
    onShowDetail: () -> Unit,
    modifier: Modifier = Modifier,
    onBack: (() -> Unit)? = null,
    onOpen: (ChatRoute) -> Unit = {},
    chat: @Composable (route: ChatRoute, service: AcpService) -> Unit = { route, service ->
        ChatScreen(route, service, canWrite, onBack = onBack, onOpen = onOpen)
    },
) {
    var service by remember(contact.id) { mutableStateOf<AcpService?>(null) }
    var failed by remember(contact.id) { mutableStateOf(false) }
    LaunchedEffect(contact.id) {
        if (service != null) return@LaunchedEffect
        service = model.chatService(contact)
        failed = service == null
    }
    val connected = service
    if (connected != null) {
        Box(modifier.fillMaxSize()) { chat(botChatRoute(contact), connected) }
        return
    }
    val nodeName = model.node(contact.nodeId)?.name
    ContactPage(contact.name, modifier, onBack = onBack, onShowDetail = onShowDetail) {
        if (failed) {
            ContactsUnavailable(Icons.Filled.WifiOff, "连不上这台电脑", description = "「${nodeName.orEmpty()}」当前不可达，稍后再试")
        } else {
            Column(
                Modifier.fillMaxSize(),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
            ) {
                CircularProgressIndicator()
                Text("正在连接 ${nodeName ?: "电脑"}…", fontSize = 15.sp, color = DK.colors.secondary)
            }
        }
    }
}

/** Bot 对话在 `:chat` 里的路由：那台电脑上 `chatId = bot-{id}` 的 ACP chat（同 iOS，不带 computerId）。 */
fun botChatRoute(contact: BotContact): ChatRoute =
    ChatRoute(chatId = contact.chatId, title = contact.name, engineId = contact.engineId)

/**
 * [ContactRoute] → 页面（对应 iOS `ContactsTabView.destination`）：对话或详情；目录还没拉到时转圈，
 * 拉完仍找不到则提示 Bot 不存在。
 *
 * @param canWrite 该 Bot 所在电脑的连接是否可写（iOS：`hub.link(nodeId)?.canWrite ?? true`）。
 * @param onOpenChat 详情页点「发消息」。
 * @param onOpenDetail 对话页点「Bot 详情」。
 * @param onOpen / chat 见 [BotChatContainer]；`chat == null` 用默认的 [ChatScreen]。
 */
@Composable
fun ContactDestination(
    route: ContactRoute,
    model: ContactsModel,
    onOpenChat: (BotContact) -> Unit,
    onOpenDetail: (BotContact) -> Unit,
    modifier: Modifier = Modifier,
    canWrite: (BotContact) -> Boolean = { true },
    onBack: (() -> Unit)? = null,
    onOpen: (ChatRoute) -> Unit = {},
    chat: (@Composable (route: ChatRoute, service: AcpService) -> Unit)? = null,
) {
    val contact = model.contact(route.contactId)
    when {
        contact == null -> ContactPage("Bot", modifier, onBack = onBack) {
            if (model.loaded) {
                ContactsUnavailable(Icons.Filled.PersonOff, "找不到这个 Bot", description = "它可能已被删除，或所在电脑已离线")
            } else {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            }
        }
        route is ContactRoute.Chat && chat != null ->
            BotChatContainer(contact, model, canWrite(contact), { onOpenDetail(contact) }, modifier, onBack, onOpen, chat)
        route is ContactRoute.Chat ->
            BotChatContainer(contact, model, canWrite(contact), { onOpenDetail(contact) }, modifier, onBack, onOpen)
        else -> BotDetailView(contact.id, model, onMessage = { onOpenChat(contact) }, modifier = modifier, onBack = onBack)
    }
}

/** 带标题栏的整页外壳（返回 + 标题 + 可选的「Bot 详情」）。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ContactPage(
    title: String,
    modifier: Modifier = Modifier,
    onBack: (() -> Unit)? = null,
    onShowDetail: (() -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        topBar = {
            CenterAlignedTopAppBar(
                title = { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontSize = 17.sp, fontWeight = FontWeight.SemiBold) },
                navigationIcon = {
                    if (onBack != null) {
                        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回") }
                    }
                },
                actions = {
                    if (onShowDetail != null) {
                        IconButton(onClick = onShowDetail) { Icon(Icons.Filled.AccountCircle, contentDescription = "Bot 详情") }
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = DK.canvas, scrolledContainerColor = DK.canvas),
            )
        },
    ) { padding -> Box(Modifier.fillMaxSize().padding(padding)) { content() } }
}
