package com.ccpanes.local

import java.io.IOException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.Call
import okhttp3.Interceptor
import okhttp3.MediaType
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody
import okio.Buffer
import okio.BufferedSource
import okio.Source
import okio.Timeout
import okio.buffer

/**
 * 进程内 LLM 桩（mock 模式与单测；对应 iOS 的 `MockLLMProtocol: URLProtocol`）：OkHttp 应用拦截器，
 * 按路径回放 Anthropic / OpenAI 的 SSE，分多片、带延迟写出（覆盖跨片切行 / 切多字节字符）。不发任何真实网络请求。
 *
 * 用户消息里的指令：`#401` → HTTP 401；`#overloaded` → 流内 error 事件；`#slow` → 每片 0.4s（演示停止）。
 */
object MockLLMProtocol : Interceptor {
    fun client(): LLMClient = LLMClient(OkHttpClient.Builder().addInterceptor(this).build())

    fun seed(store: LocalProviderStore) {
        // mock 用内存密钥：每次启动都要补上（元数据文件会留着）
        if (store.providers.isNotEmpty()) {
            for ((id, key) in listOf("mock-claude" to "sk-mock-anthropic", "mock-openai" to "sk-mock-openai")) {
                val provider = store.provider(id) ?: continue
                if (!store.hasKey(id)) runCatching { store.save(provider, apiKey = key) }
            }
            return
        }
        runCatching {
            store.save(
                LocalProvider(
                    id = "mock-claude", name = "Mock Claude", kind = LLMProtocol.Anthropic, baseURL = "https://mock.llm",
                    models = listOf(LocalModel("claude-opus-5-5", "Claude Opus 5.5"), LocalModel("claude-haiku-5-5")),
                    defaultModelId = "claude-opus-5-5", sourceComputer = "Mock Mac",
                ),
                apiKey = "sk-mock-anthropic",
            )
        }
        runCatching {
            store.save(
                LocalProvider(
                    id = "mock-openai", name = "Mock OpenAI", kind = LLMProtocol.OpenAIChat, baseURL = "https://mock.llm/v1",
                    models = listOf(LocalModel("gpt-mock")), defaultModelId = "gpt-mock",
                ),
                apiKey = "sk-mock-openai",
            )
        }
    }

    override fun intercept(chain: Interceptor.Chain): Response {
        val request = chain.request()
        val path = request.url.encodedPath
        val prompt = lastUserText(body(request))
        if (path.endsWith("/models")) {
            val json = """{"data":[{"id":"mock-model-a","display_name":"Mock A"},{"id":"mock-model-b"}]}"""
            return respond(chain, 200, "application/json", listOf(json.toByteArray()), delayMillis = 0)
        }
        if ("#401" in prompt) {
            val json = """{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"""
            return respond(chain, 401, "application/json", listOf(json.toByteArray()), delayMillis = 0)
        }
        val anthropic = path.endsWith("/v1/messages")
        val reply = reply(prompt)
        val overloaded = "#overloaded" in prompt
        val sse = if (anthropic) anthropicSSE(reply, overloaded) else openAISSE(reply, overloaded)
        // 故意按 7 字节切片：会切开中文字符与 `data:` 行。
        val bytes = sse.toByteArray(Charsets.UTF_8)
        val chunks = (bytes.indices step 7).map { bytes.copyOfRange(it, minOf(it + 7, bytes.size)) }
        return respond(chain, 200, "text/event-stream", chunks, delayMillis = if ("#slow" in prompt) 400 else 3)
    }

    private fun respond(chain: Interceptor.Chain, status: Int, contentType: String, chunks: List<ByteArray>, delayMillis: Long): Response =
        Response.Builder()
            .request(chain.request())
            .protocol(Protocol.HTTP_1_1)
            .code(status)
            .message(if (status == 200) "OK" else "Error")
            .header("Content-Type", contentType)
            .body(ChunkedBody(contentType.toMediaType(), ChunkedSource(chunks, delayMillis, chain.call()).buffer()))
            .build()

