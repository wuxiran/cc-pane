package com.ccpanes.core

import kotlin.test.assertEquals
import kotlin.test.assertNull
import org.junit.Test

/** 会话列表副标题「你：…」：归一、和标题重复时不显示、旧版电脑端没有这个字段（iOS `LastPromptTests`）。 */
class LastPromptTests {
    @Test
    fun lineCollapsesBreaksAndSkipsTitle() {
        assertEquals("你：修登录 顺便补测试", LastPrompt.line(" 修登录\n\n  顺便补测试 ", "api"))
        assertNull(LastPrompt.line("修 登录", "修\n登录"), "和标题是同一句")
        assertNull(LastPrompt.line(" \n", "api"))
        assertNull(LastPrompt.line(null, "api"))
    }

    @Test
    fun olderComputersWithoutTheFieldStillDecode() {
        fun session(json: String) = CoreJson.decodeFromString(SessionInfo.serializer(), json)
        fun chat(json: String) = CoreJson.decodeFromString(AcpChatSummary.serializer(), json)
        assertNull(session("""{"sessionId":"s","status":"idle"}""").lastPrompt)
        assertEquals("修登录", session("""{"sessionId":"s","status":"idle","lastPrompt":"修登录"}""").lastPrompt)
        assertNull(chat("""{"chatId":"c","engineId":"claude"}""").lastPromptLine)
        assertEquals("你：继续", chat("""{"chatId":"c","engineId":"claude","lastPrompt":"继续"}""").lastPromptLine)
    }

    @Test
    fun cardUsesItsOwnTitleForTheComparison() {
        val info = SessionInfo("s", "waitingInput", lastPrompt = "修登录")
        assertEquals("你：修登录", MirrorCard("s", "api (Claude)", info).lastPromptLine)
        assertNull(MirrorCard("s", "修登录 (Claude)", info).lastPromptLine)
        assertEquals(SessionPhase.Waiting, MirrorCard("s", "api", info).phase)
    }
}
