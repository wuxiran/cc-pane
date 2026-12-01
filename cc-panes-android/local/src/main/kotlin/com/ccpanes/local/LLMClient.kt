package com.ccpanes.local

import com.ccpanes.core.CoreHttp
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.catch
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response

/** 一次对话请求（已解析好的密钥 / 地址 / 历史）。 */
data class LLMRequest(
    val kind: LLMProtocol,
    val baseURL: String,
    val apiKey: String,
    val model: String,
    val system: String? = null,
    val turns: List<Turn>,
    val maxTokens: Int = 8192,
    /** OpenAI：请求末尾带用量（`stream_options.include_usage`）。不认的中转会 400，客户端自动去掉重试一次。 */
    val includeUsage: Boolean = true,
) {
    data class Turn(val role: LocalMessage.Role, val text: String)

    /** 不把密钥和对话内容带进日志。 */
    override fun toString(): String = "LLMRequest(${kind.rawValue}, $baseURL, $model, ${turns.size} turns, apiKey: <redacted>)"
}

/**
 * 直连 LLM API 的流式客户端。只做 HTTP + SSE，不持有状态；`client` 可注入
 * （单测 / mock 模式用 [MockLLMProtocol] 拦截器桩）。
 */
class LLMClient(client: OkHttpClient? = null) {
    val client: OkHttpClient = client ?: CoreHttp.client.newBuilder()
        .connectTimeout(REQUEST_TIMEOUT)
        .readTimeout(REQUEST_TIMEOUT) // 首个字节前 / 两片之间的等待（长思考模型）
        .writeTimeout(REQUEST_TIMEOUT)
        .callTimeout(Duration.ofMinutes(30))
        .cache(null)
        .build()

    // region 流式

    /**
     * 发请求并按增量吐出（冷流，收集时才发请求）；取消收集的协程（停止按钮 / 离开页面）即取消底层请求。
     * 失败一律以 [LLMError] 抛出。
     */
    fun stream(request: LLMRequest): Flow<LLMDelta> = flow {
        try {
            run(request)
        } catch (e: LLMError.Http) {
            val retriable = e.status == 400 && request.kind == LLMProtocol.OpenAIChat &&
                request.includeUsage && "stream_options" in e.detail
            if (!retriable) throw e
            run(request.copy(includeUsage = false))
        }
    }.catch { throw LLMError.from(it) }.flowOn(Dispatchers.IO)

    private suspend fun FlowCollector<LLMDelta>.run(request: LLMRequest) {
        val call = client.newCall(makeRequest(request))
        coroutineScope {
            // 阻塞读不响应协程取消：另起一个只等取消的子协程去 cancel 底层请求（读会立刻抛 IOException）
            val watcher = launch {
                try {
                    awaitCancellation()
                } finally {
                    call.cancel()
                }
            }
            try {
                call.execute().use { response -> consume(request.kind, response) }
            } finally {
                watcher.cancel()
            }
        }
    }

    private suspend fun FlowCollector<LLMDelta>.consume(kind: LLMProtocol, response: Response) {
        val status = response.code
        val source = response.body.source()
        if (status !in 200..299) {
            source.request(ERROR_BODY_LIMIT)
            val body = source.buffer.readByteArray(minOf(source.buffer.size, ERROR_BODY_LIMIT))
            throw LLMError.Http(status = status, detail = LLMError.message(body))
        }
        val parser = SSEParser()
        val decoder: LLMStreamDecoder = if (kind == LLMProtocol.Anthropic) AnthropicStreamDecoder() else OpenAIStreamDecoder()
        var sawEvent = false

        // 逐条解码；协议宣告结束（message_stop / [DONE]）后不再处理后面的事件。
        suspend fun handle(events: List<SSEEvent>) {
            for (event in events) {
                if (decoder.finished) return
                sawEvent = true
                for (delta in decoder.decode(event)) emit(delta)
            }
        }

        val chunk = ByteArray(8 * 1024)
        while (!decoder.finished) {
            val read = source.read(chunk)
            if (read == -1) break
            currentCoroutineContext().ensureActive()
            handle(parser.feed(chunk, 0, read))
        }
        if (!decoder.finished) handle(parser.finish())
        currentCoroutineContext().ensureActive()
        if (!sawEvent) throw LLMError.EmptyResponse
    }

    // endregion

    // region 模型列表

    /** 拉服务端模型列表（`/models`）。不是所有中转都实现，失败由调用方提示。 */
    suspend fun listModels(kind: LLMProtocol, baseURL: String, apiKey: String): List<LocalModel> {
        val request = try {
            Request.Builder().url(modelsEndpoint(kind, baseURL)).authorize(kind, apiKey).get().build()
        } catch (e: IllegalArgumentException) {
            throw LLMError.Decoding(BAD_KEY_MESSAGE)
        }
        val call = client.newBuilder().callTimeout(Duration.ofSeconds(20)).build().newCall(request)
        return withContext(Dispatchers.IO) {
            coroutineScope {
                val watcher = launch {
                    try {
                        awaitCancellation()
                    } finally {
                        call.cancel()
                    }
                }
                try {
                    val (status, data) = try {
                        call.execute().use { it.code to it.body.bytes() }
                    } catch (e: Exception) {
                        throw LLMError.from(e)
                    }
                    if (status !in 200..299) throw LLMError.Http(status = status, detail = LLMError.message(data))
                    parseModels(data)
                } finally {
                    watcher.cancel()
                }
            }
        }
    }

    // endregion

