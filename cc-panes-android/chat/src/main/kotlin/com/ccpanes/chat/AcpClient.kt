package com.ccpanes.chat

import com.ccpanes.core.APIClient
import com.ccpanes.core.APIError
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.CoreJson
import java.net.URLEncoder
import java.util.Locale
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.flow.Flow
import kotlinx.serialization.DeserializationStrategy
import kotlinx.serialization.SerializationException
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.Request

/**
 * `/api/acp/…` REST 客户端。复用 [APIClient] 的服务器地址与鉴权（设备令牌 Bearer / Cookie），
 * 走 `APIClient.raw` 自己解释状态码，把 503/403 映射成 [AcpError]。
 */
class AcpClient(private val api: APIClient) : AcpService {
    override suspend fun engines(): List<AcpEngineInfo> =
        decode(ListSerializer(AcpEngineInfo.serializer()), send("GET", "/api/acp/engines"))

    override suspend fun chats(): List<AcpChatSummary> =
        decode(ListSerializer(AcpChatSummary.serializer()), send("GET", "/api/acp/chats"))

    override suspend fun history(): List<AcpHistoryEntry> =
        decode(ListSerializer(AcpHistoryEntry.serializer()), send("GET", "/api/acp/history"))

    override suspend fun create(engineId: String, cwd: String, resumeAcpSessionId: String?): AcpChatSnapshot {
        val body = mutableMapOf<String, JsonElement>("engineId" to JsonPrimitive(engineId), "cwd" to JsonPrimitive(cwd))
        if (resumeAcpSessionId != null) body["resumeAcpSessionId"] = JsonPrimitive(resumeAcpSessionId)
        return AcpChatSnapshot.parseDetail(json(send("POST", "/api/acp/chats", JsonObject(body)))).snapshot
    }

    override suspend fun detail(chatId: String): AcpChatDetail =
        AcpChatSnapshot.parseDetail(json(send("GET", chatPath(chatId))))

    override suspend fun prompt(chatId: String, text: String, promptId: String) =
        prompt(chatId, text, emptyList(), promptId)

    override suspend fun prompt(chatId: String, text: String, images: List<PromptImage>, promptId: String) =
        sendPrompt(chatId, promptBody(text, images, promptId))

    override suspend fun prompt(
        chatId: String,
        text: String,
        images: List<PromptImage>,
        promptId: String,
        context: String,
    ) = sendPrompt(chatId, promptBody(text, images, promptId, context))

    private suspend fun sendPrompt(chatId: String, body: JsonElement) {
        // 兜底：服务端默认 2MB 上限超了是静默 413，发之前就拦下并说清楚（压缩层正常不会走到这里）
        val size = encode(body).toByteArray().size
        if (size > PromptBudget.MAX_BODY_BYTES) {
            val mb = String.format(Locale.US, "%.1f", size / 1_000_000.0)
            throw AcpError.Other("消息约 $mb MB，超过单次 1.8 MB 上限，请减少图片")
        }
        post(chatId, "prompt", body)
    }

    override suspend fun cancel(chatId: String) = post(chatId, "cancel", JsonObject(emptyMap()))

    override suspend fun setMode(chatId: String, modeId: String) =
        post(chatId, "mode", JsonObject(mapOf("modeId" to JsonPrimitive(modeId))))

    override suspend fun setModel(chatId: String, modelId: String) =
        post(chatId, "model", JsonObject(mapOf("modelId" to JsonPrimitive(modelId))))

    override suspend fun setConfigOption(chatId: String, configId: String, value: String) =
        post(chatId, "config", JsonObject(mapOf("configId" to JsonPrimitive(configId), "value" to JsonPrimitive(value))))

    override suspend fun respondPermission(chatId: String, requestKey: String, optionId: String?) {
        // optionId 缺省 = 取消（同桌面 respond_acp_permission 的 null）。
        val option: JsonElement = optionId?.let(::JsonPrimitive) ?: JsonNull
        post(chatId, "permission", JsonObject(mapOf("requestKey" to JsonPrimitive(requestKey), "optionId" to option)))
    }

    override suspend fun respondElicitation(chatId: String, requestKey: String, response: JsonElement) =
        post(chatId, "elicitation", JsonObject(mapOf("requestKey" to JsonPrimitive(requestKey), "response" to response)))

    override suspend fun stop(chatId: String) {
        send("DELETE", chatPath(chatId))
    }

