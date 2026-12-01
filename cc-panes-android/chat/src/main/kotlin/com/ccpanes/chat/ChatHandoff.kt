package com.ccpanes.chat

import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.CoreJson
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.MemoryKeyValueStore
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.decodeFromJsonElement

/**
 * 换引擎「上下文交接」：`POST /api/acp/handoff`（契约见 cc-panes-web `routes/acp_handoff.rs`）。
 *
 * 与桌面 `switchChatEngine` 同语义：对话里选另一个 ACP 引擎（任意 → 任意）即自动交接——
 * 电脑端在同一目录用新引擎开对话，并按固定规则生成摘要（最近轮次 + 首个提问 + 改动文件，
 * 12k 字符封顶）。客户端只负责上传手里的对话条目（桌面转写同形），并把摘要挂到
 * **用户在新对话里的下一条消息**前面发出（桌面同款，见 [ChatHandoffStore]）。
 */
object ChatHandoff {
    /** 交接上下文块的固定开头：首条消息里这一块不当用户气泡渲染。 */
    const val CONTEXT_PREFIX = "<handoff_context>"

    /** 最多上传的条目数（保留第一个提问 + 最近的条目；摘要本身只取最近若干轮）。 */
    const val MAX_ITEMS = 400

    /** 单条正文上传上限（电脑端单条只取 2000 字，留余量即可）。 */
    const val MAX_TEXT_CHARS = 6_000
    const val OUTDATED_MESSAGE = "电脑端 CC-Panes 版本过旧，不支持在手机上切换引擎，请升级电脑端后再试"

    fun isContext(text: String): Boolean = text.trimStart().startsWith(CONTEXT_PREFIX)

    /** 可切换到的引擎：可用、不是当前引擎（同桌面 `handoffTargets`）。 */
    fun targets(engines: List<AcpEngineInfo>, current: String): List<AcpEngineInfo> =
        engines.filter { it.available && it.id != current }

    /** Bot 对话的引擎由 Bot 配置决定，不在对话里切。 */
    fun supports(chatId: String): Boolean = !chatId.startsWith("bot-")

    // region 请求

    /**
     * 渲染层条目 → 桌面转写同形（`user` / `assistant` / `tool_call`）。
     * 发送失败的气泡、子 agent 输出、思考、通知不上传；diff 只报「改了哪个文件」，正文省略。
     */
    fun transcriptItems(items: List<ChatItem>): List<JsonElement> {
        val converted = items.mapNotNull(::convert)
        if (converted.size <= MAX_ITEMS) return converted
        // 太长：保留第一个用户提问（任务起点）+ 最近的条目。
        val firstUser = converted.indexOfFirst { it["type"].string == "user" }
        val tail = converted.takeLast(MAX_ITEMS - 1)
        if (firstUser < 0 || firstUser >= converted.size - tail.size) return converted.takeLast(MAX_ITEMS)
        return listOf(converted[firstUser]) + tail
    }

    private fun convert(item: ChatItem): JsonElement? = when (val kind = item.kind) {
        is ChatItemKind.User -> if (item.promptError != null) null else message("user", kind.text)
        is ChatItemKind.Assistant -> if (item.parentToolCallId != null) null else message("assistant", kind.text)
        is ChatItemKind.ToolCall -> toolCall(kind.call)
        else -> null
    }

    private fun message(type: String, text: String): JsonElement? {
        val trimmed = text.trim()
        if (trimmed.isEmpty() || isContext(trimmed)) return null
        return jsonOf(mapOf("type" to type, "text" to prefix(trimmed, MAX_TEXT_CHARS)))
    }

    /** 前 `limit` 个 UTF-16 单元，不把代理对切成两半。 */
    private fun prefix(text: String, limit: Int): String {
        if (text.length <= limit) return text
        val end = if (Character.isHighSurrogate(text[limit - 1])) limit - 1 else limit
        return text.substring(0, end)
    }

    private fun toolCall(call: AcpToolCall): JsonElement? {
        if (call.status != "completed") return null
        val diffs = call.content.mapNotNull { block ->
            val path = block["path"].string?.takeIf { it.isNotEmpty() }
            val new = block["newText"].string
            if (block["type"].string != "diff" || path == null || new == null || block["oldText"].string == new) {
                return@mapNotNull null
            }
            jsonOf(mapOf("type" to "diff", "path" to path, "oldText" to null, "newText" to ""))
        }
        val locations = call.locations.map { jsonOf(mapOf("path" to stripLine(it))) }
        if (diffs.isEmpty() && locations.isEmpty()) return null
        val body = mutableMapOf<String, Any?>("status" to "completed", "content" to diffs, "locations" to locations)
        call.kind?.let { body["kind"] = it }
        return jsonOf(mapOf("type" to "tool_call", "call" to body))
    }

    /** AcpToolCall.locations 是「path:line」展示串：去掉行号还原路径。 */
    fun stripLine(location: String): String {
        val colon = location.lastIndexOf(':')
        if (colon < 0) return location
        val suffix = location.substring(colon + 1)
        if (suffix.isEmpty() || !suffix.all(Char::isDigit)) return location
        return location.substring(0, colon)
    }

    fun requestBody(
        sourceChatId: String,
        targetEngineId: String,
        items: List<JsonElement>,
        prompt: String? = null,
        dryRun: Boolean = false,
    ): JsonElement {
        val body = mutableMapOf<String, JsonElement>(
            "sourceChatId" to JsonPrimitive(sourceChatId), "targetEngineId" to JsonPrimitive(targetEngineId),
            "items" to JsonArray(items), "dryRun" to JsonPrimitive(dryRun),
        )
        val instruction = prompt?.trim().orEmpty()
        if (instruction.isNotEmpty()) body["prompt"] = JsonPrimitive(instruction)
        return JsonObject(body)
    }

