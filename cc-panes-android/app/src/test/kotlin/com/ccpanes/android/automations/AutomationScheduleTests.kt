package com.ccpanes.android.automations

import com.ccpanes.core.CoreJson
import java.time.ZoneId
import java.time.ZonedDateTime
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import org.junit.Test

/** 定时任务：cron 预设互转与桌面 `automationsCron.ts` 同口径；后端 JSON（含旧定义缺字段）能解码。 */
class AutomationScheduleTests {
    @Test
    fun testPresetsRoundTripThroughCron() {
        val cases = listOf(
            AutomationSchedule.daily("08:30") to "30 8 * * *",
            AutomationSchedule.weekdays("09:00") to "0 9 * * 1-5",
            AutomationSchedule.weekly(5, "17:30") to "30 17 * * 5",
            AutomationSchedule(AutomationSchedule.Preset.Hourly, "09:00", 1, "") to "0 * * * *",
        )
        for ((schedule, cron) in cases) {
            assertEquals(cron, schedule.cronExpression)
            assertEquals(schedule.preset, AutomationSchedule.parse(cron).preset, cron)
            assertEquals(cron, AutomationSchedule.parse(cron).cronExpression)
        }
    }

    @Test
    fun testUnknownCronFallsBackToCustom() {
        val parsed = AutomationSchedule.parse("*/5 * * * *")
        assertEquals(AutomationSchedule.Preset.Custom, parsed.preset)
        assertEquals("*/5 * * * *", parsed.cronExpression)
        assertEquals("*/5 * * * *", AutomationSchedule.describe("*/5 * * * *"))
        assertEquals(AutomationSchedule.Preset.Custom, AutomationSchedule.parse("0 9 * * 7").preset)
    }

    @Test
    fun testDescribeMatchesDesktopWording() {
        assertEquals("工作日 09:00", AutomationSchedule.describe("0 9 * * 1-5"))
        assertEquals("每周五 17:30", AutomationSchedule.describe("30 17 * * 5"))
        assertEquals("每小时", AutomationSchedule.describe("0 * * * *"))
    }

    @Test
    fun testNextRunUsesTodayTomorrow() {
        val zone = ZoneId.of("Asia/Shanghai")
        val now = ZonedDateTime.of(2026, 11, 29, 8, 0, 0, 0, zone).toInstant()
        assertEquals("今天 09:00", AutomationSchedule.describeNextRun(now.plusSeconds(3600).toEpochMilli(), now, zone))
        assertEquals("明天 08:00", AutomationSchedule.describeNextRun(now.plusSeconds(86_400).toEpochMilli(), now, zone))
        assertEquals("—", AutomationSchedule.describeNextRun(null, now, zone))
        // 更远：日期 + 星期（2026-12-02 是周三）
        assertEquals("12月2日 周三 08:00", AutomationSchedule.describeNextRun(now.plusSeconds(3 * 86_400).toEpochMilli(), now, zone))
        assertEquals("2026/11/29 08:00:00", AutomationSchedule.formatMillis(now.toEpochMilli(), zone))
    }

    @Test
    fun testDecodesLegacyDefinitionWithDefaults() {
        val json = """{"id":"a","name":"n","prompt":"p","cwd":"/x","engineId":"claude","schedule":"0 9 * * *"}"""
        val def = CoreJson.decodeFromString(AutomationDef.serializer(), json)
        assertTrue(def.enabled)
        assertEquals(10, def.graceMinutes)
        assertEquals(30, def.timeoutMinutes)
        assertNull(def.nextRunAt)
    }

    @Test
    fun testDraftKeepsCreatedAtAndTrims() {
        val draft = AutomationDraft(engineId = "claude", workspaceName = "", cwd = " /x ")
            .copy(name = " 巡检 ", prompt = "跑测试", createdAt = 42)
        assertTrue(draft.canSave)
        val def = draft.def
        assertEquals("巡检", def.name)
        assertEquals("/x", def.cwd)
        assertNull(def.workspaceName)
        assertEquals(42, def.createdAt)
        assertEquals("0 9 * * *", def.schedule)
    }

    /** Android 补充：请求体与 iOS 的 `Codable` 合成编码同口径——带默认值的字段照样发出，nil 字段省略。 */
    @Test
    fun testEncodesDefaultsAndOmitsNulls() {
        val def = AutomationDraft(engineId = "claude", cwd = "/x").copy(name = "n", prompt = "p").def
        val body: JsonObject = CoreJson.encodeToJsonElement(AutomationDef.serializer(), def).jsonObject
        assertEquals(JsonPrimitive(""), body["id"])
        assertEquals(JsonPrimitive(true), body["enabled"])
        assertEquals(JsonPrimitive(10), body["graceMinutes"])
        assertEquals(JsonPrimitive(30), body["timeoutMinutes"])
        assertEquals(JsonPrimitive(true), body["autoApprove"])
        assertTrue("workspaceName" !in body && "nextRunAt" !in body)
    }

    @Test
    fun testRunLabelsToneAndDuration() {
        val run = AutomationRun(id = "r", automationId = "a", scheduledFor = 0, startedAt = 1_000, finishedAt = 3_600, status = "failed")
        assertEquals("失败", run.label)
        assertEquals(AutomationRun.Tone.Danger, run.tone)
        assertEquals(3, run.durationSeconds)
        assertEquals("已跳过（上次未结束）", AutomationRun.label("skipped_overlap"))
        assertNull(run.copy(finishedAt = null).durationSeconds)
    }
}

class AutomationListTests {
    private fun def(name: String, enabled: Boolean, prompt: String = "p") =
        AutomationDef(id = name, name = name, prompt = prompt, cwd = "/x", engineId = "claude", schedule = "0 9 * * *", enabled = enabled)

    @Test
    fun testGroupsSplitByEnabledAndFilter() {
        val defs = listOf(def("巡检", true), def("周报", false, prompt = "Weekly Report"), def("站会", true))
        assertEquals(listOf("已开启" to listOf("巡检", "站会"), "已暂停" to listOf("周报")),
            automationGroups(defs, "").map { it.first to it.second.map { d -> d.name } })
        assertEquals(listOf("已暂停" to listOf("周报")),
            automationGroups(defs, " report ").map { it.first to it.second.map { d -> d.name } })
        assertTrue(automationGroups(defs, "没有").isEmpty())
    }

    @Test
    fun testInferWorkspaceFromCwd() {
        val ws = com.ccpanes.core.CoreJson.decodeFromString(
            com.ccpanes.core.Workspace.serializer(), """{"name":"book","projects":[{"id":"p","path":"/w/app"}]}""",
        )
        assertEquals("book", inferAutomationWorkspace(listOf(ws), "/w/app"))
        assertEquals("", inferAutomationWorkspace(listOf(ws), "/elsewhere"))
        assertEquals("", inferAutomationWorkspace(listOf(ws), ""))
    }

    @Test
    fun testErrorDescriptions() {
        assertEquals("电脑端 CC-Panes 没有运行，无法管理定时任务", AutomationsModel.describe(com.ccpanes.core.APIError.Http(503, "x")))
        assertEquals("电脑端 CC-Panes 版本较旧，不支持远程管理定时任务", AutomationsModel.describe(com.ccpanes.core.APIError.Http(404, "")))
        assertEquals("电脑开启了远程只读，不能修改定时任务", AutomationsModel.describe(com.ccpanes.core.APIError.Forbidden("read-only mode")))
        assertEquals("boom", AutomationsModel.describe(com.ccpanes.core.APIError.Http(500, "boom")))
    }
}
