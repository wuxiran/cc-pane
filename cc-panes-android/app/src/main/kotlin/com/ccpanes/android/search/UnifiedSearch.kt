package com.ccpanes.android.search

import com.ccpanes.android.HomeDestination
import com.ccpanes.android.mirror.destination
import com.ccpanes.chat.AcpHistoryEntry
import com.ccpanes.chat.ChatRoute
import com.ccpanes.contacts.BotContact
import com.ccpanes.contacts.ContactSection
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.MirrorGroup
import com.ccpanes.core.SessionPhase
import com.ccpanes.core.Workspace
import com.ccpanes.core.WorkspaceProject
import com.ccpanes.local.LocalChatListItem
import com.ccpanes.local.LocalEnvironment

/**
 * 统一搜索（搜索 tab）的纯数据层：对话（活会话 + 历史）/ Bot（全部电脑）/ 项目 / 终端会话四类，
 * 分组返回；空查询给「需要你处理」建议。界面只读这里的结果，跳转目标也由这里给出。
 */
object UnifiedSearch {
    /** 结果所在电脑。 */
    data class Tag(val id: String, val name: String)

    /** 一台电脑上的可搜内容（外壳从该电脑的各列表模型里取）。 */
    data class Computer(
        val tag: Tag,
        /** 活对话（`ChatListModel.chats`）。 */
        val chats: List<AcpChatSummary> = emptyList(),
        /** 可续接的历史（`ChatListModel.visibleHistory`）。 */
        val history: List<AcpHistoryEntry> = emptyList(),
        /** 工作空间与项目（`WorkspacesModel.workspaces`）。 */
        val workspaces: List<Workspace> = emptyList(),
        /** 镜像布局与会话卡（`MirrorModel.state.groups`）。 */
        val mirror: List<MirrorGroup> = emptyList(),
    )

    data class Corpus(
        /** 在线的电脑。 */
        val computers: List<Computer> = emptyList(),
        /** 通讯录本来就按电脑分组（node = 电脑）：`ContactsModel.sections("")`。 */
        val contacts: List<ContactSection> = emptyList(),
        /** 本机手机上的对话（docs/112 §6）。 */
        val local: List<LocalChatListItem> = emptyList(),
    )

    val localTag = Tag(LocalChatListItem.computerId, LocalChatListItem.computerName)

    enum class Kind(val rawValue: String, val title: String) {
        Attention("attention", "需要你处理"),
        Chats("chats", "对话"),
        Bots("bots", "Bot"),
        Projects("projects", "项目"),
        Terminals("terminals", "终端会话"),
    }

    sealed interface Hit {
        data class Chat(val chat: AcpChatSummary, override val tag: Tag) : Hit
        data class Local(val item: LocalChatListItem) : Hit {
            override val tag: Tag get() = localTag
        }

        data class History(val entry: AcpHistoryEntry, override val tag: Tag) : Hit
        data class Bot(val bot: BotContact, override val tag: Tag, val online: Boolean) : Hit
        data class Project(val workspace: Workspace, val project: WorkspaceProject, override val tag: Tag) : Hit
        data class Terminal(val card: MirrorCard, val group: String, override val tag: Tag) : Hit

        val tag: Tag

        val id: String
            get() {
                val key = when (this) {
                    is Chat -> "chat:" + chat.chatId
                    is Local -> "local:" + item.id
                    is History -> "history:" + entry.acpSessionId
                    is Bot -> "bot:" + bot.id
                    is Project -> "project:" + workspace.id + "/" + project.id
                    is Terminal -> "terminal:" + card.sessionId
                }
                return tag.id + "|" + key
            }

        /** 点按后的去处（切 tab + 打开条目）。 */
        val destination: HomeDestination
            get() = when (this) {
                is Chat -> HomeDestination.Chat(ChatRoute(chat.chatId, chat.displayTitle, chat.engineId, tag.id))
                is Local -> HomeDestination.Chat(
                    ChatRoute(item.id, item.title, LocalEnvironment.engineId, LocalChatListItem.computerId),
                )
                is History -> HomeDestination.Resume(entry, computerId = tag.id)
                is Bot -> HomeDestination.Contact(bot.id, detail = !online)
                is Project -> HomeDestination.Project(computerId = tag.id, workspaceId = workspace.id, projectId = project.id)
                is Terminal -> card.destination(computerId = tag.id)
            }
    }

    data class Section(
        val kind: Kind,
        val hits: List<Hit>,
        /** 截断前的命中总数（> hits.size 时界面提示「共 N 条」）。 */
        val total: Int,
    ) {
        val id: String get() = kind.rawValue
    }