    // endregion

    // region 错误

    /** HTTP 错误 → 用户可读的错误。没有这条路由的旧电脑端回 404（落进 `/api/acp/` 白名单之外）。 */
    fun error(status: Int, body: String): AcpError {
        when (parseJson(body)["code"].string.orEmpty()) {
            "HANDOFF_SOURCE_NOT_FOUND" -> return AcpError.Other("原对话已不在电脑端运行，无法接续")
            "HANDOFF_SAME_ENGINE" -> return AcpError.Other("这个对话已经在用这个引擎了")
            "HANDOFF_ENGINE_UNAVAILABLE" -> return AcpError.Other("电脑端这个引擎不可用（请在电脑上安装并登录对应 CLI）")
        }
        if (status == 404 || status == 405) return AcpError.Other(OUTDATED_MESSAGE)
        return AcpError.from(status, body)
    }

    // endregion
}

/** 摘要预览（带了什么）。 */
@Serializable
data class ChatHandoffPreview(
    val fromLabel: String,
    val toLabel: String,
    val userMessages: Int,
    val assistantMessages: Int,
    val omittedMessages: Int,
    val fileCount: Int,
    val files: List<String>,
    val contextChars: Int,
    val firstUserMessage: String? = null,
    val lastAssistantMessage: String? = null,
)

data class ChatHandoffResult(
    val dryRun: Boolean = false,
    val targetEngineId: String,
    val cwd: String,
    /** 「引擎 · 模型」。 */
    val fromLabel: String,
    val toLabel: String,
    /** 没有可交接的正文时为 null（照样换引擎）。 */
    val preview: ChatHandoffPreview? = null,
    val context: String? = null,
    /** 新建的对话（dryRun 时为 null）。 */
    val chatId: String? = null,
    /** 调用方带了 prompt 时：是否已随摘要发出。 */
    val promptSent: Boolean = false,
    val promptError: String? = null,
) {
    companion object {
        /** 解码 `POST /api/acp/handoff` 的响应；缺 `targetEngineId` / `cwd` 或 preview 形状不符时抛 [IllegalArgumentException]。 */
        fun parse(value: JsonElement?): ChatHandoffResult {
            val targetEngineId = requireNotNull(value["targetEngineId"].string) { "缺少 targetEngineId" }
            val cwd = requireNotNull(value["cwd"].string) { "缺少 cwd" }
            val preview = value["preview"].takeIf { !it.isNull }
                ?.let { CoreJson.decodeFromJsonElement<ChatHandoffPreview>(it) }
            return ChatHandoffResult(
                dryRun = value["dryRun"].bool ?: false,
                targetEngineId = targetEngineId,
                cwd = cwd,
                fromLabel = value["fromLabel"].string ?: "",
                toLabel = value["toLabel"].string ?: targetEngineId,
                preview = preview,
                context = value["context"].string,
                chatId = value["chat"]["snapshot"]["chatId"].string,
                promptSent = value["promptSent"].bool ?: false,
                promptError = value["promptError"].string,
            )
        }

        fun decode(text: String): ChatHandoffResult =
            parse(parseJson(text) ?: throw IllegalArgumentException("不是合法 JSON"))
    }
}

/**
 * 换引擎后还没发出去的交接：新对话里用户的下一条消息发出时把 `context` 挂在前面（桌面同款），
 * 发出后清掉。按 chatId 存进 [KeyValueStore]，切后台 / 重启 App 也不丢；7 天未用自动过期。
 */
@Serializable
data class PendingHandoff(
    val context: String? = null,
    val fromLabel: String,
    val toLabel: String,
    /** 原对话：横幅「回到原对话」用。 */
    val sourceChatId: String,
    val sourceEngineId: String,
    val sourceTitle: String,
    /** Unix 毫秒。 */
    val createdAt: Long,
)

class ChatHandoffStore(
    private val store: KeyValueStore = MemoryKeyValueStore(),
    now: Long = System.currentTimeMillis(),
) {
    private val records: MutableMap<String, PendingHandoff> = run {
        val stored = store.string(KEY)
            ?.let { runCatching { CoreJson.decodeFromString(SERIALIZER, it) }.getOrNull() } ?: emptyMap()
        stored.filterValues { now - it.createdAt < TTL_MILLIS }.toMutableMap()
    }

    @Synchronized
    fun pending(chatId: String): PendingHandoff? = records[chatId]

    @Synchronized
    fun set(record: PendingHandoff, chatId: String) {
        records[chatId] = record
        save()
    }

    @Synchronized
    fun clear(chatId: String) {
        if (records.remove(chatId) != null) save()
    }

    private fun save() = store.set(KEY, CoreJson.encodeToString(SERIALIZER, records))

    companion object {
        private const val KEY = "ccpanes.chatHandoff.pending"
        private const val TTL_MILLIS = 7 * 86_400_000L
        private val SERIALIZER = MapSerializer(String.serializer(), PendingHandoff.serializer())

        /** 进程级默认实例（纯内存）。App 启动早期换成带持久化 [KeyValueStore] 的实例，交接才能跨重启保留。 */
        @Volatile
        var shared: ChatHandoffStore = ChatHandoffStore()
    }
}

/** 交接横幅文案。 */
object ChatHandoffBanner {
    fun message(record: PendingHandoff): String {
        val base = "已从 ${record.fromLabel} 切换到 ${record.toLabel}"
        return if (record.context == null) base else "$base，下一条消息会带上之前对话的上下文"
    }
}
