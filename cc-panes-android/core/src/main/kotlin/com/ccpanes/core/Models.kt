package com.ccpanes.core

import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.descriptors.buildClassSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.JsonDecoder
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject

/** GET /api/auth/status */
@Serializable
data class AuthStatus(
    val authRequired: Boolean,
    val authenticated: Boolean,
    val username: String? = null,
    val readOnly: Boolean,
    val remoteAuthenticatedWrite: Boolean? = null,
) {
    /** 远程只读模式下，只有开了「允许已登录的远程会话写入」才可操作终端。 */
    val canWrite: Boolean get() = !readOnly || (remoteAuthenticatedWrite ?: false)
}

/**
 * GET /api/sessions 元素（cc-panes-core SessionStatusInfo）。
 * `pid` / `exitCode` 用 Long：Windows 退出码（如 0xC000013A）超出 Int32。
 */
@Serializable
data class SessionInfo(
    val sessionId: String,
    val status: String,
    val lastOutputAt: Long? = null,
    val updatedAt: Long? = null,
    val pid: Long? = null,
    val exitCode: Long? = null,
    val currentToolName: String? = null,
    val currentToolSummary: String? = null,
    val runtimeKind: String? = null,
    /** 用户最后发给它的一句话（旧版电脑端没有）。 */
    val lastPrompt: String? = null,
) {
    val id: String get() = sessionId
    val exited: Boolean get() = exitCode != null || status == "exited"
}

/** GET /api/launch-history 元素：会话起名 + 启动 sheet 的「最近启动（可恢复）」。 */
@Serializable
data class LaunchRecord(
    val id: Long? = null,
    val projectName: String? = null,
    val projectPath: String? = null,
    val ptySessionId: String? = null,
    val cliTool: String? = null,
    val workspaceName: String? = null,
    val launchedAt: String? = null,
    val resumeSessionId: String? = null,
    val lastPrompt: String? = null,
) {
    val canResume: Boolean get() = !resumeSessionId.isNullOrEmpty()
}

/** GET /api/workspaces 元素。`id` 缺失时取 `name`；`projects` 缺失为空；桌面扩展字段类型不符按缺失处理。 */
@Serializable(with = WorkspaceSerializer::class)
data class Workspace(
    val id: String,
    val name: String,
    val alias: String? = null,
    val path: String? = null,
    val hidden: Boolean? = null,
    val pinned: Boolean? = null,
    val archivedAt: String? = null,
    val projects: List<WorkspaceProject> = emptyList(),
    // 以下字段供侧栏按桌面端口径排序 / 分组 / 加徽章（后端 Workspace 原样下发，全部可缺失）
    val group: String? = null,
    /** 颜色预设：red / amber / green / blue / purple / pink / cyan / gray。 */
    val color: String? = null,
    val sortOrder: Int? = null,
    val createdAt: String? = null,
    val isDefault: Boolean = false,
    val isAgentChat: Boolean = false,
    val providerId: String? = null,
    /** local / wsl / ssh（缺省 local）。 */
    val defaultEnvironment: String? = null,
) {
    val displayName: String get() = nonEmpty(alias) ?: name
    val isPinned: Boolean get() = pinned ?: false
    val isHidden: Boolean get() = hidden ?: false

    /** 去掉首尾空白后的工作空间路径；空串视为无。 */
    val trimmedPath: String? get() = nonEmpty(path?.trim())

    /** 落点选择器里的名字：Agent Chat 常驻工作空间显示「Agent Chat」（桌面 workspaceDisplayLabel）。 */
    val launchLabel: String get() = if (isAgentChat) nonEmpty(alias) ?: "Agent Chat" else displayName
}

