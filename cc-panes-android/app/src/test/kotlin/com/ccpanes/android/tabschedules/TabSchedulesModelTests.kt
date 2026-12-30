package com.ccpanes.android.tabschedules

import com.ccpanes.core.APIClient
import com.ccpanes.core.APIError
import com.ccpanes.core.CookieStore
import com.ccpanes.core.CoreJson
import java.time.Instant
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import mockwebserver3.MockResponse
import mockwebserver3.MockWebServer
import mockwebserver3.RecordedRequest
import org.junit.After
import org.junit.Before
import org.junit.Test

/** 接口往返与状态模型：路径、请求体、旧版 404 隐藏、只读 403、写操作。 */
class TabSchedulesModelTests {
    private val server = MockWebServer()
    private var clock = Instant.parse("2026-12-30T00:00:00Z")

    @Before
    fun start() = server.start()

    @After
    fun stop() = server.close()

    private fun enqueue(code: Int, body: String) = server.enqueue(MockResponse.Builder().code(code).body(body).build())

    private fun test(body: suspend (TabSchedulesModel) -> Unit) = runBlocking<Unit> {
        body(TabSchedulesModel(this, APIClient(server.url("/"), cookies = CookieStore())) { clock })
    }

    private fun item(id: String, tabId: String = "tab-1", extra: String = "\"active\":true") =
        """{"id":"$id","tabId":"$tabId","prompt":"p","rule":{"kind":"interval","every":30,"unit":"minutes","days":[]},$extra}"""

    private fun RecordedRequest.line() = "$method $target"

    private fun RecordedRequest.json(): JsonObject = CoreJson.parseToJsonElement(assertNotNull(body).utf8()).jsonObject

    private val target = TabScheduleTarget(
        TabScheduleTarget.TERMINAL, tabId = "tab-1", sessionId = "s1", title = "修 bug", paneId = "leaf-2", projectPath = "/x", cliTool = "claude",
    )

    @Test
    fun testOldComputerHidesEntriesWithoutError() = test { model ->
        assertFalse(model.available, "还没问过之前不显示入口")
        enqueue(404, "Not Found")
        model.reload()
        assertFalse(model.available)
        assertNull(model.loadError)
        assertNull(model.actionError)
        // 旧版电脑 5 分钟内不再问；重新连上（可能升级了）立即再问
        clock = clock.plusSeconds(60)
        model.reloadIfDue()
        assertEquals(1, server.requestCount)
        enqueue(200, "[]")
        model.markDue()
        model.reloadIfDue()
        assertTrue(model.available)
    }

    @Test
    fun testContractNotFoundIsNotUnsupported() {
        assertTrue(TabScheduleError(404, null, "").isUnsupported)
        assertFalse(TabScheduleError(404, "TAB_NOT_FOUND", "").isUnsupported)
        assertFalse(TabScheduleError(500, null, "").isUnsupported)
    }

