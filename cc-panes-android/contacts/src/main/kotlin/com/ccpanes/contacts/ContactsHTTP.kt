package com.ccpanes.contacts

import com.ccpanes.chat.get
import com.ccpanes.chat.parseJson
import com.ccpanes.chat.string
import com.ccpanes.core.APIClient
import com.ccpanes.core.APIError
import kotlin.time.Duration.Companion.seconds
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

// 契约路径 / 请求体 / 错误映射（docs/112 §5.2）。所有路径与字段名只出现在本文件、ContactsService.kt
// 与 `BotContact.parse`——后端改名是局部改动。

/** 契约路径（§5.2）。 */
object ContactsAPI {
    const val bots = "/api/bots"
    const val chats = "/api/acp/chats"
    const val policyEditEnabled = true

    fun messages(botId: String): String = "/api/bots/${encode(botId)}/messages"

    fun bot(botId: String): String = "/api/bots/${encode(botId)}"

    /** 路径段百分号编码（同 iOS `.urlPathAllowed`：空格 → `%20`，`/` 保留）。 */
    fun encode(id: String): String {
        val out = StringBuilder()
        for (byte in id.toByteArray(Charsets.UTF_8)) {
            val c = byte.toInt() and 0xFF
            val ch = c.toChar()
            if (c < 128 && (ch.isLetterOrDigit() || ch in PATH_ALLOWED)) out.append(ch)
            else out.append('%').append("%02X".format(c))
        }
        return out.toString()
    }

    /**
     * `POST /api/bots/{id}/messages` 请求体：`{text, promptId, from:{device}}`（hops/traceId 缺省 =
     * 人发起、服务端生成）。promptId 原样进 `user_prompt`，手机据此抵消本地回显；来源以令牌为准。
     */
    fun messageBody(text: String, promptId: String, device: String): JsonObject = buildJsonObject {
        put("text", text)
        put("promptId", promptId)
        putJsonObject("from") { put("device", device) }
    }

    private const val PATH_ALLOWED = "-._~!$&'()*+,;=:@/"
}

// region HTTP

sealed class ContactsHTTPError : Exception() {
    data class Network(val detail: String) : ContactsHTTPError()

    class Unauthorized : ContactsHTTPError() {
        override fun equals(other: Any?): Boolean = other is Unauthorized

        override fun hashCode(): Int = 401
    }

    data class Status(val status: Int, val code: String? = null, val detail: String = "") : ContactsHTTPError()

    val errorDescription: String
        get() = when (this) {
            is Network -> "网络请求失败：$detail"
            is Unauthorized -> "令牌失效，请重新配对"
            is Status -> message(code)
                ?: if (status == 503) "电脑端 CC-Panes 未运行" else detail.ifEmpty { "HTTP $status" }
        }

    override val message: String get() = errorDescription

    val nodeStatus: NodeStatus
        get() = when {
            this is Network -> NodeStatus.Offline
            this is Unauthorized -> NodeStatus.TokenRejected
            this is Status && status == 404 -> NodeStatus.Unsupported
            this is Status && status == 503 -> NodeStatus.HostUnavailable
            else -> NodeStatus.Error(errorDescription)
        }

    companion object {
        /** §5.2 错误码 → 中文提示（未知码回落服务端 message）。 */
        fun message(code: String?): String? = when (code) {
            "BOT_NOT_FOUND" -> "这个 Bot 已不存在（可能已在电脑端删除）"
            "BOT_REMOTE_DENIED" -> "这个 Bot 没有对其他设备共享，无法远程发消息"
            "BOT_FULL_CONFIRM_REQUIRED" -> "开启「完全信任」需要二次确认"
            "MESH_HOPS_EXCEEDED" -> "转发层数超过上限（最多 3 跳），消息未送达"
            "MESH_LOOP_DETECTED" -> "检测到 Bot 之间的消息回环，已拦截"
            "MESH_BUSY" -> "这个 Bot 手上的消息太多了，请稍后再试"
            "ACP_PROMPT_REQUIRED" -> "消息不能为空"
            "ACP_HOST_UNAVAILABLE" -> "电脑端 CC-Panes 未运行"
            else -> null
        }
    }
}

/** 极薄的 JSON over HTTP：复用 [APIClient] 的地址、鉴权（Bearer / Cookie）与 DirectRoute。 */
class ContactsHTTP(val api: APIClient) {
    suspend fun get(path: String): JsonElement = send("GET", path, null)

    suspend fun send(method: String, path: String, body: JsonElement?): JsonElement {
        val response = try {
            api.raw(method, path, body = body?.toString(), timeout = if (method == "GET") 8.seconds else 30.seconds)
        } catch (e: APIError.Network) {
            throw ContactsHTTPError.Network(e.detail)
        }
        return decode(response.status, response.body)
    }

    companion object {
        /** 状态码 + 响应体 → 值或 [ContactsHTTPError]。错误体按 `{code,message}` 或 `{error}` 宽松解析。 */
        fun decode(status: Int, body: String): JsonElement {
            val value = parseJson(body) ?: JsonNull
            return when (status) {
                in 200..299 -> value
                401 -> throw ContactsHTTPError.Unauthorized()
                else -> throw ContactsHTTPError.Status(
                    status, code = value["code"].string ?: value["error"].string, detail = value["message"].string ?: "",
                )
            }
        }
    }
}

// endregion
