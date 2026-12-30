package com.ccpanes.android.tabschedules

import com.ccpanes.chat.ChatRoute
import com.ccpanes.core.CoreJson
import com.ccpanes.core.LayoutTabMeta
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.MirrorChat
import com.ccpanes.core.SessionInfo
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZoneOffset
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import org.junit.Test

/** 解码、规则 ↔ 草稿、摘要、目标匹配、关闭提醒（都是纯函数）。 */
class TabScheduleRulesTests {
    private val text = TabScheduleText
    private val today = LocalDate.of(2026, 12, 30)
    private val now = Instant.parse("2026-12-30T01:00:00Z")
    private val shanghai = ZoneId.of("Asia/Shanghai")

    private val contractJson = """{
        "id":"ts-1","tabId":"tab-1","tabTitle":"修 bug","tabKind":"terminal","paneId":null,"sessionId":"s1",
        "projectPath":"/x","cliTool":"claude","name":null,"prompt":"继续检查 CI",
        "rule":{"kind":"interval","every":30,"unit":"minutes","days":[]},
        "options":{"window":null,"startDate":null,"endDate":null,"maxRuns":null,"missed":"catch_up","overlap":"skip"},
        "enabled":true,"nextRunAt":"2026-12-30T10:00:00.000Z","queuedFor":null,"runRequestedAt":null,"lastRunAt":null,
        "runCount":0,"closedAt":null,"createdBy":"user","createdAt":"x","updatedAt":"x","active":true,"summary":"每 30 分钟",
        "futureField":{"a":1},
        "recentRuns":[{"id":"r1","scheduleId":"ts-1","tabId":"tab-1","scheduledFor":"2026-12-30T00:30:00.000Z",
            "firedAt":"2026-12-30T00:30:02.000Z","status":"failed","detail":"标签没打开","trigger":"schedule"}]
    }"""

    private fun decode(json: String): TabSchedule = CoreJson.decodeFromString(json)

    private fun schedule(rule: TabScheduleRule, options: TabScheduleOptions = TabScheduleOptions()) =
        TabSchedule(id = "ts", prompt = "p", rule = rule, options = options)

    @Test
    fun testDecodesContractExample() {
        val schedule = decode(contractJson)
        assertEquals("tab-1", schedule.tabId)
        assertEquals(TabScheduleRule("interval", every = 30, unit = "minutes", days = emptyList()), schedule.rule)
        assertEquals(TabScheduleOptions(), schedule.options)
        assertTrue(schedule.active)
        assertNull(schedule.closedAt)
        assertEquals("继续检查 CI", schedule.title)
        assertEquals("上次 失败 · 今天 08:30：标签没打开", text.lastRun(schedule.recentRuns.single(), now, shanghai))
    }

    @Test
    fun testDraftRoundTripsEveryRuleKind() {
        val options = TabScheduleOptions(
            window = TabScheduleWindow("22:00", "06:00"), startDate = "2027-01-01", endDate = "2027-02-01", maxRuns = 5,
            missed = "skip", overlap = "queue",
        )
        val rules = mapOf(
            TabScheduleRule("interval", every = 2, unit = "hours", days = listOf(0, 6)) to TabScheduleKind.Interval,
            TabScheduleRule("daily", times = listOf("09:00", "18:30")) to TabScheduleKind.Daily,
            TabScheduleRule("weekly", days = listOf(1, 2, 3, 4, 5), times = listOf("09:00")) to TabScheduleKind.Workdays,
            TabScheduleRule("weekly", days = listOf(0, 3), times = listOf("09:00")) to TabScheduleKind.Weekly,
            TabScheduleRule("monthly", day = 31, times = listOf("09:00")) to TabScheduleKind.Monthly,
            TabScheduleRule("cron", expr = "*/20 * * * *") to TabScheduleKind.Cron,
        )
        for ((rule, kind) in rules) {
            val draft = assertNotNull(TabScheduleDraft.of(schedule(rule, options), today))
            assertEquals(kind, draft.kind)
            assertEquals(rule, draft.rule)
            assertEquals(options, draft.options, "整条替换：没改过的选项不能丢")
            assertTrue(draft.hasExtraOptions && draft.canSave)
        }
        assertNull(TabScheduleDraft.of(schedule(TabScheduleRule("lunar")), today), "认不出的规则不给编辑")
    }