    private class ChunkedBody(private val type: MediaType, private val source: BufferedSource) : ResponseBody() {
        override fun contentType(): MediaType = type

        override fun contentLength(): Long = -1

        override fun source(): BufferedSource = source
    }

    /** 一次 read 给一片；片间按 [delayMillis] 等待，请求被取消（`call.cancel()`）即抛错，与真实连接同口径。 */
    private class ChunkedSource(private val chunks: List<ByteArray>, private val delayMillis: Long, private val call: Call) : Source {
        private var index = 0

        override fun read(sink: Buffer, byteCount: Long): Long {
            if (index >= chunks.size) return -1
            var waited = 0L
            while (waited < delayMillis) {
                if (call.isCanceled()) throw IOException("Canceled")
                val step = minOf(25L, delayMillis - waited)
                Thread.sleep(step)
                waited += step
            }
            if (call.isCanceled()) throw IOException("Canceled")
            val chunk = chunks[index++]
            sink.write(chunk)
            return chunk.size.toLong()
        }

        override fun timeout(): Timeout = Timeout.NONE

        override fun close() = Unit
    }

    fun body(request: Request): ByteArray {
        val buffer = Buffer()
        request.body?.writeTo(buffer)
        return buffer.readByteArray()
    }

    fun lastUserText(body: ByteArray): String {
        val obj = runCatching { Json.parseToJsonElement(String(body, Charsets.UTF_8)) }.getOrNull() as? JsonObject
        val messages = obj?.array("messages") ?: return ""
        return messages.mapNotNull { it as? JsonObject }.lastOrNull { it.str("role") == "user" }?.str("content") ?: ""
    }

    fun reply(prompt: String): String {
        val quoted = prompt.lineSequence().firstOrNull { it.isNotEmpty() } ?: ""
        return """
            这是**手机本地会话**的模拟回复（未联网）。你说的是：「${quoted}」。

            - 直连供应商 API，不经过电脑
            - 支持 `Markdown` 与代码块

            ```kotlin
            val reply = "你好，Android"
            ```
        """.trimIndent()
    }

    fun anthropicSSE(text: String, overloaded: Boolean): String = buildString {
        append("event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":42,\"output_tokens\":1}}}\n\n")
        append("event: ping\ndata: {\"type\":\"ping\"}\n\n")
        if (overloaded) {
            append("event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n")
            return@buildString
        }
        append("event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n")
        for (piece in pieces(text)) {
            append("event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":${json(piece)}}}\n\n")
        }
        append("event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n")
        append("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":87}}\n\n")
        append("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n")
    }

    fun openAISSE(text: String, overloaded: Boolean): String {
        if (overloaded) return "data: {\"error\":{\"message\":\"Overloaded\",\"type\":\"overloaded_error\"}}\n\n"
        return buildString {
            for (piece in pieces(text)) {
                append("data: {\"model\":\"gpt-mock\",\"choices\":[{\"index\":0,\"delta\":{\"content\":${json(piece)}},\"finish_reason\":null}]}\n\n")
            }
            append("data: {\"model\":\"gpt-mock\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n")
            append("data: {\"model\":\"gpt-mock\",\"choices\":[],\"usage\":{\"prompt_tokens\":31,\"completion_tokens\":64}}\n\n")
            append("data: [DONE]\n\n")
        }
    }

    /** 每 4 个字符（码点）一片。 */
    private fun pieces(text: String): List<String> {
        val result = mutableListOf<String>()
        var start = 0
        while (start < text.length) {
            val remaining = text.codePointCount(start, text.length)
            val end = text.offsetByCodePoints(start, minOf(4, remaining))
            result.add(text.substring(start, end))
            start = end
        }
        return result
    }

    /** JSON 字符串字面量（带引号、已转义）。 */
    private fun json(string: String): String = JsonPrimitive(string).toString()
}
