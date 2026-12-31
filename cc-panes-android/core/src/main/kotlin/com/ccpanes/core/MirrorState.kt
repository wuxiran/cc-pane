package com.ccpanes.core

import java.time.Instant

enum class MirrorGroupKind { Layout, MobileRemote, Orphan }

/** 镜像卡里的 Agent 对话（桌面布局的 agent-chat 标签）。 */
data class MirrorChat(
    val chatId: String,
    val engineId: String? = null,
    val liveness: Liveness,
    /** AcpChatPhase 原文（starting / ready / generating / exited / failed）。 */
    val status: String? = null,
    val pendingPermissions: Int = 0,
) {
    /** 运行状态来源。 */
    enum class Liveness {
        /** 在 `/api/acp/chats` 活列表里。 */
        Live,

        /** 活列表拉到了但没有它：桌面标签还停在选引擎页，或对话进程已回收。 */
        NotRunning,

        /** 活列表没拉到（版本较旧 / 电脑端未运行 / 网络）：状态未知。 */
        Unknown,
    }

    val phase: AcpChatPhase get() = AcpChatPhase.of(status)

    /** 卡片胶囊文案：待审批 > 未运行 / 未知 > 相位。 */
    val capsuleText: String
        get() = when {
            pendingPermissions > 0 -> "$pendingPermissions 待审批"
            liveness == Liveness.NotRunning -> "未运行"
            liveness == Liveness.Unknown -> "对话"
            else -> phase.label
        }
}

/** 一张镜像卡：布局里的一个终端 leaf / agent-chat 标签 / 手机远程会话 / 孤儿会话。 */
data class MirrorCard(
    val sessionId: String,
    val title: String,
    val info: SessionInfo,
    val projectName: String? = null,
    val cliTool: String? = null,
    val paneOrdinal: Int? = null,
    val isActiveLeaf: Boolean = false,
    val orphanReason: String? = null,
    val projectPath: String? = null,
    /** 非 null = Agent 对话卡（sessionId 是 chatId，打开走对话页，不连终端 WS）。 */
    val chat: MirrorChat? = null,
    /** 所属桌面标签（仅布局组的卡有）。 */
    val tab: LayoutTabMeta? = null,
    /** 手机启动的会话记下的工作空间名（「手机远程会话」组）。 */
    val workspaceName: String? = null,
) {
    val isAgentChat: Boolean get() = chat != null
    val id: String get() = sessionId
    val phase: SessionPhase get() = SessionPhase.of(info)

    /** 去掉 CLI 后缀的标题。 */
    val displayTitle: String get() = cleanSessionTitle(title)

    /** 副标题「你：…」（终端和 Agent 对话都放在 `info.lastPrompt`）。 */
    val lastPromptLine: String? get() = LastPrompt.line(info.lastPrompt, displayTitle)
}

data class MirrorGroup(
    val kind: MirrorGroupKind,
    val title: String,
    val cards: List<MirrorCard>,
    val layoutId: String? = null,
    val isCurrentLayout: Boolean = false,
    /** 布局分屏几何（仅布局组）。 */
    val shape: LayoutShape? = null,
    /** 多电脑聚合时所属电脑（空 = 单电脑；参与 id 以免不同电脑的「手机远程会话」组撞 id）。 */
    val computerId: String = "",
    val computerName: String? = null,
) {
    val counts: PhaseCounts get() = PhaseCounts(cards.map { it.phase })

    /** 某 pane 内最紧急的相位（缩略图着色）；pane 内无活会话为 null。 */
    fun phase(ofPane: Int): SessionPhase? = cards.filter { it.paneOrdinal == ofPane }.maxOfOrNull { it.phase }

    val id: String
        get() {
            val base = when (kind) {
                MirrorGroupKind.Layout -> "layout:" + (layoutId ?: title)
                MirrorGroupKind.MobileRemote -> "mobile"
                MirrorGroupKind.Orphan -> "orphan"
            }
            return if (computerId.isEmpty()) base else "$computerId|$base"
        }
}

/** 手机自己 launch 的会话元数据（进「手机远程会话」组）。 */
data class LocalLaunch(
    val sessionId: String,
    val projectPath: String,
    val workspaceName: String? = null,
    val cliTool: String? = null,
    val title: String? = null,
) {
    val displayTitle: String get() = nonEmpty(title) ?: pathBasename(projectPath)
}

