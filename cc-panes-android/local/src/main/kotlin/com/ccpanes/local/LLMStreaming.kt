package com.ccpanes.local

import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.IOException
import java.io.InterruptedIOException
import java.net.ConnectException
import java.net.SocketException
import java.net.UnknownHostException
import javax.net.ssl.SSLException
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull

// 流式协议解析（纯函数 / 值类型，便于单测）：SSE 分帧 → 两种协议的事件解码 → LLMDelta。

/** 一条 SSE 事件（`event:` + 合并后的 `data:`）。 */
data class SSEEvent(val event: String?, val data: String)

/**
 * 增量 SSE 解析器：按**字节**切行（多字节 UTF-8 可能被网络分片切开——只在行尾解码就不会坏字）。
 * 空行分派事件，`:` 开头为注释，多条 `data:` 以 `\n` 连接（WHATWG EventSource 规则）。
 */
class SSEParser {
    private val line = ByteArrayOutputStream()
    private var eventName: String? = null
    private var dataLines = mutableListOf<String>()

    fun feed(bytes: ByteArray, offset: Int = 0, length: Int = bytes.size - offset): List<SSEEvent> {
        val events = mutableListOf<SSEEvent>()
        for (i in offset until offset + length) {
            val byte = bytes[i]
            if (byte == LF) {
                process(takeLine())?.let(events::add)
            } else {
                line.write(byte.toInt())
            }
        }
        return events
    }

    fun feed(text: String): List<SSEEvent> = feed(text.toByteArray(Charsets.UTF_8))

    /** 流结束：残留的半行与未以空行收尾的事件一并分派。 */
    fun finish(): List<SSEEvent> {
        val events = mutableListOf<SSEEvent>()
        if (line.size() > 0) process(takeLine())?.let(events::add)
        dispatch()?.let(events::add)
        return events
    }

    /** 取出当前行（去掉行尾 `\r`）并清空缓冲。 */
    private fun takeLine(): String {
        val raw = line.toByteArray()
        line.reset()
        val size = if (raw.isNotEmpty() && raw.last() == CR) raw.size - 1 else raw.size
        return String(raw, 0, size, Charsets.UTF_8)
    }

    private fun process(text: String): SSEEvent? {
        if (text.isEmpty()) return dispatch()
        if (text.startsWith(":")) return null
        val colon = text.indexOf(':')
        val field: String
        var value: String
        if (colon >= 0) {
            field = text.substring(0, colon)
            value = text.substring(colon + 1)
            if (value.startsWith(" ")) value = value.substring(1)
        } else {
            field = text
            value = ""
        }
        when (field) {
            "event" -> eventName = value
            "data" -> dataLines.add(value)
            else -> Unit // id / retry：对一次性请求无意义
        }
        return null
    }

    private fun dispatch(): SSEEvent? {
        val name = eventName
        val lines = dataLines
        eventName = null
        dataLines = mutableListOf()
        if (lines.isEmpty()) return null
        return SSEEvent(event = name, data = lines.joinToString("\n"))
    }

    private companion object {
        const val LF: Byte = 0x0A
        const val CR: Byte = 0x0D
    }
}

/** 两种协议统一后的增量。 */
sealed interface LLMDelta {
    data class Text(val text: String) : LLMDelta
    data class Thinking(val text: String) : LLMDelta
    data class Usage(val input: Int?, val output: Int?) : LLMDelta
    data class Stop(val reason: String?) : LLMDelta
    data class Model(val model: String) : LLMDelta
}

/** 错误（用户可见文案为中文，见 [errorDescription]；`message` 同值）。 */
sealed class LLMError : Exception() {
    data object MissingKey : LLMError()
    data class InvalidURL(val url: String) : LLMError()
    data class Http(val status: Int, val detail: String) : LLMError()

    /** 流内错误事件（Anthropic `event: error` / OpenAI `{"error":…}`）。 */
    data class Api(val type: String?, val detail: String) : LLMError()
    data class Network(val detail: String) : LLMError()
    data object Timeout : LLMError()
    data object Cancelled : LLMError()
    data object EmptyResponse : LLMError()
    data class Decoding(val detail: String) : LLMError()

