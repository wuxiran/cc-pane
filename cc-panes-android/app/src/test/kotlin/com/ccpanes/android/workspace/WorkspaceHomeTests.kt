package com.ccpanes.android.workspace

import com.ccpanes.core.CliTool
import com.ccpanes.core.CoreJson
import com.ccpanes.core.LaunchRecord
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.SessionIndexEntry
import com.ccpanes.core.SessionInfo
import com.ccpanes.core.SessionPhase
import com.ccpanes.core.Workspace
import com.ccpanes.core.readableSessionLine
import java.time.ZoneId
import java.time.ZonedDateTime
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.builtins.ListSerializer
import org.junit.Test

/** 工作区改版的纯逻辑：会话行与活会话对账、归属、工作空间排序、筛选、按天分组（对应 iOS WorkspaceHomeTests）。 */
class WorkspaceHomeTests {
    private fun workspaces(json: String): List<Workspace> = CoreJson.decodeFromString(ListSerializer(Workspace.serializer()), json)

    private fun entry(
        id: String,
        cwd: String,
        title: String? = "t",
        workspace: String? = null,
        summary: String = "",
        prompt: String = "",
        cli: String = "claude",
        at: Long = 0,
    ) = SessionIndexEntry(id, cli, cwd, workspaceName = workspace, firstPrompt = prompt, title = title, lastSummary = summary, mtimeMs = at)

    private fun card(pty: String, status: String = "active") = MirrorCard(pty, pty, SessionInfo(pty, status))

    private fun record(resume: String?, pty: String?, path: String? = null, workspace: String? = null, at: String? = null) =
        LaunchRecord(projectPath = path, ptySessionId = pty, workspaceName = workspace, launchedAt = at, resumeSessionId = resume)

    private fun row(entry: SessionIndexEntry) = SessionRow("c", entry, entry.displayTitle)

    // region rows

    @Test
    fun rowsSortByLastActivityAndDropUntitled() {
        val rows = WorkspaceHome.rows(
            "c",
            listOf(
                entry("old", "/w/a", at = 1_000),
                entry("blank", "/w/a", title = null, at = 9_000),
                entry("new", "/w/a", at = 5_000),
                entry("new", "/w/a", title = "dup", at = 7_000),
            ),
            emptyList(), emptyList(),
        )
        assertEquals(listOf("new", "old"), rows.map { it.entry.sessionId })
        assertEquals("c|new", rows.first().id)
    }

    @Test
    fun rowIsLiveOnlyWhenItsPtySessionStillRuns() {
        val history = listOf(record("r-live", "pty-1"), record("r-dead", "pty-2"), record("r-gone", "pty-3"))
        val rows = WorkspaceHome.rows(
            "c",
            listOf(entry("r-live", "/w", at = 3), entry("r-dead", "/w", at = 2), entry("r-gone", "/w", at = 1)),
            history, listOf(card("pty-1", "waitingInput"), card("pty-2", "exited")),
        )
        assertEquals(listOf(SessionPhase.Waiting, null, null), rows.map { it.phase })
        assertEquals(listOf("等你回复", "可续接", "可续接"), rows.map(WorkspaceHome::statusText))
    }

    @Test
    fun newestLaunchRecordWinsWhenASessionWasResumedTwice() {
        // 启动历史按时间倒序：同一个 resume id 续接过两次时，活着的是最近那次的 PTY
        val history = listOf(record("r", "pty-new"), record("r", "pty-old"))
        val rows = WorkspaceHome.rows("c", listOf(entry("r", "/w")), history, listOf(card("pty-new")))
        assertEquals("pty-new", rows.first().live?.sessionId)
    }

    @Test
    fun summaryFallsBackToFirstPromptUnlessItIsAlreadyTheTitle() {
        assertEquals("进展", row(entry("a", "/w", summary = "## 进展\n做完了")).summary)
        assertEquals("第一句", row(entry("b", "/w", prompt = "第一句")).summary)
        assertEquals("", row(entry("c", "/w", title = null, prompt = "第一句")).summary)
    }

    @Test
    fun onlyClaudeAndCodexResume() {
        assertEquals(CliTool.Codex, row(entry("a", "/w", cli = "codex")).resumableTool)
        assertNull(row(entry("b", "/w", cli = "gemini")).resumableTool)
        assertNull(row(entry("c", "/w", cli = "none")).resumableTool)
        assertEquals("已结束", WorkspaceHome.statusText(row(entry("b", "/w", cli = "gemini"))))
    }

    @Test
    fun readableLineStripsTagsAndHeadings() {
        // 与 iOS 同口径：只去掉标记本身（标记之间的文字保留），跳过空行与 Markdown 标题符号
        assertEquals("修好登录", readableSessionLine("<system-reminder>\n\n# 修好登录\n细节"))
        assertEquals("/x", readableSessionLine("<command-name>/x</command-name>"))
        assertEquals("", readableSessionLine(null))
        assertEquals("备注", row(entry("a", "/w", title = "  ", prompt = "", summary = "备注")).title)
    }

    @Test
    fun indexEntryDecodesWithMissingAndNullFields() {
        val list = CoreJson.decodeFromString(
            ListSerializer(SessionIndexEntry.serializer()),
            """[{"sessionId":"s","cliTool":"claude","cwd":"/w","title":null,"mtimeMs":null,"extra":1}]""",
        )
        assertEquals(SessionIndexEntry("s", "claude", "/w"), list.single())
    }

    // endregion

    // region belonging