    companion object {
        private val REQUEST_TIMEOUT: Duration = Duration.ofSeconds(120)
        private const val ERROR_BODY_LIMIT = 64L * 1024
        private const val BAD_KEY_MESSAGE = "API Key 含有不能放进请求头的字符"
        private val JSON_MEDIA_TYPE = "application/json".toMediaType()

        // region 请求构建（纯函数）

        /** Anthropic 根地址 → `/v1/messages`；已带 `/v1` 或完整路径的原样补齐。 */
        @Throws(LLMError::class)
        fun endpoint(kind: LLMProtocol, baseURL: String): HttpUrl {
            val base = baseURL.trim().trimEnd('/')
            val path = when (kind) {
                LLMProtocol.Anthropic -> when {
                    base.endsWith("/v1/messages") -> ""
                    base.endsWith("/v1") -> "/messages"
                    else -> "/v1/messages"
                }
                LLMProtocol.OpenAIChat -> if (base.endsWith("/chat/completions")) "" else "/chat/completions"
            }
            // toHttpUrlOrNull 只认 http / https 且必须有主机
            return (base + path).toHttpUrlOrNull() ?: throw LLMError.InvalidURL(baseURL)
        }

        /** 模型列表接口：Anthropic `{root}/v1/models`，OpenAI `{v1}/models`。 */
        @Throws(LLMError::class)
        fun modelsEndpoint(kind: LLMProtocol, baseURL: String): HttpUrl {
            val messages = endpoint(kind, baseURL).toString()
            val root = messages.dropLast(if (kind == LLMProtocol.Anthropic) "/messages".length else "/chat/completions".length)
            return "$root/models".toHttpUrlOrNull() ?: throw LLMError.InvalidURL(baseURL)
        }

        /**
         * 鉴权头（先 `url(...)` 再调）。Anthropic 官方只认 `x-api-key`；第三方中转（Claude Code 的
         * ANTHROPIC_AUTH_TOKEN 生态）多认 `Authorization: Bearer`，非官方域名两个都带。
         */
        fun Request.Builder.authorize(kind: LLMProtocol, apiKey: String): Request.Builder = apply {
            when (kind) {
                LLMProtocol.Anthropic -> {
                    header("x-api-key", apiKey)
                    header("anthropic-version", "2023-06-01")
                    val host = runCatching { build().url.host.lowercase() }.getOrNull()
                    if (host != "api.anthropic.com") header("Authorization", "Bearer $apiKey")
                }
                LLMProtocol.OpenAIChat -> header("Authorization", "Bearer $apiKey")
            }
        }

        /** 请求体（键按字典序，与 iOS 的 `.sortedKeys` 输出同形）。 */
        fun requestBody(request: LLMRequest): JsonObject {
            val system = request.system?.trim()?.takeIf { it.isNotEmpty() }
            fun message(role: String, content: String) = buildJsonObject {
                put("content", JsonPrimitive(content))
                put("role", JsonPrimitive(role))
            }
            return buildJsonObject {
                when (request.kind) {
                    LLMProtocol.Anthropic -> {
                        put("max_tokens", JsonPrimitive(request.maxTokens))
                        put("messages", buildJsonArray { request.turns.forEach { add(message(it.role.rawValue, it.text)) } })
                        put("model", JsonPrimitive(request.model))
                        put("stream", JsonPrimitive(true))
                        if (system != null) put("system", JsonPrimitive(system))
                    }
                    LLMProtocol.OpenAIChat -> {
                        put(
                            "messages",
                            buildJsonArray {
                                if (system != null) add(message("system", system))
                                request.turns.forEach { add(message(it.role.rawValue, it.text)) }
                            },
                        )
                        put("model", JsonPrimitive(request.model))
                        put("stream", JsonPrimitive(true))
                        if (request.includeUsage) {
                            put("stream_options", buildJsonObject { put("include_usage", JsonPrimitive(true)) })
                        }
                    }
                }
            }
        }

        @Throws(LLMError::class)
        fun makeRequest(request: LLMRequest): Request {
            if (request.apiKey.isEmpty()) throw LLMError.MissingKey
            val body = requestBody(request).toString().toByteArray(Charsets.UTF_8)
            return try {
                Request.Builder()
                    .url(endpoint(request.kind, request.baseURL))
                    .header("Content-Type", "application/json")
                    .header("Accept", "text/event-stream")
                    .authorize(request.kind, request.apiKey)
                    .post(body.toRequestBody(JSON_MEDIA_TYPE))
                    .build()
            } catch (e: IllegalArgumentException) {
                // 密钥里有换行 / 非 ASCII 字符时 OkHttp 拒绝写进请求头
                throw LLMError.Decoding(BAD_KEY_MESSAGE)
            }
        }

        // endregion

        /** `{data:[{id, display_name?}]}`（两家同形；Anthropic 多 display_name）。 */
        @Throws(LLMError::class)
        fun parseModels(data: ByteArray): List<LocalModel> {
            val obj = runCatching { Json.parseToJsonElement(String(data, Charsets.UTF_8)) }.getOrNull() as? JsonObject
            val list = obj?.array("data") ?: throw LLMError.Decoding("模型列表格式不对")
            return list.mapNotNull { item ->
                val entry = item as? JsonObject ?: return@mapNotNull null
                val id = entry.str("id")?.takeIf { it.isNotEmpty() } ?: return@mapNotNull null
                LocalModel(id = id, label = entry.str("display_name"))
            }
        }
    }
}