    val errorDescription: String
        get() = when (this) {
            MissingKey -> "这个供应商还没有 API Key，请在「本机模型」里补上"
            is InvalidURL -> "接口地址无效：$url"
            is Http -> {
                val suffix = if (detail.isEmpty()) "" else "：$detail"
                when (status) {
                    400 -> "请求被拒绝（400）$suffix"
                    401 -> "API Key 无效或已过期（401）$suffix"
                    403 -> "无权访问该模型或接口（403）$suffix"
                    404 -> "接口或模型不存在（404），请检查 Base URL 与模型名$suffix"
                    408 -> "请求超时（408）$suffix"
                    413 -> "对话太长，超过了请求大小上限（413）$suffix"
                    429 -> "请求过于频繁或额度不足（429）$suffix"
                    529 -> "服务端过载（529），请稍后再试$suffix"
                    in 500..599 -> "服务端出错（$status），请稍后再试$suffix"
                    else -> "请求失败（HTTP $status）$suffix"
                }
            }
            is Api -> when (type) {
                "overloaded_error" -> "服务端过载，请稍后再试：$detail"
                "rate_limit_error" -> "请求过于频繁或额度不足：$detail"
                "authentication_error" -> "API Key 无效：$detail"
                "invalid_request_error" -> "请求无效：$detail"
                else -> "服务端返回错误：$detail"
            }
            is Network -> "网络不可用：$detail"
            Timeout -> "请求超时，请检查网络或稍后再试"
            Cancelled -> "已停止"
            EmptyResponse -> "服务端没有返回内容"
            is Decoding -> "响应解析失败：$detail"
        }

    override val message: String get() = errorDescription

    // 不带状态的错误「值」：不需要各自的调用栈
    override fun fillInStackTrace(): Throwable = this

    companion object {
        /** 网络层异常 → 中文分类（对应 iOS 的 URLError 映射）。 */
        fun from(error: Throwable): LLMError = when (error) {
            is LLMError -> error
            is CancellationException -> Cancelled
            is InterruptedIOException -> Timeout // SocketTimeoutException / OkHttp 的 callTimeout
            is UnknownHostException -> Network("找不到服务器（检查 Base URL）")
            is ConnectException -> Network("无法连接到服务器")
            is SSLException -> Network("TLS 证书校验失败")
            is SocketException, is EOFException -> Network("设备未联网或连接中断")
            is IOException ->
                // OkHttp：`call.cancel()` 后读写抛 IOException("Canceled")
                if (error.message.equals("Canceled", ignoreCase = true)) {
                    Cancelled
                } else {
                    Network(error.message?.takeIf { it.isNotEmpty() } ?: error.javaClass.simpleName)
                }
            else -> Network(error.message?.takeIf { it.isNotEmpty() } ?: error.javaClass.simpleName)
        }

        /** 从错误响应体里取出人能看懂的那句（两种协议都是 `{"error":{"message":…}}`，有的中转是 `{"message":…}`）。 */
        fun message(fromBody: ByteArray): String {
            val obj = runCatching { Json.parseToJsonElement(String(fromBody, Charsets.UTF_8)) }.getOrNull() as? JsonObject
            if (obj != null) {
                obj.obj("error")?.str("message")?.let { return it }
                obj.str("error")?.let { return it }
                obj.str("message")?.let { return it }
            }
            val text = String(fromBody, 0, minOf(fromBody.size, 300), Charsets.UTF_8).trim()
            return if (text.startsWith("<")) "" else text // HTML 错误页不往界面上贴
        }
    }
}

// 宽松取值（对应 Swift 的 `as? String` / `as? Int`）：类型不符一律当缺失。

