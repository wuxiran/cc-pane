package com.ccpanes.terminal

import com.ccpanes.core.CoreJson
import com.ccpanes.core.SocketConnection
import com.ccpanes.core.SocketFrame
import com.ccpanes.core.TerminalGeometry
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import okhttp3.Request

/** 服务端 → 客户端的终端帧（/ws/{sessionId} 文本 JSON）。 */
sealed interface TerminalEvent {
    /** WS 握手完成：连接已被证明可用，重连退避据此清零。 */
    data object Opened : TerminalEvent

    /** `geometry`：PTY 刚被 resize 成的网格（只在 resize 后第一批带；旧服务端不发）。 */
    data class Output(val data: String, val endSeq: Long?, val geometry: TerminalGeometry? = null) : TerminalEvent

    data class Exit(val code: Int?) : TerminalEvent
    data object Desync : TerminalEvent
    data object Closed : TerminalEvent
}

/**
 * /ws/{sessionId}：下行 output/exit/desync，上行 input/resize。
 * 连接与保活（握手 10s 超时 + 25s ping 心跳，失败按 closed 处理）由 `:core` 的 [SocketConnection] 负责。
 */
class TerminalSocket(request: Request) {
    private val connection = SocketConnection(request, category = "terminal-socket")

    /** 打开连接并返回事件流；流结束即连接关闭（最后一个事件恒为 [TerminalEvent.Closed]）。 */
    fun open(): Flow<TerminalEvent> = connection.open().mapNotNull { frame ->
        when (frame) {
            SocketFrame.Opened -> TerminalEvent.Opened
            is SocketFrame.Text -> parse(frame.text)
            is SocketFrame.Binary -> parse(frame.bytes.utf8())
            SocketFrame.Closed -> TerminalEvent.Closed
        }
    }

    fun sendInput(data: String) {
        send(buildJsonObject { put("type", "input"); put("data", data) })
    }

    fun sendResize(cols: Int, rows: Int) {
        send(buildJsonObject { put("type", "resize"); put("cols", cols); put("rows", rows) })
    }

    fun close() = connection.close()

    private fun send(payload: JsonObject) {
        connection.send(buildJsonObject {
            put("version", 1)
            put("requestId", java.util.UUID.randomUUID().toString())
            payload.forEach { (name, value) -> put(name, value) }
        }.toString())
    }

    companion object {
        private fun JsonObject.number(key: String): JsonPrimitive? =
            (this[key] as? JsonPrimitive)?.takeIf { !it.isString }

        fun parseGeometry(value: JsonElement?): TerminalGeometry? {
            val dict = value as? JsonObject ?: return null
            val cols = dict.number("cols")?.intOrNull ?: return null
            val rows = dict.number("rows")?.intOrNull ?: return null
            if (cols < 2 || rows < 1) return null
            return TerminalGeometry(cols = cols, rows = rows)
        }

        fun parse(text: String): TerminalEvent? {
            val obj = runCatching { CoreJson.parseToJsonElement(text) }.getOrNull() as? JsonObject ?: return null
            val type = (obj["type"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
            return when (type) {
                "output" -> TerminalEvent.Output(
                    data = (obj["data"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: "",
                    endSeq = obj.number("endSeq")?.longOrNull?.takeIf { it >= 0 },
                    geometry = parseGeometry(obj["geometry"]),
                )
                "exit" -> TerminalEvent.Exit(obj.number("exitCode")?.intOrNull)
                "killed", "sessionKilled" -> TerminalEvent.Exit(null)
                "desync" -> TerminalEvent.Desync
                else -> null
            }
        }
    }
}
