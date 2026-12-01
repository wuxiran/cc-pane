package com.ccpanes.contacts

import com.ccpanes.chat.AcpService
import com.ccpanes.chat.MockAcpService
import com.ccpanes.core.AddressBook
import com.ccpanes.core.Computer
import java.time.Instant
import java.util.concurrent.ConcurrentHashMap
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.delay

/**
 * 通讯录离线样例（iOS 的 `-mockContacts YES`）：三台电脑（本机在线 / Tailscale 在线 / 离线）+ 各状态 Bot，
 * 覆盖待审批、工作中、在线、未启动、四种远程策略。对话落到进程内 [MockAcpService]。
 *
 * @param acp Bot 对话落到哪个 mock（默认进程级 [MockAcpService.shared]；`lazy`，不开对话就不创建）。
 */
class MockContactsService(acp: () -> MockAcpService = { MockAcpService.shared }) : ContactsService {
    private val acp by lazy(acp)
    private val policies = ConcurrentHashMap<String, Pair<RemotePolicy, List<String>>>()

    override val canEditPolicy: Boolean get() = true

    override fun nodes(computers: List<Computer>, currentId: String?): List<ContactNode> = listOf(
        ContactNode(id = macId, name = "我的 MacBook Pro", isCurrent = true, addresses = listOf("http://192.168.1.20:18080")),
        ContactNode(id = winId, name = "公司台式机", isCurrent = false, addresses = listOf("http://100.88.12.4:18080")),
        ContactNode(
            id = nasId, name = "家里 Mac mini", isCurrent = false, addresses = listOf("http://192.168.1.40:18080"),
            lastSeen = Instant.now().minusSeconds(3 * 86_400),
        ),
    )

    override suspend fun beginRefresh() {}

    override suspend fun directory(node: ContactNode): NodeDirectory {
        delay(if (node.id == winId) 450.milliseconds else 150.milliseconds)
        return when (node.id) {
            macId -> NodeDirectory(NodeStatus.Online, apply(macBots), AddressBook.Kind.Lan)
            winId -> NodeDirectory(NodeStatus.Online, apply(winBots), AddressBook.Kind.Tailscale)
            else -> NodeDirectory(NodeStatus.Offline)
        }
    }

    override suspend fun chatService(contact: BotContact, node: ContactNode): AcpService? {
        if (node.id == nasId) return null
        val mock = acp
        return BotChatService(mock, botChatId = contact.chatId, dormantPoll = 1.seconds) { text, promptId ->
            mock.ensureBotChat(
                chatId = contact.chatId, botId = contact.botId, engineId = contact.engineId,
                cwd = contact.cwd ?: "~/.cc-panes/bots/${contact.botId}/home", title = contact.name,
            )
            mock.prompt(contact.chatId, text, promptId)
        }
    }

    override suspend fun update(change: BotRemoteChange, contact: BotContact, node: ContactNode): BotContact? {
        delay(300.milliseconds)
        if (change.policy == RemotePolicy.Full && !change.confirmFull) {
            throw ContactsHTTPError.Status(400, code = "BOT_FULL_CONFIRM_REQUIRED")
        }
        val bot = contact.copy(
            remotePolicy = change.policy ?: contact.remotePolicy,
            remoteAllowKinds = change.allowKinds ?: contact.remoteAllowKinds,
        )
        policies[contact.id] = bot.remotePolicy to bot.remoteAllowKinds
        return bot
    }

    private fun apply(bots: List<BotContact>): List<BotContact> = bots.map { bot ->
        policies[bot.id]?.let { (policy, kinds) -> bot.copy(remotePolicy = policy, remoteAllowKinds = kinds) } ?: bot
    }

    companion object {
        val shared: MockContactsService by lazy { MockContactsService() }

        const val macId = "mock-mac"
        const val winId = "mock-win"
        const val nasId = "mock-nas"

        // `bot-reviewer` 与 MockAcpService 里已有的 Bot 对话同 id：点开能看到一段剧本。
        val macBots: List<BotContact> = listOf(
            BotContact(
                nodeId = macId, botId = "reviewer", name = "代码评审", avatar = "🧐", color = "#7c3aed", engineId = "claude",
                personaSummary = "严格的 Rust / Swift 评审，只提有证据的问题", status = "ready", remotePolicy = RemotePolicy.AskOrigin,
                cwd = "/Users/dev/workspace/cc-pane", chatId = "bot-reviewer", pendingPermissions = 1, lastSeq = 42,
            ),
            BotContact(
                nodeId = macId, botId = "daily", name = "日报助手", avatar = "📰", color = "#0ea5e9", engineId = "codex",
                personaSummary = "每天汇总 git log 与待办，生成中文日报", status = "generating", remotePolicy = RemotePolicy.Allowlist,
                remoteAllowKinds = listOf("read", "search"), cwd = null, chatId = "bot-daily", lastSeq = 18,
            ),
            BotContact(
                nodeId = macId, botId = "ops", name = "运维值班", avatar = "🛠️", color = "#ef4444", engineId = "gemini",
                personaSummary = "盯 CI 与发版流水线，失败时自动排查", status = "ready", remotePolicy = RemotePolicy.Full,
                cwd = "/Users/dev/workspace/infra", chatId = "bot-ops",
            ),
        )

        val winBots: List<BotContact> = listOf(
            BotContact(
                nodeId = winId, botId = "builder", name = "构建守护", avatar = "", color = "#16a34a", engineId = "codex",
                personaSummary = "Windows 下跑 cargo build 与 MSI 打包", status = "idle", remotePolicy = RemotePolicy.Deny,
                cwd = "D:\\work\\cc-pane", chatId = "bot-builder",
            ),
            BotContact(
                nodeId = winId, botId = "writer", name = "文档写手", avatar = "✍️", color = null, engineId = "claude",
                personaSummary = "把设计讨论整理成 docs/ 下的正式文档", status = "ready", remotePolicy = RemotePolicy.AskOrigin,
                cwd = "D:\\work\\cc-book-workspace", chatId = "bot-writer", lastSeq = 7,
            ),
        )
    }
}