    @Test
    fun testOnceKeepsServerInstantAndDropsWindowOptions() {
        val at = "2027-01-02T01:00:00Z"
        val draft = assertNotNull(TabScheduleDraft.of(schedule(TabScheduleRule("once", at = at)), today))
        assertEquals(at, draft.rule.at, "带时区的时刻没改过就原样存回")
        assertEquals("2027-01-02T09:00", localDateTimeText(assertNotNull(parseOnceAt(at, shanghai))))
        assertEquals("2027-01-02T09:00", localDateTimeText(assertNotNull(parseOnceAt("2027-01-02T09:00", ZoneOffset.UTC))), "不带时区的不换算")
        val once = TabScheduleDraft.new(today).copy(kind = TabScheduleKind.Once, windowOn = true, endDate = "2027-01-01", maxRuns = "3")
        assertEquals(TabScheduleRule("once", at = "2026-12-31T09:00"), once.rule)
        assertEquals(TabScheduleOptions(), once.options)
    }

    @Test
    fun testDraftValidation() {
        val draft = TabScheduleDraft(prompt = "go")
        assertTrue(draft.canSave)
        assertFalse(draft.copy(prompt = "  ").canSave)
        assertFalse(draft.copy(every = "").canSave)
        assertFalse(draft.copy(every = "0").canSave)
        assertFalse(draft.copy(kind = TabScheduleKind.Weekly, days = emptySet()).canSave)
        assertFalse(draft.copy(maxRuns = "0").canSave)
        assertFalse(draft.copy(kind = TabScheduleKind.Cron, cron = " ").canSave)
        assertEquals(listOf("08:00", "09:00"), draft.copy(kind = TabScheduleKind.Daily, times = listOf("09:00", "08:00", "09:00")).rule.times)
    }

    @Test
    fun testSummary() {
        val interval = TabScheduleRule("interval", every = 30, unit = "minutes", days = emptyList())
        assertEquals("每 30 分钟", text.summary(interval, TabScheduleOptions()))
        val options = TabScheduleOptions(window = TabScheduleWindow("09:00", "18:00"), endDate = "2027-02-01", maxRuns = 5)
        val workdays = interval.copy(days = listOf(5, 4, 3, 2, 1))
        assertEquals("工作日 每 30 分钟 · 09:00–18:00 · 至 2027-02-01 · 最多 5 次", text.summary(workdays, options))
        assertEquals("每天 09:00、18:00", text.summary(TabScheduleRule("daily", times = listOf("18:00", "09:00")), TabScheduleOptions()))
        assertEquals("周一、周三 09:00", text.summary(TabScheduleRule("weekly", days = listOf(3, 1), times = listOf("09:00")), TabScheduleOptions()))
        assertEquals("每月 3 日 09:00", text.summary(TabScheduleRule("monthly", day = 3, times = listOf("09:00")), TabScheduleOptions()))
        assertEquals("仅一次 2027-01-02 09:00", text.summary(TabScheduleRule("once", at = "2027-01-02T01:00:00Z"), TabScheduleOptions(), zone = shanghai))
        assertEquals("电脑给的摘要", text.summary(schedule(TabScheduleRule("lunar")).copy(summary = "电脑给的摘要")))
    }

    @Test
    fun testStateLine() {
        val base = decode(contractJson)
        assertEquals("下次 今天 18:00", text.state(base, now, shanghai))
        assertEquals("下次 1月4日 周一 09:00", text.state(base.copy(nextRunAt = "2027-01-04T01:00:00Z"), now, shanghai))
        assertEquals("已暂停", text.state(base.copy(enabled = false), now, shanghai))
        assertEquals("标签已关闭，重新打开后恢复", text.state(base.copy(enabled = false, closedAt = "2026-12-30T00:00:00Z"), now, shanghai))
        assertEquals("不会再触发", text.state(base.copy(nextRunAt = null), now, shanghai))
        assertEquals("排队中，空闲后发送", text.state(base.copy(queuedFor = "2026-12-30T00:00:00Z"), now, shanghai))
    }

