package com.ccpanes.core

import kotlinx.serialization.Serializable

/** `/api/session-index` 元素（桌面 `SessionIndexEntry` 的子集）：会话命名（CLI 标题 / 首条输入）+ 「最近」列表。 */
@Serializable
data class SessionIndexEntry(
    val sessionId: String,
    val cliTool: String = "",
    val cwd: String = "",
    val projectName: String = "",
    val workspaceName: String? = null,
    val firstPrompt: String = "",
    val title: String? = null,
    val lastSummary: String = "",
    val mtimeMs: Long = 0,
) {
    /** 会话标题：CLI 自带标题 > 首条输入第一行 > 最近进展第一行；都读不出为空串。 */
    val displayTitle: String
        get() {
            val own = title.orEmpty().trim()
            if (own.isNotEmpty()) return own
            val prompt = readableSessionLine(firstPrompt)
            return prompt.ifEmpty { readableSessionLine(lastSummary) }
        }
}

suspend fun APIClient.sessionIndex(limit: Int = 200): List<SessionIndexEntry> =
    get("/api/session-index", listOf("scope" to "all", "limit" to limit.toString()))

private val tagPattern = Regex("<[^>\n]*>?")
private val headingPattern = Regex("^#+\\s*")

/** 取第一行可读文字：去掉 `<…>` 标记与 Markdown 标题符号。 */
fun readableSessionLine(text: String?): String {
    if (text.isNullOrEmpty()) return ""
    val stripped = text.replace(tagPattern, " ")
    for (line in stripped.split("\r\n", "\n", "\r")) {
        val cleaned = line.replace(headingPattern, "").trim()
        if (cleaned.isNotEmpty()) return cleaned
    }
    return ""
}