data class MirrorState(
    val groups: List<MirrorGroup> = emptyList(),
    /** 桌面前端是否落过快照（false = 电脑未运行/未开前端）。 */
    val snapshotAvailable: Boolean = false,
    /** 快照过旧：数据可能不反映电脑当前状态。 */
    val stale: Boolean = false,
    val savedAt: Instant? = null,
    val workspaceName: String? = null,
    /** 规范化项目路径 → 电脑布局里该项目的活会话数（工作区 tab 标「电脑在跑 N」）。 */
    val desktopProjectCounts: Map<String, Int> = emptyMap(),
    /** 规范化项目路径 → 手机启动的活会话数（工作区 tab 标「手机打开」）。 */
    val mobileProjectCounts: Map<String, Int> = emptyMap(),
    /** 桌面布局条的全部布局（桌面顺序、含没有活会话的布局、不含星标），见 [desktopLayoutInfos]。 */
    val desktopLayouts: List<DesktopLayoutInfo> = emptyList(),
) {
    val isEmpty: Boolean get() = groups.isEmpty()
    val sessionCount: Int get() = groups.sumOf { it.cards.size }

    /** 等待输入的终端会话数（「终端」tab 角标）。Agent 对话的待审批已算在「对话」tab 角标里，这里不重复计。 */
    val waitingCount: Int
        get() = groups.sumOf { group -> group.cards.count { !it.isAgentChat && it.phase == SessionPhase.Waiting } }
}

/**
 * 合成镜像状态（纯函数）。
 * - 布局组：collectSessionCards join /api/sessions 活会话；当前布局提前，其余保持桌面顺序。
 *   agent-chat 卡 join `/api/acp/chats`（按 chatId = 标签 id），**不要求活着**：桌面标签在就出卡，
 *   状态按 [MirrorChat.Liveness] 标注。`chats == null` 表示活列表没拉到（状态未知）。
 * - 手机远程会话组：本机 launch 记录的会话（在 /api/sessions、不在布局）。
 * - 未归入布局（孤儿）：/api/sessions 有、不在布局也不是手机启动；过滤已退出与过旧残留。
 *   `names` 用 launch-history 给孤儿起名（Flutter 版直接显示 sessionId）。
 */
fun buildMirrorState(
    snapshot: LayoutSnapshot?,
    running: List<SessionInfo>,
    localLaunches: Map<String, LocalLaunch>,
    names: Map<String, LaunchRecord> = emptyMap(),
    chats: List<AcpChatSummary>? = null,
    now: Instant,
): MirrorState {
    val runningById = running.asReversed().associateBy { it.sessionId } // 重复 id 取第一条
    val inLayout = mutableSetOf<String>()
    val desktopCounts = mutableMapOf<String, Int>()
    val groups = layoutGroups(snapshot, runningById, chats) { card ->
        inLayout += card.sessionId
        // 「电脑在跑 N」只数终端（对话在「对话」tab 里另有入口）
        if (card.kind == SessionCard.Kind.Terminal && card.projectPath.isNotEmpty()) {
            desktopCounts.merge(normalizeProjectPath(card.projectPath), 1, Int::plus)
        }
    }.toMutableList()

    val mobileCounts = mutableMapOf<String, Int>()
    val mobile = mutableListOf<MirrorCard>()
    val orphans = mutableListOf<MirrorCard>()
    for (info in running) {
        if (info.sessionId in inLayout) continue
        val meta = localLaunches[info.sessionId]
        if (meta != null) {
            if (meta.projectPath.isNotEmpty()) mobileCounts.merge(normalizeProjectPath(meta.projectPath), 1, Int::plus)
            mobile += MirrorCard(
                sessionId = info.sessionId, title = meta.displayTitle, info = info,
                projectName = pathBasename(meta.projectPath), cliTool = meta.cliTool,
                projectPath = meta.projectPath, workspaceName = meta.workspaceName,
            )
        } else if (isLiveOrphan(info, now)) {
            orphans += orphanCard(info, names[info.sessionId])
        }
    }
    if (mobile.isNotEmpty()) groups += MirrorGroup(MirrorGroupKind.MobileRemote, "手机远程会话", mobile)
    if (orphans.isNotEmpty()) groups += MirrorGroup(MirrorGroupKind.Orphan, "未归入布局", orphans)

    val saved = snapshot?.savedAtDate
    return MirrorState(
        groups = groups,
        snapshotAvailable = snapshot != null,
        stale = saved != null && now.toEpochMilli() - saved.toEpochMilli() > MirrorConfig.snapshotStale.inWholeMilliseconds,
        savedAt = saved,
        workspaceName = snapshot?.workspaceName,
        desktopProjectCounts = desktopCounts,
        mobileProjectCounts = mobileCounts,
        desktopLayouts = desktopLayoutInfos(snapshot),
    )
}

