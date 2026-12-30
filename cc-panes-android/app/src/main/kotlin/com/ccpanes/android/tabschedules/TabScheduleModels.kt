@file:OptIn(ExperimentalSerializationApi::class)

package com.ccpanes.android.tabschedules

import com.ccpanes.chat.ChatRoute
import com.ccpanes.core.APIClient
import com.ccpanes.core.APIError
import com.ccpanes.core.CoreJson
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.nonEmpty
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

// 标签定时任务的数据形态与接口（docs/127，`/api/tab-schedules*`）。

/** 规则：`kind` 决定用哪些字段（见 docs/127 §2）。星期 0 = 周日 … 6 = 周六，时间都是电脑的本地时间。 */
@Serializable
data class TabScheduleRule(
    val kind: String = "",
    val every: Int? = null,
    /** minutes | hours */
    val unit: String? = null,
    val days: List<Int>? = null,
    val times: List<String>? = null,
    val day: Int? = null,
    /** `YYYY-MM-DDTHH:MM`（电脑本地时间）或 RFC 3339。 */
    val at: String? = null,
    val expr: String? = null,
)

@Serializable
data class TabScheduleWindow(val start: String, val end: String)

@Serializable
data class TabScheduleOptions(
    val window: TabScheduleWindow? = null,
    val startDate: String? = null,
    val endDate: String? = null,
    val maxRuns: Int? = null,
    /** catch_up | skip */
    @EncodeDefault val missed: String = "catch_up",
    /** skip | queue */
    @EncodeDefault val overlap: String = "skip",
)

@Serializable
data class TabScheduleRun(
    val id: String = "",
    val scheduledFor: String? = null,
    val firedAt: String? = null,
    /** pending | sent | queued | skipped_busy | missed | failed */
    val status: String = "",
    val detail: String? = null,
    /** schedule | catch_up | manual */
    val trigger: String = "schedule",
)

@Serializable
data class TabSchedule(
    val id: String,
    val tabId: String = "",
    val tabTitle: String? = null,
    val tabKind: String = TabScheduleTarget.TERMINAL,
    /** 分屏标签里指定的那一格；null = 标签的活动格。 */
    val paneId: String? = null,
    val sessionId: String? = null,
    val cliTool: String? = null,
    val name: String? = null,
    val prompt: String = "",
    val rule: TabScheduleRule = TabScheduleRule(),
    val options: TabScheduleOptions = TabScheduleOptions(),
    /** false = 已暂停。 */
    val enabled: Boolean = true,
    /** null = 不会再触发。 */
    val nextRunAt: String? = null,
    val queuedFor: String? = null,
    val runRequestedAt: String? = null,
    /** 非空 = 标签已关闭，定时停着。 */
    val closedAt: String? = null,
    /** 还会触发。 */
    val active: Boolean = false,
    /** 电脑给的中文摘要；只在规则种类不认识时用。 */
    val summary: String = "",
    val recentRuns: List<TabScheduleRun> = emptyList(),
) {
    val title: String get() = nonEmpty(name) ?: prompt.trim().lineSequence().first()
}

/** 新建 / 修改的请求体。修改时不带目标标签的字段，`enabled` 不给则保持原样。 */
@Serializable
data class SetTabScheduleRequest(
    val tabId: String? = null,
    val sessionId: String? = null,
    val tabTitle: String? = null,
    val tabKind: String? = null,
    val paneId: String? = null,
    val projectPath: String? = null,
    val cliTool: String? = null,
    val name: String? = null,
    val prompt: String,
    val rule: TabScheduleRule,
    @EncodeDefault val options: TabScheduleOptions = TabScheduleOptions(),
    val enabled: Boolean? = null,
)

/** `next` 是 UTC 的 RFC 3339 时刻。 */
@Serializable
data class TabSchedulePreview(val summary: String = "", val next: List<String> = emptyList())