    @Test
    fun testEndWarningListsEachActiveSchedule() {
        val tab = TabScheduleTarget(TabScheduleTarget.TERMINAL, "tab-1", "s1", "t")
        assertNull(text.endWarning(tab, emptyList()), "没有定时就不加提醒")
        val a = decode(contractJson)
        val b = a.copy(id = "b", name = "日报", rule = TabScheduleRule("daily", times = listOf("18:00")))
        assertEquals(
            "这里有 2 个定时任务，关闭后会停下：\n• 继续检查 CI（每 30 分钟，下次 今天 18:00）\n• 日报（每天 18:00，下次 今天 18:00）\n" +
                "在电脑上重新打开这个标签后会恢复。",
            text.endWarning(tab, listOf(a, b), now, shanghai),
        )
    }

    @Test
    fun testEndWarningDependsOnWhetherTheTabCloses() {
        val a = decode(contractJson)
        val tab = TabScheduleTarget(TabScheduleTarget.TERMINAL, "tab-1", "s1", "t")
        val line = "\n• 继续检查 CI（每 30 分钟，下次 今天 18:00）"
        val pane = tab.copy(paneId = "left")
        assertEquals("这个标签有 1 个定时任务。只关这一格，它们会继续，整个标签关掉才停：$line", text.endWarning(pane, listOf(a), now, shanghai))
        assertEquals(
            "这个标签有 1 个定时任务。只关这一格，它们会继续，整个标签关掉才停：$line\n其中指定发到这一格的，这一格关掉后到点会失败。",
            text.endWarning(pane, listOf(a.copy(paneId = "left")), now, shanghai),
        )
        val stops = "这里有 1 个定时任务，关闭后会停下：$line\n在电脑上重新打开这个标签后会恢复。"
        assertEquals(stops, text.endWarning(TabScheduleTarget.chat("tab-1", "t", "claude"), listOf(a), now, shanghai))
        assertEquals(
            "这里有 1 个定时任务，如果标签也随之关闭，它们会停下：$line\n在电脑上重新打开这个标签后会恢复。",
            text.endWarning(tab.copy(tabId = null), listOf(a), now, shanghai),
        )
    }

    @Test
    fun testTargetPrefersTabIdAndDetectsShell() {
        val info = SessionInfo(sessionId = "s1", status = "idle")
        val card = MirrorCard("s1", "修 bug", info, cliTool = "claude", tab = LayoutTabMeta("tab-1"))
        val target = TabScheduleTarget.terminal("s1", "会话", listOf(card))
        assertEquals("tab-1", target.tabId)
        assertEquals("修 bug", target.title)
        assertFalse(target.isShell)
        assertEquals("到点发送的话", text.prompt(target))
        val shell = TabScheduleTarget.of(card.copy(cliTool = "none"))
        assertTrue(shell.isShell)
        assertNull(shell.cliTool)
        assertEquals("要执行的命令", text.prompt(shell))
        val unknown = TabScheduleTarget.terminal("s9", "会话", listOf(card))
        assertNull(unknown.tabId)
        assertEquals("s9", unknown.sessionId)
        assertFalse(unknown.isShell, "镜像里没有的会话不猜是 shell")
        val chat = TabScheduleTarget.of(card.copy(chat = MirrorChat("c1", "codex", MirrorChat.Liveness.Live)))
        assertEquals("c1" to TabScheduleTarget.AGENT_CHAT, chat.tabId to chat.kind)
        assertEquals("c2", TabScheduleTarget.chat(ChatRoute("c2", "t", "claude")).tabId)
    }

    @Test
    fun testTargetOwnership() {
        val s = decode(contractJson)
        val tab = TabScheduleTarget(TabScheduleTarget.TERMINAL, "tab-1", "s-new", "t")
        assertTrue(tab.owns(s), "会话换了 id，标签没变")
        assertFalse(tab.copy(tabId = "tab-2", sessionId = "s1").owns(s), "知道标签就只认标签")
        assertTrue(tab.copy(tabId = null, sessionId = "s1").owns(s))
        assertFalse(tab.copy(tabId = null, sessionId = null).owns(s.copy(sessionId = null)))
        val left = tab.copy(paneId = "left")
        assertTrue(left.owns(s), "没指定格的定时算在每一格上")
        assertTrue(left.owns(s.copy(paneId = "left")))
        assertFalse(left.owns(s.copy(paneId = "right")))
    }
}