    @Test
    fun testTransientFailureKeepsListAndEntries() = test { model ->
        enqueue(200, "[${item("a")},${item("b", tabId = "tab-2")},${item("c", extra = "\"active\":false,\"enabled\":false")}]")
        model.reload()
        enqueue(500, "boom")
        model.reload()
        assertTrue(model.available)
        assertNotNull(model.loadError)
        assertEquals(listOf("a", "c"), model.of(target).map { it.id })
        assertEquals(listOf("a"), model.active(target).map { it.id }, "暂停的不标时钟、不进关闭提醒")
    }

    @Test
    fun testReloadIsThrottled() = test { model ->
        enqueue(200, "[]")
        model.reloadIfDue()
        clock = clock.plusSeconds(5)
        model.reloadIfDue()
        assertEquals(1, server.requestCount)
        enqueue(200, "[]")
        clock = clock.plusSeconds(15)
        model.reloadIfDue()
        assertEquals(2, server.requestCount)
    }

    @Test
    fun testCreateSendsTargetRuleAndOptions() = test { model ->
        enqueue(200, item("new"))
        assertTrue(model.save(TabScheduleDraft(prompt = " 继续 ", name = ""), target))
        assertEquals(listOf("new"), model.schedules.map { it.id })
        val request = server.takeRequest()
        assertEquals("POST /api/tab-schedules", request.line())
        assertEquals(
            CoreJson.parseToJsonElement(
                """{"tabId":"tab-1","sessionId":"s1","tabTitle":"修 bug","tabKind":"terminal","paneId":"leaf-2","projectPath":"/x",
                "cliTool":"claude","prompt":"继续","rule":{"kind":"interval","every":30,"unit":"minutes","days":[]},
                "options":{"missed":"catch_up","overlap":"skip"}}""",
            ),
            request.json(),
        )
    }

    @Test
    fun testUpdateLeavesTargetAndEnabledOut() = test { model ->
        enqueue(200, item("a"))
        val draft = TabScheduleDraft(id = "a", prompt = "p", kind = TabScheduleKind.Daily, windowOn = true, maxRuns = "3", overlap = "queue")
        assertTrue(model.save(draft, target))
        val request = server.takeRequest()
        assertEquals("PUT /api/tab-schedules/a", request.line())
        assertEquals(
            CoreJson.parseToJsonElement(
                """{"prompt":"p","rule":{"kind":"daily","times":["09:00"]},
                "options":{"window":{"start":"09:00","end":"18:00"},"maxRuns":3,"missed":"catch_up","overlap":"queue"}}""",
            ),
            request.json(),
        )
    }

    @Test
    fun testPauseRunPreviewAndDeleteRoutes() = test { model ->
        enqueue(200, "[${item("a")}]")
        model.reload()
        server.takeRequest()
        enqueue(200, item("a", extra = "\"active\":false,\"enabled\":false"))
        assertTrue(model.setEnabled(model.schedules[0], false))
        val pause = server.takeRequest()
        assertEquals("POST /api/tab-schedules/a/enabled", pause.line())
        assertEquals("""{"enabled":false}""", pause.body?.utf8())
        assertFalse(model.schedules.single().enabled)

        enqueue(200, item("a", extra = "\"runRequestedAt\":\"2026-12-30T00:00:00Z\""))
        assertTrue(model.runNow("a"))
        assertEquals("POST /api/tab-schedules/a/run", server.takeRequest().line())
        assertNotNull(model.schedules.single().runRequestedAt)

        enqueue(200, """{"summary":"每 30 分钟","next":["2026-12-30T00:30:00.000Z"]}""")
        assertEquals(1, model.preview(TabScheduleDraft()).next.size)
        val preview = server.takeRequest()
        assertEquals("POST /api/tab-schedules/preview", preview.line())
        assertEquals(setOf("rule", "options", "count"), preview.json().keys)

        enqueue(200, """{"ok":true}""")
        assertTrue(model.delete("a"))
        assertEquals("DELETE /api/tab-schedules/a", server.takeRequest().line())
        assertTrue(model.schedules.isEmpty())
    }

    @Test
    fun testDeleteOfMissingScheduleCountsAsDone() = test { model ->
        enqueue(200, "[${item("a")}]")
        model.reload()
        enqueue(404, """{"code":"TAB_SCHEDULE_NOT_FOUND","message":"gone"}""")
        assertTrue(model.delete("a"))
        assertTrue(model.schedules.isEmpty())
        assertNull(model.actionError)
        assertTrue(model.available)
    }

    @Test
    fun testReadOnlyGivesReadableMessage() = test { model ->
        enqueue(403, """{"code":"READ_ONLY","message":"Remote read-only mode is enabled; write operations are not allowed"}""")
        assertFalse(model.save(TabScheduleDraft(prompt = "p"), target))
        assertFalse(model.saving)
        val error = assertNotNull(model.actionError)
        assertTrue(TabScheduleText(zh = true).describe(error).startsWith("电脑开启了远程只读，不能修改定时任务"))
        assertTrue(TabScheduleText(zh = false).describe(error).startsWith("This computer is read-only"))
        model.clearActionError()
        assertNull(model.actionError)
    }

    @Test
    fun testServerErrorsAreExplained() = test { model ->
        val zh = TabScheduleText(zh = true)
        enqueue(400, """{"code":"WORKBENCH_SCHEDULE_INVALID","message":"cron 无效"}""")
        assertFalse(model.save(TabScheduleDraft(prompt = "p"), target))
        assertEquals("设置有问题：cron 无效", zh.describe(assertNotNull(model.actionError)))
        enqueue(404, """{"code":"TAB_NOT_FOUND","message":"x"}""")
        assertFalse(model.save(TabScheduleDraft(prompt = "p"), target.copy(tabId = null)))
        assertEquals("电脑上找不到这个会话的标签，暂时不能加定时任务。", zh.describe(assertNotNull(model.actionError)))
        enqueue(401, "")
        assertFalse(model.runNow("a"))
        assertIs<APIError.Unauthorized>(model.actionError)
    }
}