    override suspend fun handoff(
        sourceChatId: String,
        targetEngineId: String,
        items: List<JsonElement>,
        dryRun: Boolean,
    ): ChatHandoffResult {
        val body = ChatHandoff.requestBody(sourceChatId, targetEngineId, items, dryRun = dryRun)
        // 换引擎要等电脑端拉起新引擎（首启可能经 npx 下载），超时放宽到与新建对话同级。
        val text = send(
            "POST", "/api/acp/handoff", body, timeout = if (dryRun) REQUEST_TIMEOUT else HANDOFF_TIMEOUT,
            mapError = ChatHandoff::error,
        )
        return try {
            ChatHandoffResult.parse(json(text))
        } catch (e: IllegalArgumentException) {
            throw APIError.Decoding(e.message.orEmpty())
        }
    }

    override fun openStream(chatId: String, afterSeq: Int): Flow<AcpFrame> =
        AcpSocket(socketRequest(chatId, afterSeq)).open()

    // region Plumbing

    private fun chatPath(chatId: String): String = "/api/acp/chats/${encodePathSegment(chatId)}"

    /** `/ws/acp/{chatId}?afterSeq=N` 的握手请求（令牌走 `?token=`，否则带 Cookie 头）。 */
    fun socketRequest(chatId: String, afterSeq: Int): Request =
        api.webSocketRequest("/ws/acp/${encodePathSegment(chatId)}", listOf("afterSeq" to afterSeq.toString()))

    private suspend fun post(chatId: String, action: String, body: JsonElement) {
        send("POST", "${chatPath(chatId)}/$action", body)
    }

    /** 发请求，返回 2xx 的响应体文本；401 走 APIClient 的统一出口，其余非 2xx 经 `mapError`。 */
    private suspend fun send(
        method: String,
        path: String,
        body: JsonElement? = null,
        timeout: Duration = REQUEST_TIMEOUT,
        mapError: (Int, String) -> AcpError = AcpError::from,
    ): String {
        val response = api.raw(method, path, body = body?.let(::encode), timeout = timeout)
        return when (response.status) {
            in 200..299 -> response.body
            401 -> throw api.unauthorizedError()
            else -> throw mapError(response.status, response.body)
        }
    }

    private fun json(text: String): JsonElement =
        parseJson(text.ifEmpty { "null" }) ?: throw APIError.Decoding("响应不是合法 JSON")

    private fun <T> decode(deserializer: DeserializationStrategy<T>, text: String): T = try {
        CoreJson.decodeFromString(deserializer, text)
    } catch (e: SerializationException) {
        throw APIError.Decoding(e.message.orEmpty())
    } catch (e: IllegalArgumentException) {
        throw APIError.Decoding(e.message.orEmpty())
    }

    // endregion

    companion object {
        val REQUEST_TIMEOUT: Duration = 20.seconds
        val HANDOFF_TIMEOUT: Duration = 240.seconds

        /** 请求体编码：紧凑 JSON，不转义「/」（base64 里约 1/64 是「/」，转义会让图片体积越过预算估算）。 */
        fun encode(body: JsonElement): String = body.toString()

        /**
         * `{blocks, promptId}`：promptId 由客户端生成，服务端随 `user_prompt` 事件回带，用来抵消本地回显。
         * 图片块在前、文本块在后（同桌面 `buildPromptBlocks`）；只有图片时不带空文本块。
         * `context`：换引擎后的交接摘要，作为最前面的 text 块（桌面 submitReservedPrompt 同序）。
         */
        fun promptBody(
            text: String,
            images: List<PromptImage> = emptyList(),
            promptId: String,
            context: String? = null,
        ): JsonElement {
            val blocks = mutableListOf<JsonElement>()
            if (context != null) blocks += textBlock(context)
            images.mapTo(blocks) { it.block }
            if (text.isNotEmpty() || images.isEmpty()) blocks += textBlock(text)
            return JsonObject(mapOf("blocks" to JsonArray(blocks), "promptId" to JsonPrimitive(promptId)))
        }

        private fun textBlock(text: String): JsonElement =
            JsonObject(mapOf("type" to JsonPrimitive("text"), "text" to JsonPrimitive(text)))

        /** 路径段百分号编码（chatId 可能带空格 / 中文）。 */
        fun encodePathSegment(segment: String): String = URLEncoder.encode(segment, "UTF-8").replace("+", "%20")
    }
}
