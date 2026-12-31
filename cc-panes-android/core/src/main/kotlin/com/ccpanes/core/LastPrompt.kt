package com.ccpanes.core

/**
 * 会话列表的副标题：用户最后发给这个会话的一句话。
 * 电脑端给（`/api/sessions`、`/api/acp/chats` 的 `lastPrompt`）；旧版电脑端没有，各行照旧显示原来的副标题。
 */
object LastPrompt {
    /** 「你：…」，换行压成一行；没有、或和标题是同一句时为 null。 */
    fun line(prompt: String?, title: String): String? {
        val text = oneLine(prompt.orEmpty())
        return if (text.isEmpty() || text == oneLine(title)) null else "你：$text"
    }

    private fun oneLine(text: String): String = text.split(whitespace).filter { it.isNotEmpty() }.joinToString(" ")

    private val whitespace = Regex("\\s+")
}