    @Test
    fun belongsByWorkspacePathProjectPathThenName() {
        val list = workspaces(
            """
            [{"id":"w1","name":"book","path":"/Users/me/book","projects":[{"id":"p1","path":"/Users/me/code/app"}]},
             {"id":"w2","name":"other","projects":[{"id":"p2","path":"/Users/me/code/ap"}]}]
            """.trimIndent(),
        )
        val inRoot = row(entry("a", "/Users/me/book"))
        val inProject = row(entry("b", "/Users/me/code/app/src"))
        val byName = row(entry("c", "/elsewhere", workspace = "other"))
        assertTrue(WorkspaceHome.belongs(inRoot, list[0]))
        assertTrue(WorkspaceHome.belongs(inProject, list[0]))
        // /Users/me/code/app 不是 /Users/me/code/ap 的子目录
        assertFalse(WorkspaceHome.belongs(inProject, list[1]))
        assertTrue(WorkspaceHome.belongs(byName, list[1]))
        assertFalse(WorkspaceHome.belongs(byName, list[0]))
    }

    // endregion

    // region ordering

    @Test
    fun recentSortPutsPinnedFirstThenLastUsedThenName() {
        val list = workspaces(
            """
            [{"id":"a","name":"alpha","projects":[{"id":"pa","path":"/w/alpha"}]},
             {"id":"b","name":"beta","projects":[{"id":"pb","path":"/w/beta"}]},
             {"id":"c","name":"gamma","pinned":true,"projects":[{"id":"pc","path":"/w/gamma"}]},
             {"id":"d","name":"delta","projects":[{"id":"pd","path":"/w/delta"}]}]
            """.trimIndent(),
        )
        val rows = listOf(row(entry("s", "/w/beta", at = 5_000)))
        val history = listOf(record(null, null, path = "/w/delta", at = "2026-11-30T00:00:00.123456+00:00"))
        val used = WorkspaceHome.lastUsed(list, rows, history)
        assertEquals(5_000L, used["b"])
        assertNotNull(used["d"])
        assertNull(used["a"])
        assertEquals(listOf("c", "d", "b", "a"), WorkspaceHome.ordered(list, used, WorkspaceSort.Recent).map { it.id })
        assertEquals(listOf("c", "a", "b", "d"), WorkspaceHome.ordered(list, used, WorkspaceSort.Name).map { it.id })
    }

    // endregion

    // region filtering

    @Test
    fun queryMatchesTitleSummaryPlaceAndProjects() {
        val list = workspaces("""[{"id":"w","name":"infra","projects":[{"id":"p","path":"/w/api-server"}]}]""")
        val hit = row(entry("a", "/w/api-server", title = "限流改造", workspace = "infra", summary = "令牌桶完成"))
        assertEquals("api", WorkspaceHome.normalizedQuery("  API \n"))
        assertTrue(WorkspaceHome.matches(hit, "限流"))
        assertTrue(WorkspaceHome.matches(hit, "令牌桶"))
        assertTrue(WorkspaceHome.matches(hit, "infra"))
        assertFalse(WorkspaceHome.matches(hit, "nope"))
        assertTrue(WorkspaceHome.matches(hit, ""))
        assertTrue(WorkspaceHome.matches(list[0], "api"))
        assertFalse(WorkspaceHome.matches(list[0], "ios"))
    }

    @Test
    fun liveSummaryNamesTheMostUrgentKind() {
        assertEquals("1 等你", WorkspaceHome.liveSummary(listOf(SessionPhase.Running, SessionPhase.Waiting, SessionPhase.Idle)))
        assertEquals("2 在跑", WorkspaceHome.liveSummary(listOf(SessionPhase.Running, SessionPhase.Running, SessionPhase.Idle)))
        assertEquals("1 空闲", WorkspaceHome.liveSummary(listOf(SessionPhase.Idle)))
        assertEquals("", WorkspaceHome.liveSummary(emptyList()))
    }

    // endregion

    // region day groups

    @Test
    fun dayGroupsLabelTodayYesterdayAndOlder() {
        val zone = ZoneId.of("Asia/Shanghai")
        val now = ZonedDateTime.of(2026, 1, 2, 9, 0, 0, 0, zone).toInstant()
        fun ms(hoursAgo: Long) = now.minusSeconds(hoursAgo * 3600).toEpochMilli()
        val rows = listOf(ms(1), ms(8), ms(10), ms(40), ms(24 * 5)).mapIndexed { i, at -> row(entry("s$i", "/w", at = at)) }
        val groups = WorkspaceHome.dayGroups(rows, now, zone)
        // 09:00 往前 10 小时已是昨天 23:00；40 小时前是 12 月 31 日（跨年带年份）
        assertEquals(listOf("今天", "昨天", "2025年12月31日", "2025年12月28日"), groups.map { it.label })
        assertEquals(listOf(2, 1, 1, 1), groups.map { it.rows.size })
    }

    // endregion

    @Test
    fun liveRowShowsAndFindsWhatYouSaidLast() {
        val item = entry("r", "/w/a", title = "标题", summary = "改了三个文件")
        val live = MirrorCard("pty", "pty", SessionInfo("pty", "active", lastPrompt = "登录\n加限流"))
        val row = SessionRow("c", item, item.displayTitle, live)
        assertEquals("你：登录 加限流", row.subtitle)
        assertTrue(WorkspaceHome.matches(row, "限流"))
        assertEquals("改了三个文件", row(item).subtitle, "已结束或旧版电脑端：照旧显示最近进展")
    }
}