internal fun JsonObject.str(key: String): String? =
    (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content

internal fun JsonObject.int(key: String): Int? {
    val primitive = (this[key] as? JsonPrimitive)?.takeIf { !it.isString && it !is JsonNull } ?: return null
    return primitive.intOrNull ?: primitive.longOrNull?.coerceIn(Int.MIN_VALUE.toLong(), Int.MAX_VALUE.toLong())?.toInt()
}

internal fun JsonObject.obj(key: String): JsonObject? = this[key] as? JsonObject

internal fun JsonObject.array(key: String): JsonArray? = this[key] as? JsonArray

private fun jsonObject(text: String): JsonObject? =
    runCatching { Json.parseToJsonElement(text) }.getOrNull() as? JsonObject

/** 一种协议的流事件解码器。 */
interface LLMStreamDecoder {
    val finished: Boolean

    @Throws(LLMError::class)
    fun decode(event: SSEEvent): List<LLMDelta>
}

/** Anthropic Messages 流：message_start / content_block_delta / message_delta / message_stop / ping / error。 */
class AnthropicStreamDecoder : LLMStreamDecoder {
    override var finished = false
        private set

    override fun decode(event: SSEEvent): List<LLMDelta> {
        val obj = jsonObject(event.data) ?: throw LLMError.Decoding("Anthropic 事件不是 JSON")
        return when (obj.str("type") ?: event.event ?: "") {
            "message_start" -> {
                val message = obj.obj("message") ?: return emptyList()
                buildList {
                    message.str("model")?.let { add(LLMDelta.Model(it)) }
                    message.obj("usage")?.let { usage ->
                        val input = (usage.int("input_tokens") ?: 0) +
                            (usage.int("cache_read_input_tokens") ?: 0) +
                            (usage.int("cache_creation_input_tokens") ?: 0)
                        add(LLMDelta.Usage(input = input, output = usage.int("output_tokens")))
                    }
                }
            }
            "content_block_delta" -> {
                val delta = obj.obj("delta") ?: return emptyList()
                when (delta.str("type")) {
                    "text_delta" -> listOfNotNull(delta.str("text")?.let(LLMDelta::Text))
                    "thinking_delta" -> listOfNotNull(delta.str("thinking")?.let(LLMDelta::Thinking))
                    else -> emptyList() // signature_delta / input_json_delta：手机 v1 不用工具
                }
            }
            "message_delta" -> buildList {
                obj.obj("delta")?.str("stop_reason")?.let { add(LLMDelta.Stop(it)) }
                obj.obj("usage")?.let { add(LLMDelta.Usage(input = null, output = it.int("output_tokens"))) }
            }
            "message_stop" -> {
                finished = true
                emptyList()
            }
            "error" -> {
                val error = obj.obj("error")
                throw LLMError.Api(type = error?.str("type"), detail = error?.str("message") ?: "未知错误")
            }
            else -> emptyList() // ping / content_block_start / content_block_stop
        }
    }
}

/** OpenAI 兼容 Chat Completions 流：`data: {choices:[{delta:{content}}]}` … `data: [DONE]`。 */
class OpenAIStreamDecoder : LLMStreamDecoder {
    override var finished = false
        private set
    private var reportedModel = false

    override fun decode(event: SSEEvent): List<LLMDelta> {
        val data = event.data.trim(' ', '\t')
        if (data == "[DONE]") {
            finished = true
            return emptyList()
        }
        val obj = jsonObject(data) ?: throw LLMError.Decoding("OpenAI 事件不是 JSON")
        obj["error"]?.let { error ->
            val body = error as? JsonObject
            val message = body?.str("message") ?: (error as? JsonPrimitive)?.takeIf { it.isString }?.content ?: "未知错误"
            val type = body?.str("type") ?: body?.get("code")?.let(::describe)
            throw LLMError.Api(type = type, detail = message)
        }
        val deltas = mutableListOf<LLMDelta>()
        if (!reportedModel) {
            obj.str("model")?.takeIf { it.isNotEmpty() }?.let {
                reportedModel = true
                deltas.add(LLMDelta.Model(it))
            }
        }
        (obj.array("choices")?.firstOrNull() as? JsonObject)?.let { choice ->
            choice.obj("delta")?.let { delta ->
                // DeepSeek / 部分中转把思考放在 reasoning_content；OpenRouter 用 reasoning。
                val thinking = (delta["reasoning_content"] ?: delta["reasoning"]) as? JsonPrimitive
                thinking?.takeIf { it.isString }?.content?.takeIf { it.isNotEmpty() }?.let { deltas.add(LLMDelta.Thinking(it)) }
                delta.str("content")?.takeIf { it.isNotEmpty() }?.let { deltas.add(LLMDelta.Text(it)) }
            }
            choice.str("finish_reason")?.let { deltas.add(LLMDelta.Stop(it)) }
        }
        obj.obj("usage")?.let {
            deltas.add(LLMDelta.Usage(input = it.int("prompt_tokens"), output = it.int("completion_tokens")))
        }
        return deltas
    }

    private fun describe(element: JsonElement): String? = when (element) {
        is JsonNull -> null
        is JsonPrimitive -> element.content
        else -> element.toString()
    }
}
