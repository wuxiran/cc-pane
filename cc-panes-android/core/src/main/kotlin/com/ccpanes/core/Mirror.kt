package com.ccpanes.core

import kotlin.time.Duration
import kotlin.time.Duration.Companion.minutes
import kotlin.time.Duration.Companion.seconds

/**
 * 桌面端 0.12.11 起按布局空间保存快照，单布局下固定为这个 profileId
 * （web/hooks/useSessionLayoutPersistence.ts::currentLayoutProfileId）。
 */
const val scopedLayoutProfileId = "layout-scope.workspace.default"

/** 0.12.11 之前桌面端写的 profileId；升级后不再更新，只留作旧版桌面兼容。 */
const val legacyLayoutProfileId = "default"

object MirrorConfig {
    /** savedAt 距今超过此值 → 「数据陈旧」（桌面每 60s 兜底保存 + 变更 800ms 保存）。 */
    val snapshotStale: Duration = 90.seconds

    /** 无布局归属且 updatedAt 超此值的会话视为残留，隐藏。 */
    val orphanStale: Duration = 5.minutes
    val pollInterval: Duration = 5.seconds
}

/**
 * 在新旧两份快照结果里选当前生效的一份：两份都有取 savedAt 较新者；
 * 只有一份成功就用它；都失败返回新 id 的错误。只读旧 id 会拿到升级前停更的陈旧快照。
 */
fun pickCurrentSnapshot(
    scoped: Result<LayoutSnapshot?>,
    legacy: Result<LayoutSnapshot?>,
): Result<LayoutSnapshot?> {
    // 失败与「成功但无快照」都得到 null
    val a = scoped.getOrNull()
    val b = legacy.getOrNull()
    if (a == null) {
        // 新 id 无值：旧 id 也失败则返回新 id 的结果（错误或空），否则用旧 id
        return if (legacy.isFailure) scoped else Result.success(b)
    }
    if (b == null) return Result.success(a)
    val aTime = a.savedAtDate
    val bTime = b.savedAtDate
    if (aTime == null || bTime == null) return Result.success(if (aTime == null) b else a)
    return Result.success(if (bTime > aTime) b else a)
}