internal object WorkspaceSerializer : JsonParsingSerializer<Workspace>("com.ccpanes.core.Workspace", { element ->
    val o = element as? JsonObject ?: throw SerializationException("Workspace 应为对象")
    val name = o.str("name") ?: throw SerializationException("Workspace 缺少 name")
    val projects = o["projects"]?.takeIf { it !is JsonNull }
        ?.let { CoreJson.decodeFromJsonElement(ListSerializer(WorkspaceProject.serializer()), it) }
    Workspace(
        id = o.str("id") ?: name,
        name = name,
        alias = o.str("alias"),
        path = o.str("path"),
        hidden = o.bool("hidden"),
        pinned = o.bool("pinned"),
        archivedAt = o.str("archivedAt"),
        projects = projects ?: emptyList(),
        group = o.str("group"),
        color = o.str("color"),
        sortOrder = o.int("sortOrder"),
        createdAt = o.str("createdAt"),
        isDefault = o.bool("isDefault") ?: false,
        isAgentChat = o.bool("isAgentChat") ?: false,
        providerId = o.str("providerId"),
        defaultEnvironment = o.str("defaultEnvironment"),
    )
})

@Serializable
data class WorkspaceProject(
    val id: String,
    val path: String,
    val alias: String? = null,
    /** WSL 项目的发行版内路径（桌面 WSL 徽章判据之一）。 */
    val wslRemotePath: String? = null,
    /** SSH 项目（只关心有无，内容不解析）。 */
    val ssh: Presence? = null,
) {
    val displayName: String get() = nonEmpty(alias) ?: pathBasename(path)
}

/** 「字段存在」标记：接受任意非 null 的 JSON 值。 */
@Serializable(with = PresenceSerializer::class)
data object Presence

internal object PresenceSerializer : KSerializer<Presence> {
    override val descriptor: SerialDescriptor = buildClassSerialDescriptor("com.ccpanes.core.Presence")

    override fun deserialize(decoder: Decoder): Presence {
        (decoder as? JsonDecoder)?.decodeJsonElement()
        return Presence
    }

    override fun serialize(encoder: Encoder, value: Presence): Unit =
        throw SerializationException("Presence 只支持解码")
}

/** 项目显示名：路径最后一段（兼容 Windows 反斜杠）。 */
fun pathBasename(path: String): String =
    path.split('/', '\\').lastOrNull { it.isNotEmpty() } ?: path

@Serializable
data class TerminalGeometry(val cols: Int, val rows: Int)

/** delta 窗口内的 PTY resize：`offset` 为 delta 字符串的 UTF-16 下标，重放到此处前换网格。 */
@Serializable
data class TerminalDeltaResize(val offset: Int, val cols: Int, val rows: Int)

@Serializable
data class TerminalCheckpoint(val snapshotAnsi: String, val cols: Int, val rows: Int)

/** GET /api/sessions/{id}/recovery-snapshot：照片（直写）+ delta（raw 字节）+ 末尾序号。 */
@Serializable
data class RecoverySnapshot(
    val checkpoint: TerminalCheckpoint? = null,
    val delta: String,
    val endSeq: Long,
    val deltaGeometry: TerminalGeometry? = null,
    val deltaResizes: List<TerminalDeltaResize>? = null,
) {
    /** 照片拍摄时的网格（照片必须按它写入）。 */
    val photoGeometry: TerminalGeometry? get() = checkpoint?.let { TerminalGeometry(it.cols, it.rows) }

    /** delta 起点网格：优先 delta 起点尺寸，其次照片尺寸。 */
    val geometry: TerminalGeometry? get() = deltaGeometry ?: photoGeometry
}

/** 旧版 GET /api/sessions/{id}/snapshot（无序号），recovery 不可用时兜底。 */
@Serializable
data class ReplaySnapshot(val data: String)

/** 新建会话可选的 CLI；[None] 为纯终端。图标见 `design.CLIGlyph`。 */
enum class CliTool(val rawValue: String, val label: String) {
    Claude("claude", "Claude Code"),
    Codex("codex", "Codex"),
    None("none", "终端"),
    ;

    val id: String get() = rawValue

    companion object {
        fun of(rawValue: String?): CliTool? = entries.firstOrNull { it.rawValue == rawValue }
    }
}
