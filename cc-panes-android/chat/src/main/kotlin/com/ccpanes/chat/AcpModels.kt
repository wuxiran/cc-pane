package com.ccpanes.chat

import com.ccpanes.core.AcpChatPhase
import java.time.Instant
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

// `AcpEngineInfo` / `AcpChatSummary` / `AcpChatPhase` / `AcpEngineStyle` 在 `:core`（镜像与设计组件也要用），这里不重复定义。

/** GET /api/acp/history 元素（list_acp_chat_history）。时间为 Unix 毫秒。 */
@Serializable
data class AcpHistoryEntry(
    val acpSessionId: String,
    val engineId: String,
    val cwd: String,
    val title: String,
    val createdAt: Long? = null,
    val updatedAt: Long? = null,
) {
    val id: String get() = acpSessionId
    val updatedDate: Instant? get() = updatedAt?.let(Instant::ofEpochMilli)
}

data class AcpChoice(val id: String, val name: String)

/** ACP Session Config Option（快照 `configOptions` 元素）：只支持 select 型。 */
data class AcpConfigOption(
    val configId: String,
    val name: String,
    val category: String?,
    val currentValue: String?,
    val choices: List<AcpChoice>,
) {
    val id: String get() = configId

    companion object {
        /** 不是 select 型 / 没有 id / 没有选项时为 null。 */
        fun parse(raw: JsonElement): AcpConfigOption? {
            // ACP 线上字段是 `id`（claude-agent-acp 实测）；`configId` 兼容早期 mock / 桌面口径。
            val id = (raw["id"].string ?: raw["configId"].string)?.takeIf { it.isNotEmpty() } ?: return null
            if ((raw["type"].string ?: "select") != "select") return null
            val choices = (raw["options"].array ?: emptyList()).mapNotNull { o ->
                val value = o["value"].string ?: return@mapNotNull null
                AcpChoice(id = value, name = o["name"].string ?: value)
            }
            if (choices.isEmpty()) return null
            return AcpConfigOption(
                configId = id, name = raw["name"].string ?: id, category = raw["category"].string,
                currentValue = raw["currentValue"].string, choices = choices,
            )
        }
    }
}

/** 来源标签：`user_prompt.origin`、`permission_resolved.by`、列表 origin 共用。 */
object AcpOrigin {
    fun label(raw: String?): String {
        if (raw.isNullOrEmpty()) return "其他端"
        return when (raw) {
            "desktop" -> "电脑"
            "mobile" -> "手机"
            "im" -> "IM"
            "bot" -> "Bot"
            else -> when {
                raw.startsWith("device:") -> raw.removePrefix("device:")
                raw.startsWith("bot:") -> "Bot ${raw.removePrefix("bot:")}"
                else -> raw
            }
        }
    }
}

/** `GET /api/acp/chats/{id}` 的结果：快照 + lastSeq。 */
data class AcpChatDetail(val snapshot: AcpChatSnapshot, val lastSeq: Int?)

/** AcpChatSnapshot：按需从 JSON 取字段，保持对后端字段增减的容忍。 */
data class AcpChatSnapshot(val raw: JsonElement) {
    val chatId: String? get() = raw["chatId"].string
    val engineId: String? get() = raw["engineId"].string
    val acpSessionId: String? get() = raw["acpSessionId"].string
    val cwd: String? get() = raw["cwd"].string
    val title: String? get() = raw["title"].string
    val phase: AcpChatPhase get() = AcpChatPhase.of(raw["phase"].string ?: raw["status"].string)
    val error: String? get() = raw["error"].string

    /** initialize 完成后快照才带 `agentCapabilities`（启动中 / 旧版后端为 null）。 */
    val agentCapabilitiesKnown: Boolean get() = raw["agentCapabilities"].obj != null

    /** ACP `promptCapabilities.image`：缺省 false，只认显式 true（同桌面 ChatComposer）。 */
    val supportsImagePrompt: Boolean get() = raw["agentCapabilities"]["promptCapabilities"]["image"].bool == true

    val currentModeId: String? get() = raw["modes"]["currentModeId"].string
    val modes: List<AcpChoice>
        get() = (raw["modes"]["availableModes"].array ?: emptyList()).mapNotNull { m ->
            val id = m["id"].string ?: return@mapNotNull null
            AcpChoice(id = id, name = m["name"].string ?: id)
        }

    val currentModelId: String? get() = raw["models"]["currentModelId"].string
    val models: List<AcpChoice>
        get() = (raw["models"]["availableModels"].array ?: emptyList()).mapNotNull { m ->
            val id = m["modelId"].string ?: return@mapNotNull null
            AcpChoice(id = id, name = m["name"].string ?: id)
        }

    /** select 型配置项；legacy modes / models 已渲染的类别不重复出现。 */
    val configOptions: List<AcpConfigOption>
        get() {
            val hidden = setOfNotNull(if (modes.isEmpty()) null else "mode", if (models.isEmpty()) null else "model")
            return (raw["configOptions"].array ?: emptyList()).mapNotNull(AcpConfigOption::parse)
                .filter { it.category !in hidden }
        }

    /** 本地记录模式切换（current_mode_update），后端随后的 state 事件会覆盖。 */
    fun withCurrentMode(modeId: String): AcpChatSnapshot {
        val root = raw as? JsonObject ?: return this
        val modes = (root["modes"].obj ?: emptyMap<String, JsonElement>()) + ("currentModeId" to JsonPrimitive(modeId))
        return AcpChatSnapshot(JsonObject(root + ("modes" to JsonObject(modes))))
    }

    companion object {
        /**
         * GET /api/acp/chats/{id} 与 POST /api/acp/chats 的响应：契约定为嵌套 `{snapshot, lastSeq}`；
         * 仍兼容早期扁平形状（快照字段 + lastSeq）。
         */
        fun parseDetail(value: JsonElement): AcpChatDetail {
            val inner = value["snapshot"]
            if (inner.obj != null) return AcpChatDetail(AcpChatSnapshot(inner!!), value["lastSeq"].int)
            return AcpChatDetail(AcpChatSnapshot(value), value["lastSeq"].int)
        }
    }
}

/** 事件环中的一条事件（WS `event` 帧）。 */
data class AcpEvent(val seq: Int, val kind: String, val payload: JsonElement)

/** /ws/acp/{chatId} 下行帧。 */
sealed interface AcpFrame {
    data class Event(val event: AcpEvent) : AcpFrame
    data class Reset(val snapshot: JsonElement, val floorSeq: Int) : AcpFrame
    data class Synchronized(val lastSeq: Int) : AcpFrame

    /** 连接关闭（含握手失败）；`status` 为握手 HTTP 状态码（若可得）。 */
    data class Closed(val status: Int? = null) : AcpFrame

    companion object {
        fun parse(text: String): AcpFrame? {
            val value = parseJson(text) ?: return null
            return when (value["type"].string) {
                "event" -> {
                    val seq = value["seq"].int ?: return null
                    val kind = value["kind"].string ?: return null
                    Event(AcpEvent(seq = seq, kind = kind, payload = value["payload"] ?: JsonNull))
                }
                "reset" -> Reset(snapshot = value["snapshot"] ?: JsonNull, floorSeq = value["floorSeq"].int ?: 0)
                "synchronized" -> Synchronized(lastSeq = value["lastSeq"].int ?: 0)
                else -> null
            }
        }
    }
}
