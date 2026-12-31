package com.ccpanes.core

import kotlinx.serialization.Serializable

// 「对话」（ACP）里被镜像 / 设计组件用到的最小模型。iOS 里它们在 Chat/Core/AcpModels.swift；
// Android 的依赖方向是 chat → core，所以放在这里，`:chat` 直接复用、不要重复定义。

/** GET /api/acp/engines 元素（Rust AcpEngineInfo）。 */
@Serializable
data class AcpEngineInfo(
    val id: String,
    val label: String,
    val available: Boolean,
    val requirement: String,
)

/** GET /api/acp/chats 元素：活会话摘要。字段尽量可缺失（后端并行开发中）。 */
@Serializable
data class AcpChatSummary(
    val chatId: String,
    val engineId: String,
    val cwd: String? = null,
    val title: String? = null,
    val acpSessionId: String? = null,
    /** 契约写作 `status`；按桌面 phase 口径（starting/ready/generating/exited/failed）理解。 */
    val status: String? = null,
    val lastSeq: Int? = null,
    /** desktop / mobile / bot（§3.3）。 */
    val origin: String? = null,
    val updatedAt: Long? = null,
    /** 待审批数（tab 与行尾角标）。 */
    val pendingPermissions: Int? = null,
    /** Bot 对话（`chatId = bot-{id}`）对应的 Bot id。 */
    val botId: String? = null,
    /** 用户最后发的一句话（旧版电脑端没有）。 */
    val lastPrompt: String? = null,
) {
    val id: String get() = chatId
    val isMobile: Boolean get() = origin == "mobile"
    val isBot: Boolean get() = origin == "bot" || botId != null || chatId.startsWith("bot-")
    val displayTitle: String get() = nonEmpty(title) ?: cwd?.let(::pathBasename) ?: chatId

    /** 副标题「你：…」。 */
    val lastPromptLine: String? get() = LastPrompt.line(lastPrompt, displayTitle)
}

/** 会话进程相位（Rust AcpChatPhase）。未知值保留原文。 */
sealed interface AcpChatPhase {
    data object Starting : AcpChatPhase
    data object Ready : AcpChatPhase
    data object Generating : AcpChatPhase
    data object Exited : AcpChatPhase
    data object Failed : AcpChatPhase
    data class Other(val raw: String) : AcpChatPhase

    val label: String
        get() = when (this) {
            Starting -> "启动中"
            Ready -> "就绪"
            Generating -> "生成中"
            Exited -> "已结束"
            Failed -> "失败"
            is Other -> raw.ifEmpty { "未知" }
        }

    val isTerminal: Boolean get() = this == Exited || this == Failed

    companion object {
        fun of(raw: String?): AcpChatPhase = when (raw) {
            "starting" -> Starting
            "ready" -> Ready
            "generating" -> Generating
            "exited" -> Exited
            "failed" -> Failed
            else -> Other(raw.orEmpty())
        }
    }
}

/** 引擎 id → 显示名（内置几家；自定义引擎用服务端给的 label，再否则原样）。图标见 `design.CLIGlyph`。 */
object AcpEngineStyle {
    fun label(id: String, engines: List<AcpEngineInfo> = emptyList()): String {
        engines.firstOrNull { it.id == id }?.let { return it.label }
        return when (id) {
            "claude" -> "Claude"
            "codex" -> "Codex"
            "gemini" -> "Gemini"
            "grok" -> "Grok"
            "qwen" -> "Qwen"
            "opencode" -> "OpenCode"
            "copilot" -> "Copilot"
            "cursor-agent" -> "Cursor"
            "kimi" -> "Kimi"
            else -> id
        }
    }
}
