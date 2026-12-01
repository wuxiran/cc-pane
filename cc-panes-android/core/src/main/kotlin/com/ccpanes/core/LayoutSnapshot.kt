package com.ccpanes.core

import java.time.Instant
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

/**
 * GET /api/layout-snapshot/{profileId} —— 电脑前端 usePanesStore 的布局树镜像。
 * 结构对齐 web/types：payload.layouts[] → rootPane(Panel|Split) → tabs[] → terminalRootPane(leaf|split)。
 * 解析口径照搬 iOS / Flutter 版：所有字段可缺失，未知/坏元素跳过不炸。
 */
@Serializable(with = LayoutSnapshotSerializer::class)
data class LayoutSnapshot(
    val currentLayoutId: String? = null,
    val layouts: List<LayoutEntry> = emptyList(),
    /** ISO8601 字符串，桌面前端最后一次落库时间（用于陈旧判断与新旧 profileId 择新）。 */
    val savedAt: String? = null,
    val workspaceName: String? = null,
    val source: String? = null,
) {
    val savedAtDate: Instant? get() = savedAt?.let(::parseISO8601)

    companion object {
        /** 宽松解析；顶层不是对象才抛错。 */
        fun parse(element: JsonElement): LayoutSnapshot {
            val o = element as? JsonObject ?: throw SerializationException("LayoutSnapshot 应为对象")
            val payload = o.obj("payload")
            return LayoutSnapshot(
                currentLayoutId = payload?.str("currentLayoutId"),
                layouts = payload?.array("layouts")?.lossy { LayoutEntry.parse(it) } ?: emptyList(),
                savedAt = o.str("savedAt"),
                workspaceName = o.str("workspaceName"),
                source = o.str("source"),
            )
        }

        fun parse(json: String): LayoutSnapshot = parse(CoreJson.parseToJsonElement(json))
    }
}

internal object LayoutSnapshotSerializer :
    JsonParsingSerializer<LayoutSnapshot>("com.ccpanes.core.LayoutSnapshot", { LayoutSnapshot.parse(it) })

data class LayoutEntry(
    val id: String,
    val name: String,
    val kind: String? = null,
    val activePaneId: String? = null,
    val rootPane: PaneNode? = null,
    /** 布局手动绑定的工作空间名（web `LayoutEntry.workspaceName`，布局条按它成组）；缺省按首个终端标签推导。 */
    val workspaceName: String? = null,
) {
    companion object {
        internal fun parse(element: JsonElement): LayoutEntry? {
            val o = element as? JsonObject ?: return null
            return LayoutEntry(
                id = o.str("id").orEmpty(),
                name = o.str("name").orEmpty(),
                kind = o.str("kind"),
                activePaneId = o.str("activePaneId"),
                rootPane = o["rootPane"]?.let { PaneNode.parse(it) },
                workspaceName = o.str("workspaceName"),
            )
        }
    }
}

/**
 * 分屏树节点：Panel（含标签页）| Split（递归子面板）。判别字段 type，缺省当 Panel。
 * Split 的 `horizontal` = 左右分割（web `direction: "horizontal"`），`sizes` 为各子面板占比（缺省等分）。
 */
sealed interface PaneNode {
    data class Panel(
        val id: String,
        val activeTabId: String? = null,
        val tabs: List<LayoutTab> = emptyList(),
    ) : PaneNode

    data class Split(
        val children: List<PaneNode>,
        val horizontal: Boolean = true,
        val sizes: List<Double> = emptyList(),
    ) : PaneNode

    companion object {
        fun parse(element: JsonElement): PaneNode? {
            val o = element as? JsonObject ?: return null
            if (o.str("type") == "split") {
                return Split(
                    children = o.array("children")?.lossy(::parse) ?: emptyList(),
                    horizontal = o.str("direction") != "vertical",
                    sizes = o.doubles("sizes") ?: emptyList(),
                )
            }
            return Panel(
                id = o.str("id").orEmpty(),
                activeTabId = o.str("activeTabId"),
                tabs = o.array("tabs")?.lossy { LayoutTab.parse(it) } ?: emptyList(),
            )
        }
    }
}