/** 定时挂在哪个终端 / 对话上。标签 id 已知时按标签认，否则按会话 id。 */
data class TabScheduleTarget(
    val kind: String,
    val tabId: String?,
    val sessionId: String?,
    val title: String,
    /** 只有分屏标签才有。 */
    val paneId: String? = null,
    val projectPath: String? = null,
    val cliTool: String? = null,
    /** 纯 shell：到点的内容当命令执行。 */
    val isShell: Boolean = false,
) {
    val isChat: Boolean get() = kind == AGENT_CHAT

    /** 这条定时是不是挂在这里：标签级的（没指定格）对它的每一格都算。 */
    fun owns(schedule: TabSchedule): Boolean {
        if (tabId == null) return sessionId != null && schedule.sessionId == sessionId
        if (schedule.tabId != tabId) return false
        return paneId == null || schedule.paneId == null || schedule.paneId == paneId
    }

    companion object {
        const val TERMINAL = "terminal"
        const val AGENT_CHAT = "agentChat"

        fun of(card: MirrorCard): TabScheduleTarget {
            val chat = card.chat
            if (chat != null) return chat(chat.chatId, card.title, chat.engineId, card.projectPath)
            val cli = nonEmpty(card.cliTool)?.takeIf { it != "none" }
            return TabScheduleTarget(
                kind = TERMINAL, tabId = nonEmpty(card.tab?.tabId), sessionId = card.sessionId, title = card.title,
                paneId = card.tab?.splitPaneId, projectPath = nonEmpty(card.projectPath), cliTool = cli, isShell = cli == null,
            )
        }

        /** 对话标签的 id 就是 chatId。 */
        fun chat(chatId: String, title: String, engineId: String?, cwd: String? = null): TabScheduleTarget = TabScheduleTarget(
            kind = AGENT_CHAT, tabId = chatId, sessionId = null, title = title,
            projectPath = nonEmpty(cwd), cliTool = nonEmpty(engineId),
        )

        fun chat(route: ChatRoute): TabScheduleTarget = chat(route.chatId, route.title, route.engineId)

        /** 终端页：布局镜像里有这个会话就按它的标签，否则只有会话 id（此时不知道是不是纯 shell）。 */
        fun terminal(sessionId: String, title: String, cards: List<MirrorCard>): TabScheduleTarget =
            cards.firstOrNull { !it.isAgentChat && it.sessionId == sessionId }?.let(::of)
                ?: TabScheduleTarget(TERMINAL, tabId = null, sessionId = sessionId, title = title)
    }
}

/** 接口返回的错误，保留机器可读的 `code`（[APIError] 不带）。 */
class TabScheduleError(val status: Int, val code: String?, detail: String) :
    Exception(detail.ifEmpty { "HTTP $status" }) {
    /** 旧版电脑端没有这些路由：404 且没有契约里的 code。 */
    val isUnsupported: Boolean get() = status == 404 && code !in notFoundCodes

    companion object {
        const val NOT_FOUND = "TAB_SCHEDULE_NOT_FOUND"
        const val TAB_NOT_FOUND = "TAB_NOT_FOUND"
        private val notFoundCodes = setOf(NOT_FOUND, TAB_NOT_FOUND)
    }
}

private const val BASE = "/api/tab-schedules"

suspend fun APIClient.tabSchedules(): List<TabSchedule> = tabScheduleCall("GET", BASE)

suspend fun APIClient.createTabSchedule(request: SetTabScheduleRequest): TabSchedule =
    tabScheduleCall("POST", BASE, CoreJson.encodeToString(request))

suspend fun APIClient.updateTabSchedule(id: String, request: SetTabScheduleRequest): TabSchedule =
    tabScheduleCall("PUT", "$BASE/$id", CoreJson.encodeToString(request))

suspend fun APIClient.setTabScheduleEnabled(id: String, enabled: Boolean): TabSchedule =
    tabScheduleCall("POST", "$BASE/$id/enabled", CoreJson.encodeToString(EnabledBody(enabled)))

/** 只是登记，电脑下一跳（约 10 秒内）执行。 */
suspend fun APIClient.runTabSchedule(id: String): TabSchedule = tabScheduleCall("POST", "$BASE/$id/run", "{}")

suspend fun APIClient.deleteTabSchedule(id: String) {
    tabScheduleRaw("DELETE", "$BASE/$id", null)
}

suspend fun APIClient.previewTabSchedule(rule: TabScheduleRule, options: TabScheduleOptions, count: Int = 3): TabSchedulePreview =
    tabScheduleCall("POST", "$BASE/preview", CoreJson.encodeToString(PreviewBody(rule, options, count)))

@Serializable
private data class EnabledBody(val enabled: Boolean)

@Serializable
private data class PreviewBody(val rule: TabScheduleRule, val options: TabScheduleOptions, val count: Int)

private suspend inline fun <reified T> APIClient.tabScheduleCall(method: String, path: String, body: String? = null): T {
    val text = tabScheduleRaw(method, path, body)
    return try {
        CoreJson.decodeFromString<T>(text)
    } catch (e: SerializationException) {
        throw APIError.Decoding(e.message.orEmpty())
    }
}

private suspend fun APIClient.tabScheduleRaw(method: String, path: String, body: String?): String {
    val response = raw(method, path, body = body)
    if (response.status in 200..299) return response.body
    if (response.status == 401) throw unauthorizedError()
    val fields = runCatching { CoreJson.parseToJsonElement(response.body) }.getOrNull() as? JsonObject
    val code = (fields?.get("code") as? JsonPrimitive)?.takeIf { it.isString }?.content
    throw TabScheduleError(response.status, code, APIClient.errorMessage(response.body))
}