/** 按布局分组（保持 collectSessionCards 顺序，当前布局提前）；快照有但已不在活会话的卡跳过。 */
private fun layoutGroups(
    snapshot: LayoutSnapshot?,
    runningById: Map<String, SessionInfo>,
    chats: List<AcpChatSummary>?,
    onCard: (SessionCard) -> Unit,
): List<MirrorGroup> {
    snapshot ?: return emptyList()
    val rootPanes = snapshot.layouts.asReversed().associate { it.id to it.rootPane }
    val chatById = chats.orEmpty().asReversed().associateBy { it.chatId }
    val groups = LinkedHashMap<String, MirrorGroup>()
    for (card in collectSessionCards(snapshot)) {
        val mirror = when (card.kind) {
            SessionCard.Kind.Terminal -> {
                val info = runningById[card.sessionId] ?: continue
                MirrorCard(
                    sessionId = card.sessionId, title = card.title, info = info,
                    projectName = card.projectName, cliTool = card.cliTool,
                    paneOrdinal = card.paneOrdinal, isActiveLeaf = card.isActiveLeaf,
                    projectPath = card.projectPath, tab = card.tab,
                )
            }
            SessionCard.Kind.AgentChat -> agentChatCard(card, chatById[card.sessionId], listed = chats != null)
        }
        onCard(card)
        val existing = groups[card.layoutId]
        groups[card.layoutId] = existing?.copy(cards = existing.cards + mirror) ?: MirrorGroup(
            kind = MirrorGroupKind.Layout, title = card.layoutName, cards = listOf(mirror),
            layoutId = card.layoutId, isCurrentLayout = card.isCurrentLayout,
            shape = layoutShape(rootPanes[card.layoutId]),
        )
    }
    // 稳定排序：当前布局在前，其余保持插入顺序
    return groups.values.sortedByDescending { it.isCurrentLayout }
}

/** agent-chat 标签 → 镜像卡：活对话取服务端的引擎 / 标题 / 状态；不在活列表的保留桌面标签信息。 */
private fun agentChatCard(card: SessionCard, summary: AcpChatSummary?, listed: Boolean): MirrorCard {
    val chat = MirrorChat(
        chatId = card.sessionId,
        engineId = nonEmpty(summary?.engineId) ?: card.cliTool,
        liveness = when {
            summary != null -> MirrorChat.Liveness.Live
            listed -> MirrorChat.Liveness.NotRunning
            else -> MirrorChat.Liveness.Unknown
        },
        status = summary?.status,
        pendingPermissions = summary?.pendingPermissions ?: 0,
    )
    // 桌面标签标题是用户可见名；仍是默认「Agent Chat」时用服务端的会话标题
    val title = if (card.title == "Agent Chat") nonEmpty(summary?.title) ?: card.title else card.title
    val cwd = nonEmpty(card.projectPath) ?: summary?.cwd
    return MirrorCard(
        sessionId = card.sessionId, title = title,
        info = chatSessionInfo(chat, summary?.updatedAt).copy(lastPrompt = summary?.lastPrompt),
        projectName = cwd?.let(::pathBasename), cliTool = chat.engineId,
        paneOrdinal = card.paneOrdinal, isActiveLeaf = card.isActiveLeaf,
        projectPath = cwd, chat = chat, tab = card.tab,
    )
}

/**
 * 把对话状态折算成终端口径的 SessionInfo（卡片相位 / 排序 / 计数共用一套）：
 * 待审批 → 等待输入；生成中 / 启动中 → 运行；就绪 → 空闲；结束 / 失败 / 未运行 → 已退出；未知 → 空闲。
 */
fun chatSessionInfo(chat: MirrorChat, updatedAt: Long?): SessionInfo {
    val status = when (chat.liveness) {
        MirrorChat.Liveness.NotRunning -> "exited"
        MirrorChat.Liveness.Unknown -> "idle"
        MirrorChat.Liveness.Live ->
            if (chat.pendingPermissions > 0) {
                "waitingInput"
            } else {
                when (chat.phase) {
                    AcpChatPhase.Generating, AcpChatPhase.Starting -> "active"
                    AcpChatPhase.Exited, AcpChatPhase.Failed -> "exited"
                    AcpChatPhase.Ready, is AcpChatPhase.Other -> "idle"
                }
            }
    }
    return SessionInfo(
        sessionId = chat.chatId, status = status, lastOutputAt = updatedAt, updatedAt = updatedAt,
        runtimeKind = "acp",
    )
}

private fun isLiveOrphan(info: SessionInfo, now: Instant): Boolean {
    if (info.exited) return false
    val ageMillis = now.toEpochMilli() - (info.updatedAt ?: 0)
    return ageMillis <= MirrorConfig.orphanStale.inWholeMilliseconds
}

private fun orphanCard(info: SessionInfo, record: LaunchRecord?): MirrorCard {
    val project = record?.projectPath?.let(::pathBasename) ?: record?.projectName
    return MirrorCard(
        sessionId = info.sessionId,
        title = nonEmpty(project) ?: info.sessionId.take(8),
        info = info,
        cliTool = record?.cliTool,
        orphanReason = "未在电脑布局中",
        projectPath = record?.projectPath,
    )
}