    /** 查询：按空白切词，每个词都要命中某个字段；主字段完全相等 < 前缀 < 包含 < 次要字段包含。 */
    fun results(query: String, corpus: Corpus, limit: Int = 20): List<Section> {
        val tokens = tokenize(query)
        if (tokens.isEmpty()) return suggestions(corpus)

        val chatHits = mutableListOf<Pair<Int, Hit>>()
        val projectHits = mutableListOf<Pair<Int, Hit>>()
        val terminalHits = mutableListOf<Pair<Int, Hit>>()
        for (computer in corpus.computers) {
            val tag = computer.tag
            for (chat in computer.chats) {
                score(tokens, chat.displayTitle, listOf(chat.cwd, chat.engineId, chat.lastPrompt, tag.name))
                    ?.let { chatHits += it to Hit.Chat(chat, tag) }
            }
            val live = computer.chats.mapNotNull { it.acpSessionId }.toSet()
            for (entry in computer.history) {
                if (entry.acpSessionId in live) continue
                // 历史排在同分的活会话之后
                score(tokens, entry.title, listOf(entry.cwd, entry.engineId, tag.name))
                    ?.let { chatHits += (it + 1) to Hit.History(entry, tag) }
            }
            for (ws in computer.workspaces) {
                for (project in ws.projects) {
                    score(tokens, project.displayName, listOf(project.path, ws.displayName, tag.name))
                        ?.let { projectHits += it to Hit.Project(ws, project, tag) }
                }
            }
            // 桌面布局里的 Agent 对话已在活列表（对话分组）里的，不再在终端分组重复出一条
            val liveChatIds = computer.chats.map { it.chatId }.toSet()
            for (group in computer.mirror) {
                for (card in group.cards) {
                    if (card.isAgentChat && card.sessionId in liveChatIds) continue
                    score(
                        tokens, card.displayTitle,
                        listOf(card.projectName, card.cliTool, card.projectPath, card.info.lastPrompt, group.title, tag.name),
                    )?.let { terminalHits += it to Hit.Terminal(card, group.title, tag) }
                }
            }
        }

        for (item in corpus.local) {
            score(
                tokens, item.title,
                listOf(item.preview, item.providerName, item.modelId, "本机", LocalChatListItem.computerName),
            )?.let { chatHits += it to Hit.Local(item) }
        }

        val botHits = mutableListOf<Pair<Int, Hit>>()
        for (section in corpus.contacts) {
            val tag = Tag(section.node.id, section.node.name)
            for (bot in section.directory.bots) {
                score(tokens, bot.name, listOf(bot.personaSummary, bot.engineId, bot.cwd, section.node.name))
                    ?.let { botHits += it to Hit.Bot(bot, tag, online = section.directory.status.isOnline) }
            }
        }

        return listOf(Kind.Chats to chatHits, Kind.Bots to botHits, Kind.Projects to projectHits, Kind.Terminals to terminalHits)
            .mapNotNull { (kind, scored) ->
                if (scored.isEmpty()) return@mapNotNull null
                // sortedBy 稳定：同分保持原顺序
                val ranked = scored.sortedBy { it.first }.map { it.second }
                Section(kind, ranked.take(limit), ranked.size)
            }
    }

    /** 空查询：各电脑待审批的对话（含 Bot 对话）、等待输入的终端。 */
    fun suggestions(corpus: Corpus): List<Section> {
        val hits = mutableListOf<Hit>()
        for (computer in corpus.computers) {
            computer.chats.filter { (it.pendingPermissions ?: 0) > 0 }.forEach { hits += Hit.Chat(it, computer.tag) }
        }
        // 通讯录里有、但对应电脑的对话列表没拉到（mock / 版本差异）的 Bot 待审批
        val covered = corpus.computers.filter { it.chats.isNotEmpty() }.map { it.tag.id }.toSet()
        for (section in corpus.contacts) {
            if (!section.directory.status.isOnline || section.node.id in covered) continue
            for (bot in section.directory.bots) {
                if (bot.pendingPermissions > 0) hits += Hit.Bot(bot, Tag(section.node.id, section.node.name), online = true)
            }
        }
        for (computer in corpus.computers) {
            for (group in computer.mirror) {
                // Agent 对话的待审批上面已按对话列出
                for (card in group.cards) {
                    if (card.phase == SessionPhase.Waiting && !card.isAgentChat) {
                        hits += Hit.Terminal(card, group.title, computer.tag)
                    }
                }
            }
        }
        return if (hits.isEmpty()) emptyList() else listOf(Section(Kind.Attention, hits, hits.size))
    }

    fun tokenize(query: String): List<String> {
        val tokens = mutableListOf<String>()
        val current = StringBuilder()
        for (ch in query.lowercase()) {
            if (ch.isWhitespace()) {
                if (current.isNotEmpty()) {
                    tokens += current.toString()
                    current.clear()
                }
            } else {
                current.append(ch)
            }
        }
        if (current.isNotEmpty()) tokens += current.toString()
        return tokens
    }

    /** null = 不命中；越小越靠前。 */
    fun score(tokens: List<String>, primary: String, secondary: List<String?>): Int? {
        val main = primary.lowercase()
        val others = secondary.mapNotNull { it?.lowercase() }
        var total = 0
        for (token in tokens) {
            total += when {
                main == token -> 0
                main.startsWith(token) -> 1
                main.contains(token) -> 2
                others.any { it.contains(token) } -> 4
                else -> return null
            }
        }
        return total
    }
}