data class LayoutTab(
    val id: String,
    val title: String,
    val contentType: String = "terminal",
    val projectPath: String,
    val sessionId: String? = null,
    val savedSessionId: String? = null,
    val cliTool: String? = null,
    val terminalRootPane: TerminalNode? = null,
    val activeTerminalPaneId: String? = null,
    /**
     * agent-chat 标签的引擎**预选**（web `Tab.agentEngineId`）：只在新建标签时有值，
     * 真正在跑的引擎以 `/api/acp/chats` 的 engineId 为准。
     */
    val agentEngineId: String? = null,
    /** 固定（置顶）的标签：桌面侧栏排在最前。 */
    val pinned: Boolean = false,
    /** 用户手动重命名过：行名直接用 title。 */
    val titleRenamed: Boolean = false,
    /** 标签记录的工作空间名（侧栏归属的精确依据）。 */
    val workspaceName: String? = null,
    /** CLI 会话 id（tab 级；"new" 表示尚未发号）。 */
    val resumeId: String? = null,
) {
    /**
     * 终端标签。contentType 缺失（解码回落 ""）时按终端字段兜底：带 terminalRootPane / 会话 id 的才算，
     * 免得字段演进期的旧快照把终端整页丢掉；空壳标签仍然不算。
     */
    val isTerminal: Boolean
        get() {
            if (contentType == "terminal") return true
            if (contentType.isNotEmpty()) return false
            return terminalRootPane != null || nonEmpty(sessionId) != null || nonEmpty(savedSessionId) != null
        }

    /**
     * ACP Agent Chat 标签：chatId = 标签 id（web `AgentChatTabContent` 以 `tab.id` 作 chatId）。
     * 必须显式 `agent-chat`，contentType 缺失不猜。
     */
    val isAgentChat: Boolean get() = contentType == "agent-chat"

    companion object {
        internal fun parse(element: JsonElement): LayoutTab? {
            val o = element as? JsonObject ?: return null
            return LayoutTab(
                id = o.str("id").orEmpty(),
                title = o.str("title").orEmpty(),
                contentType = o.str("contentType").orEmpty(),
                projectPath = o.str("projectPath").orEmpty(),
                sessionId = o.str("sessionId"),
                savedSessionId = o.str("savedSessionId"),
                cliTool = o.str("cliTool"),
                terminalRootPane = o["terminalRootPane"]?.let { TerminalNode.parse(it) },
                activeTerminalPaneId = o.str("activeTerminalPaneId"),
                agentEngineId = o.str("agentEngineId"),
                pinned = o.bool("pinned") ?: false,
                titleRenamed = o.bool("titleRenamed") ?: false,
                workspaceName = o.str("workspaceName"),
                resumeId = o.str("resumeId"),
            )
        }
    }
}

/** tab 内终端分屏：leaf（[TerminalLeaf]，持有 sessionId）| split（递归）。缺省当 leaf。 */
sealed interface TerminalNode {
    data class Split(val children: List<TerminalNode>) : TerminalNode

    companion object {
        fun parse(element: JsonElement): TerminalNode? {
            val o = element as? JsonObject ?: return null
            if (o.str("type") == "split") {
                return Split(o.array("children")?.lossy(::parse) ?: emptyList())
            }
            return TerminalLeaf(
                id = o.str("id").orEmpty(),
                sessionId = o.str("sessionId"),
                savedSessionId = o.str("savedSessionId"),
                cliTool = o.str("cliTool"),
                resumeId = o.str("resumeId"),
            )
        }
    }
}

data class TerminalLeaf(
    val id: String,
    val sessionId: String? = null,
    /** 「恢复中但尚未 attach」的会话（桌面没切到该布局时常见），背后是真实存在的 PTY。 */
    val savedSessionId: String? = null,
    val cliTool: String? = null,
    /** leaf 级 CLI 会话 id（分屏各自的 resume id）。 */
    val resumeId: String? = null,
) : TerminalNode {
    /** 实际会话 id：已 attach 的 sessionId 优先，其次 savedSessionId。 */
    val effectiveSessionId: String? get() = nonEmpty(sessionId) ?: nonEmpty(savedSessionId)
}
