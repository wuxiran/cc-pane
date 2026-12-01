package com.ccpanes.chat

import com.ccpanes.core.AcpChatPhase
import kotlin.test.fail
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeoutOrNull

/** 事件构造辅助：按递增 seq 生成帧。 */
class EventFactory {
    var seq = 0

    fun event(kind: String, payload: Map<String, Any?>): AcpEvent {
        seq += 1
        return AcpEvent(seq = seq, kind = kind, payload = jsonOf(payload))
    }

    fun update(fields: Map<String, Any?>): AcpEvent = event("update", mapOf("sessionId" to "s", "update" to fields))

    fun chunk(text: String, thought: Boolean = false, parent: String? = null): AcpEvent {
        val fields = mutableMapOf<String, Any?>(
            "sessionUpdate" to if (thought) "agent_thought_chunk" else "agent_message_chunk",
            "content" to mapOf("type" to "text", "text" to text),
        )
        if (parent != null) fields["_meta"] = mapOf("claudeCode" to mapOf("parentToolUseId" to parent))
        return update(fields)
    }

    fun state(phase: String, error: String? = null): AcpEvent {
        val payload = mutableMapOf<String, Any?>("chatId" to "c", "engineId" to "claude", "phase" to phase)
        if (error != null) payload["error"] = error
        return event("state", payload)
    }
}

fun AcpChatState.kinds(): List<ChatItemKind> = items.map { it.kind }

fun userChunk(text: String): Map<String, Any?> =
    mapOf("sessionUpdate" to "user_message_chunk", "content" to mapOf("type" to "text", "text" to text))

val AcpChatSession.isLiveAndReady: Boolean
    get() = link == AcpChatSession.Link.Live && state.phase == AcpChatPhase.Ready

/** 轮询等待条件成立（真实时间；mock 后端跑在后台线程）。 */
suspend fun waitUntil(timeout: Duration = 8.seconds, condition: () -> Boolean) {
    withTimeoutOrNull(timeout) {
        while (!condition()) delay(20)
    } ?: fail("等待超时")
}