/** 规范化项目路径，用于跨来源相等比较：去 `\\?\` / `//?/` 前缀 → 反斜杠转正斜杠 → 小写 → 去尾斜杠。 */
fun normalizeProjectPath(path: String): String {
    var s = path.trim()
    if (s.startsWith("""\\?\""")) s = s.drop(4)
    s = s.replace('\\', '/')
    if (s.startsWith("//?/")) s = s.drop(4)
    s = s.lowercase()
    while (s.length > 1 && s.endsWith("/")) s = s.dropLast(1)
    return s
}

/** 从布局树提取的一张会话卡：一个终端 leaf = 一张卡；一个 agent-chat 标签 = 一张卡。 */
data class SessionCard(
    /** terminal = PTY sessionId；agentChat = chatId（= 桌面标签 id）。 */
    val sessionId: String,
    val title: String,
    val projectPath: String,
    val cliTool: String? = null,
    val layoutId: String,
    val layoutName: String,
    val isCurrentLayout: Boolean,
    /** pane 在所属布局里的序号（1-based），卡片显示 "Pane N"。 */
    val paneOrdinal: Int,
    /** 该 leaf 是否是 tab 当前聚焦的终端分屏（agent-chat：是否是 pane 的当前标签）。 */
    val isActiveLeaf: Boolean,
    val kind: Kind = Kind.Terminal,
    /** 所属桌面标签（侧栏按标签合行、置顶、归属工作空间用）。 */
    val tab: LayoutTabMeta? = null,
) {
    enum class Kind { Terminal, AgentChat }

    val projectName: String get() = pathBasename(projectPath)
}

/** 卡片所属桌面标签的元信息（一个终端标签可有多个分屏 leaf = 多张卡）。 */
data class LayoutTabMeta(
    val tabId: String,
    val pinned: Boolean = false,
    val titleRenamed: Boolean = false,
    val workspaceName: String? = null,
    /** 该 leaf 的 CLI 会话 id（leaf 级优先，其次 tab 级；"new" 视为无）。 */
    val resumeId: String? = null,
    /** 分屏标签里这张卡所在那一格的 id；标签没分屏时为 null。 */
    val splitPaneId: String? = null,
) {
    constructor(tab: LayoutTab, leafResumeId: String? = null, splitPaneId: String? = null) : this(
        tabId = tab.id,
        pinned = tab.pinned,
        titleRenamed = tab.titleRenamed,
        workspaceName = nonEmpty(tab.workspaceName),
        resumeId = listOfNotNull(leafResumeId, tab.resumeId).firstOrNull { it.isNotEmpty() && it != "new" },
        splitPaneId = splitPaneId,
    )
}

/** 递归收集 rootPane 下所有 Panel（左→右/上→下顺序）。 */
fun collectPanels(node: PaneNode?): List<PaneNode.Panel> = when (node) {
    is PaneNode.Panel -> listOf(node)
    is PaneNode.Split -> node.children.flatMap(::collectPanels)
    null -> emptyList()
}

fun collectTerminalLeaves(node: TerminalNode?): List<TerminalLeaf> = when (node) {
    is TerminalLeaf -> listOf(node)
    is TerminalNode.Split -> node.children.flatMap(::collectTerminalLeaves)
    null -> emptyList()
}

/**
 * 把布局树拍平成会话卡：terminal tab 有 terminalRootPane 取各 leaf，否则回落 tab 顶层 sessionId；
 * agent-chat tab 一张卡（id = 标签 id = chatId，引擎先放标签上的预选，活对话的引擎由 buildMirrorState 覆盖）。
 * 全局按 id 去重（星标布局是镜像，会重复出现）。
 */
fun collectSessionCards(snapshot: LayoutSnapshot): List<SessionCard> {
    val cards = mutableListOf<SessionCard>()
    val seen = mutableSetOf<String>()
    for (layout in snapshot.layouts) {
        val isCurrent = layout.id == snapshot.currentLayoutId
        collectPanels(layout.rootPane).forEachIndexed { index, panel ->
            for (tab in panel.tabs) {
                if (tab.isAgentChat) {
                    val chatId = nonEmpty(tab.id) ?: continue
                    if (!seen.add(chatId)) continue
                    cards += SessionCard(
                        sessionId = chatId,
                        title = nonEmpty(tab.title)
                            ?: if (tab.projectPath.isEmpty()) "Agent Chat" else pathBasename(tab.projectPath),
                        projectPath = tab.projectPath,
                        cliTool = nonEmpty(tab.agentEngineId),
                        layoutId = layout.id,
                        layoutName = layout.name,
                        isCurrentLayout = isCurrent,
                        paneOrdinal = index + 1,
                        isActiveLeaf = tab.id == panel.activeTabId,
                        kind = SessionCard.Kind.AgentChat,
                        tab = LayoutTabMeta(tab),
                    )
                    continue
                }
                if (!tab.isTerminal) continue
                for (session in terminalSessions(tab, panel.activeTabId)) {
                    if (!seen.add(session.sessionId)) continue
                    cards += SessionCard(
                        sessionId = session.sessionId,
                        title = tab.title.ifEmpty { pathBasename(tab.projectPath) },
                        projectPath = tab.projectPath,
                        cliTool = session.cliTool,
                        layoutId = layout.id,
                        layoutName = layout.name,
                        isCurrentLayout = isCurrent,
                        paneOrdinal = index + 1,
                        isActiveLeaf = session.active,
                        tab = LayoutTabMeta(tab, leafResumeId = session.resumeId, splitPaneId = session.splitPaneId),
                    )
                }
            }
        }
    }
    return cards
}

private class TabSession(
    val sessionId: String,
    val cliTool: String?,
    val active: Boolean,
    val resumeId: String?,
    val splitPaneId: String? = null,
)

/** 一个 terminal tab 里的 (sessionId, cliTool, 是否聚焦, leaf 级 resumeId)。 */
private fun terminalSessions(tab: LayoutTab, panelActiveTabId: String?): List<TabSession> {
    val leaves = collectTerminalLeaves(tab.terminalRootPane)
    if (leaves.isNotEmpty()) {
        return leaves.mapNotNull { leaf ->
            // 单 leaf 的 tab「聚焦」恒为真，不标「当前」（Flutter 版会每张卡都标）
            leaf.effectiveSessionId?.let {
                TabSession(
                    it, leaf.cliTool ?: tab.cliTool, leaves.size > 1 && leaf.id == tab.activeTerminalPaneId, leaf.resumeId,
                    splitPaneId = nonEmpty(leaf.id).takeIf { leaves.size > 1 },
                )
            }
        }
    }
    // 无 terminalRootPane 的旧/最小快照：回落 tab 顶层
    val sid = nonEmpty(tab.sessionId) ?: nonEmpty(tab.savedSessionId) ?: return emptyList()
    return listOf(TabSession(sid, tab.cliTool, tab.id == panelActiveTabId, null))
}
