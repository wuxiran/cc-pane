package com.ccpanes.core

import java.time.Instant
import org.junit.After
import org.junit.Before
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking
import mockwebserver3.Dispatcher
import mockwebserver3.MockResponse
import mockwebserver3.MockWebServer
import mockwebserver3.RecordedRequest

/** MirrorModel / WorkspacesModel（iOS 没有对应用例；这里用假服务端把拉取、回落与 mock 模式走一遍）。 */
class ModelTests {
    private val server = MockWebServer()
    private val routes = mutableMapOf<String, MockResponse>()
    private val hits = mutableListOf<String>()

    @Before
    fun start() {
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.url.encodedPath
                synchronized(hits) { hits += "${request.method} $path" }
                return routes[path] ?: MockResponse.Builder().code(404).build()
            }
        }
        server.start()
    }

    @After
    fun stop() = server.close()

    private fun route(path: String, body: String, code: Int = 200) {
        routes[path] = MockResponse.Builder().code(code).body(body).build()
    }

    private fun api() = APIClient(server.url("/"), cookies = CookieStore())

    private val now: Instant = Instant.parse("2026-11-28T06:00:10Z")
    private val nowMs = now.toEpochMilli()

    private fun snapshotJson(savedAt: String, layout: String, sessionId: String) =
        """{"savedAt":"$savedAt","payload":{"currentLayoutId":"L","layouts":[{"id":"L","name":"$layout","rootPane":{"id":"p","tabs":[
            {"id":"t","contentType":"terminal","title":"api (Claude)","projectPath":"/w/api","sessionId":"$sessionId"},
            {"id":"chat-1","contentType":"agent-chat","title":"Agent Chat","projectPath":"/w/api"}]}}]}}"""

    @Test
    fun testRefreshPicksNewerSnapshotJoinsSessionsAndNamesOrphans() = runBlocking<Unit> {
        route("/api/layout-snapshot/$scopedLayoutProfileId", snapshotJson("2026-11-28T06:00:05Z", "新", "S1"))
        route("/api/layout-snapshot/$legacyLayoutProfileId", snapshotJson("2026-09-01T00:00:00Z", "旧", "S-old"))
        route("/api/sessions", """[{"sessionId":"S1","status":"waitingInput","updatedAt":$nowMs},
            {"sessionId":"orphan-1","status":"idle","updatedAt":$nowMs}]""")
        route("/api/launch-history", """[{"ptySessionId":"orphan-1","projectPath":"/w/named","cliTool":"codex"}]""")
        val model = MirrorModel(
            this, api(), now = { now },
            chatService = { listOf(AcpChatSummary(chatId = "chat-1", engineId = "claude", title = "补测试", status = "ready")) },
        )
        assertFalse(model.loaded)
        assertEquals(RefreshOutcome.Skipped, model.lastOutcome)

        model.refresh()

        assertTrue(model.loaded)
        assertNull(model.error)
        assertEquals(RefreshOutcome.Ok, model.lastOutcome)
        assertFalse(model.state.stale)
        assertEquals(listOf("新", "未归入布局"), model.state.groups.map { it.title })
        assertEquals(listOf("S1", "chat-1"), model.state.groups[0].cards.map { it.sessionId })
        assertEquals("补测试", model.state.groups[0].cards[1].displayTitle)
        assertEquals(1, model.state.waitingCount)
        // 出现未知孤儿 → 拉一次 launch-history 起名并立即重算；之后不再重复拉
        assertEquals("named", model.state.groups[1].cards.single().title)
        assertEquals(2, model.tick)
        model.refresh()
        assertEquals(1, hits.count { it == "GET /api/launch-history" })
    }

    @Test
    fun testFailedRefreshKeepsOldScreenAndReportsOutcome() = runBlocking<Unit> {
        route("/api/layout-snapshot/$scopedLayoutProfileId", snapshotJson("2026-11-28T06:00:05Z", "新", "S1"))
        route("/api/sessions", """[{"sessionId":"S1","status":"idle","updatedAt":$nowMs}]""")
        val model = MirrorModel(this, api(), now = { now })
        model.refresh()
        // 旧 profileId 404、没有对话服务：照常出镜像，对话卡状态未知
        assertEquals(RefreshOutcome.Ok, model.lastOutcome)
        assertEquals(MirrorChat.Liveness.Unknown, model.state.groups[0].cards[1].chat?.liveness)

        routes.clear()
        route("/api/layout-snapshot/$scopedLayoutProfileId", "boom", code = 500)
        route("/api/layout-snapshot/$legacyLayoutProfileId", "boom", code = 500)
        model.refresh()
        assertTrue(model.lastRefreshFailed)
        assertEquals(RefreshOutcome.Failed, model.lastOutcome)
        assertNull(model.error, "已有画面时不显示错误")
        assertEquals(listOf("S1", "chat-1"), model.state.groups.single().cards.map { it.sessionId })

        val fresh = MirrorModel(this, api(), now = { now })
        fresh.refresh()
        assertEquals("boom", fresh.error)
        assertTrue(fresh.loaded)
    }

    @Test
    fun testLaunchTracksMobileSessionUntilKilled() = runBlocking<Unit> {
        route("/api/layout-snapshot/$scopedLayoutProfileId", "null")
        route("/api/layout-snapshot/$legacyLayoutProfileId", "null")
        route("/api/launch-history", "")
        route("/api/sessions", """{"sessionId":"M1"}""")
        val model = MirrorModel(this, api(), now = { now })
        // POST /api/sessions 与 GET /api/sessions 同路径：建完后换成列表响应
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.url.encodedPath
                synchronized(hits) { hits += "${request.method} $path" }
                val body = when {
                    request.method == "GET" && path == "/api/sessions" ->
                        if (hits.any { it == "DELETE /api/sessions/M1" }) "[]" else """[{"sessionId":"M1","status":"active","updatedAt":1}]"""
                    request.method == "POST" && path == "/api/sessions" -> """{"sessionId":"M1"}"""
                    else -> "null"
                }
                return MockResponse.Builder().body(body).build()
            }
        }
        val id = model.launch(LaunchRequest("/w/Mobile", "ws", title = "手机项目"), CliTool.Claude)
        assertEquals("M1", id)
        assertFalse(model.state.snapshotAvailable)
        val group = model.state.groups.single()
        assertEquals(MirrorGroupKind.MobileRemote, group.kind)
        assertEquals("手机项目", group.cards.single().title)
        assertEquals("claude", group.cards.single().cliTool)
        assertEquals(1, model.state.mobileProjectCounts["/w/mobile"])

        model.kill("M1")
        assertTrue(model.state.isEmpty)
        assertEquals(listOf("POST /api/launch-history", "POST /api/sessions"), hits.filter { it.startsWith("POST") })
    }

    @Test
    fun testMockModeUsesFixtureWithoutNetwork() = runBlocking<Unit> {
        val model = MirrorModel(this, api(), mock = true, now = { now })
        model.refresh()
        assertTrue(hits.isEmpty())
        assertTrue(model.loaded)
        assertEquals("cc-pane", model.state.groups.first().title, "桌面当前布局在最前")
        assertEquals(9, model.state.groups.size, "空布局不进镜像组")
        assertEquals(10, model.state.desktopLayouts.size)
        assertEquals(4, model.state.waitingCount, "对话的待审批不计入终端角标")
        val agent = model.state.groups.first { it.layoutId == "L-agent" }
        assertEquals(listOf("1 待审批", "就绪", "未运行", null), agent.cards.map { it.chat?.capsuleText })

        model.loadPreview("s-run")
        assertEquals("Compiling… (1m 12s · ↓ 2.1k tokens)", model.previews["s-run"])
        model.loadPreview("s-helm")
        assertNull(model.previews["s-helm"], "全是噪声的输出没有预览")
        assertNotNull(MirrorFixture.terminalScreen("s-run"))
        assertNull(MirrorFixture.terminalScreen("nope"))
        val extra = MirrorFixture.extraComputers(now)
        assertEquals(listOf("mock-win" to true, "mock-nas" to false), extra.map { it.id to it.online })
        assertEquals(6, extra[0].state.sessionCount)
    }

    @Test
    fun testWorkspacesReloadSortsAndFindsResumable() = runBlocking<Unit> {
        route("/api/workspaces", """[
            {"name":"zeta","projects":[{"id":"z1","path":"/w/Zeta"}]},
            {"name":"pinned","pinned":true,"projects":[{"id":"p1","path":"C:\\Work\\App"}]},
            {"name":"gone","archivedAt":"2026-01-01","projects":[]}]""")
        route("/api/launch-history", """[
            {"projectPath":"c:/work/app/","resumeSessionId":"r2","launchedAt":"2026-11-27T09:59:00.649625+00:00"},
            {"projectPath":"/w/zeta","resumeSessionId":""},
            {"projectPath":"C:\\Work\\App","resumeSessionId":"r1"},
            {"projectPath":"/elsewhere","resumeSessionId":"r0"}]""")
        val model = WorkspacesModel(this, api())
        model.reload()
        assertTrue(model.loaded)
        assertEquals(RefreshOutcome.Ok, model.lastOutcome)
        assertEquals(listOf("pinned", "zeta"), model.workspaces.map { it.name })
        assertEquals(WorkspaceMetrics(workspaces = 2, projects = 2, pinned = 1, hidden = 0), model.metrics)

        val app = model.workspaces[0].projects[0]
        assertEquals(listOf("r2", "r1"), model.resumable(app.path).map { it.resumeSessionId })
        assertEquals(listOf("r2", "r1"), model.resumable(LaunchTarget(workspace = model.workspaces[0], project = app)).map { it.resumeSessionId })
        assertEquals(emptyList(), model.resumable("/w/zeta"), "没有 resume id 的记录不可恢复")

        val recent = model.recentProjects()
        assertEquals(listOf("pinned/p1", "zeta/z1"), recent.map { it.id }, "按启动顺序、同项目去重、只留仍在工作空间里的")
        assertEquals(Instant.parse("2026-11-27T09:59:00.649625Z"), recent[0].launchedAt)

        // 失败：已有列表时保留并只报结果；历史沿用上一份
        routes.clear()
        model.reload()
        assertEquals(RefreshOutcome.Failed, model.lastOutcome)
        assertNull(model.error)
        assertEquals(2, model.workspaces.size)
        assertEquals(4, model.history.size)
    }

    @Test
    fun testWorkspacesMockUsesFixture() = runBlocking<Unit> {
        val model = WorkspacesModel(this, api(), mock = true)
        model.reload()
        assertTrue(hits.isEmpty())
        assertEquals(listOf("cc-pane", "infra", "personal", "sandbox"), model.workspaces.map { it.name })
        assertEquals("后端", model.workspaces[1].group)
    }
}
