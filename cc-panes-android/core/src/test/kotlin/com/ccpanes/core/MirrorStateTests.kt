package com.ccpanes.core

import java.time.Instant
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.builtins.ListSerializer

class SnapshotPickTests {
    private class Boom : Exception()

    private fun snap(savedAt: String?, name: String) = LayoutSnapshot(savedAt = savedAt, workspaceName = name)

    private fun ok(snapshot: LayoutSnapshot?): Result<LayoutSnapshot?> = Result.success(snapshot)

    private fun boom(): Result<LayoutSnapshot?> = Result.failure(Boom())

    @Test
    fun testBothPresentPicksNewerSavedAt() {
        val scoped = snap("2026-11-27T06:00:00.000Z", "scoped")
        val legacy = snap("2026-09-18T14:02:25.756Z", "legacy")
        assertEquals("scoped", pickCurrentSnapshot(ok(scoped), ok(legacy)).getOrThrow()?.workspaceName)
        assertEquals("scoped", pickCurrentSnapshot(ok(legacy), ok(scoped)).getOrThrow()?.workspaceName)
    }

    @Test
    fun testOnlyOneSucceedsUsesIt() {
        val legacy = snap("2026-09-18T14:02:25Z", "legacy")
        assertEquals("legacy", pickCurrentSnapshot(boom(), ok(legacy)).getOrThrow()?.workspaceName)
        assertEquals("legacy", pickCurrentSnapshot(ok(null), ok(legacy)).getOrThrow()?.workspaceName)
        assertEquals("legacy", pickCurrentSnapshot(ok(legacy), boom()).getOrThrow()?.workspaceName)
    }

    @Test
    fun testBothFailReturnsScopedError() {
        val scopedError = Boom()
        val result = pickCurrentSnapshot(Result.failure(scopedError), boom())
        assertTrue(result.isFailure)
        assertTrue(result.exceptionOrNull() === scopedError)
    }

    @Test
    fun testScopedEmptyLegacyFailedIsEmptyNotError() {
        assertNull(pickCurrentSnapshot(ok(null), boom()).getOrThrow())
    }

    @Test
    fun testMissingSavedAtPrefersTheOneWithTime() {
        val timed = snap("2026-11-27T06:00:00Z", "timed")
        val untimed = snap(null, "untimed")
        assertEquals("timed", pickCurrentSnapshot(ok(untimed), ok(timed)).getOrThrow()?.workspaceName)
        assertEquals("timed", pickCurrentSnapshot(ok(timed), ok(untimed)).getOrThrow()?.workspaceName)
    }
}

class LayoutSnapshotParsingTests {
    @Test
    fun testParsesTreeAndToleratesJunk() {
        val json = """
        {"savedAt":"2026-11-27T06:11:17.622Z","workspaceName":"cc-pane","payload":{
          "currentLayoutId":"L2",
          "layouts":[
            "junk",
            {"id":"L1","name":"token","rootPane":{"id":"p1","tabs":[
              {"id":"t1","contentType":"terminal","title":"","projectPath":"/a/tokenhub","cliTool":"claude",
               "terminalRootPane":{"type":"leaf","id":"x","sessionId":null,"savedSessionId":"S-saved"}},
              {"id":"t2","contentType":"browser","title":"web","projectPath":"/a"}
            ]}},
            {"id":"L2","name":"ccpane","rootPane":{"type":"split","children":[
              {"type":"panel","id":"p1","tabs":[{"id":"t3","contentType":"terminal","title":"cc-pane (Claude)",
                "projectPath":"/w/cc-pane","activeTerminalPaneId":"leafB",
                "terminalRootPane":{"type":"split","children":[{"type":"leaf","id":"leafA","sessionId":"S1"},
                                                              {"type":"leaf","id":"leafB","sessionId":"S2"}]}}]},
              {"type":"panel","id":"p2","activeTabId":"t4","tabs":[{"id":"t4","contentType":"terminal","title":"old",
                "projectPath":"C:\\w\\old","sessionId":"S3"}]}
            ]}}
          ]}}
        """
        val snapshot = CoreJson.decodeFromString(LayoutSnapshot.serializer(), json)
        assertEquals(2, snapshot.layouts.size)
        assertNotNull(snapshot.savedAtDate)

        val cards = collectSessionCards(snapshot)
        assertEquals(listOf("S-saved", "S1", "S2", "S3"), cards.map { it.sessionId })
        assertEquals("tokenhub", cards[0].title) // 空标题回落项目名
        assertEquals("claude", cards[0].cliTool)
        assertEquals(1, cards[2].paneOrdinal)
        assertTrue(cards[2].isActiveLeaf)
        assertFalse(cards[1].isActiveLeaf)
        assertEquals(2, cards[3].paneOrdinal)
        assertTrue(cards[3].isActiveLeaf) // 无 terminalRootPane：按 panel.activeTabId
        assertEquals("old", cards[3].projectName)
        assertTrue(cards[1].isCurrentLayout)
    }

    @Test
    fun testWrongTypedFieldsAreTreatedAsMissing() {
        val json = """
        {"savedAt":123,"payload":{"currentLayoutId":7,"layouts":[
          null, 42,
          {"id":"L","name":9,"rootPane":"oops"},
          {"id":"M","name":"m","rootPane":{"type":"split","direction":"vertical","sizes":[1,"x"],"children":[
            "bad",
            {"id":"p","tabs":[null,{"id":"t","pinned":"yes","titleRenamed":true,"sessionId":5,"savedSessionId":"S"}]}
          ]}}
        ]}}
        """
        val snapshot = LayoutSnapshot.parse(json)
        assertNull(snapshot.savedAt)
        assertNull(snapshot.currentLayoutId)
        assertEquals(listOf("L", "M"), snapshot.layouts.map { it.id })
        assertEquals("", snapshot.layouts[0].name)
        assertNull(snapshot.layouts[0].rootPane)
        val split = snapshot.layouts[1].rootPane as PaneNode.Split
        assertFalse(split.horizontal)
        assertEquals(emptyList(), split.sizes, "sizes 有坏元素则整体当缺失")
        val tab = (split.children.single() as PaneNode.Panel).tabs.single()
        assertFalse(tab.pinned)
        assertTrue(tab.titleRenamed)
        assertNull(tab.sessionId)
        assertTrue(tab.isTerminal, "contentType 缺失但带 savedSessionId")
        assertEquals(listOf("S"), collectSessionCards(snapshot).map { it.sessionId })
    }

    @Test
    fun testNormalizeProjectPath() {
        assertEquals("c:/work/repo", normalizeProjectPath("""\\?\C:\Work\Repo\"""))
        assertEquals("/users/me/repo", normalizeProjectPath("/Users/me/Repo/"))
        assertEquals("/", normalizeProjectPath("/"))
    }
}

class MirrorStateTests {
    private val now = Instant.ofEpochSecond(2_000_000_000)

    private fun info(id: String, status: String = "idle", ageSeconds: Long = 0, exitCode: Long? = null): SessionInfo {
        val ms = (now.epochSecond - ageSeconds) * 1000
        return SessionInfo(sessionId = id, status = status, lastOutputAt = ms, updatedAt = ms, exitCode = exitCode)
    }

    private fun leafTab(id: String, project: String, sessions: List<String>) = LayoutTab(
        id = id, title = "", projectPath = project,
        terminalRootPane = TerminalNode.Split(sessions.map { TerminalLeaf(id = "leaf-$it", sessionId = it) }),
    )

    private fun snapshot(savedAgo: Long = 5): LayoutSnapshot {
        val other = LayoutEntry(
            id = "L1", name = "其他",
            rootPane = PaneNode.Panel("p", tabs = listOf(leafTab("t1", "/w/a", listOf("A", "GONE")))),
        )
        val current = LayoutEntry(
            id = "L2", name = "当前",
            rootPane = PaneNode.Split(
                listOf(
                    PaneNode.Panel("p1", tabs = listOf(leafTab("t2", "/w/b", listOf("B1")))),
                    PaneNode.Panel("p2", tabs = listOf(leafTab("t3", "/W/B/", listOf("B2", "A")))),
                ),
            ),
        )
        return LayoutSnapshot(
            currentLayoutId = "L2", layouts = listOf(other, current),
            savedAt = now.minusSeconds(savedAgo).toString(), workspaceName = "ws",
        )
    }

    @Test
    fun testLayoutGroupsJoinRunningAndPutCurrentFirst() {
        val running = listOf("A", "B1", "B2").map { info(it) }
        val state = buildMirrorState(snapshot(), running, emptyMap(), now = now)
        assertEquals(listOf("当前", "其他"), state.groups.map { it.title })
        assertTrue(state.groups[0].isCurrentLayout)
        assertEquals(listOf("B1", "B2"), state.groups[0].cards.map { it.sessionId }) // A 已在「其他」里出现过，去重
        assertEquals(listOf<Int?>(1, 2), state.groups[0].cards.map { it.paneOrdinal })
        assertEquals(listOf("A"), state.groups[1].cards.map { it.sessionId }) // GONE 不在活会话 → 跳过
        assertEquals(3, state.sessionCount)
        assertEquals(2, state.desktopProjectCounts["/w/b"])
        assertEquals(1, state.desktopProjectCounts["/w/a"])
        assertFalse(state.stale)
        assertEquals("ws", state.workspaceName)
        assertEquals(now.minusSeconds(5), state.savedAt)
        assertEquals(
            LayoutShape.Split(true, listOf(LayoutShape.Pane(1), LayoutShape.Pane(2)), listOf(1.0, 1.0)),
            state.groups[0].shape,
        )
        assertEquals(listOf("L1", "L2"), state.desktopLayouts.map { it.id }, "布局条保持桌面顺序")
    }

    @Test
    fun testOrphansFilterExitedAndStale() {
        val running = listOf(
            info("A"), info("fresh"), info("old", ageSeconds = 600), info("dead", exitCode = 0),
            info("exitedStatus", status = "exited"),
        )
        val names = mapOf("fresh" to LaunchRecord(projectPath = "/w/named", ptySessionId = "fresh", cliTool = "codex"))
        val state = buildMirrorState(snapshot(), running, emptyMap(), names = names, now = now)
        val orphan = state.groups.last()
        assertEquals(MirrorGroupKind.Orphan, orphan.kind)
        assertEquals(listOf("fresh"), orphan.cards.map { it.sessionId })
        assertEquals("named", orphan.cards.first().title)
        assertEquals("codex", orphan.cards.first().cliTool)
        assertEquals("未在电脑布局中", orphan.cards.first().orphanReason)
    }

    @Test
    fun testOrphanWithoutNameShowsShortSessionId() {
        val state = buildMirrorState(null, listOf(info("0123456789abcdef")), emptyMap(), now = now)
        assertEquals("01234567", state.groups.single().cards.single().title)
    }

    @Test
    fun testMobileLaunchesGroupedBeforeOrphansEvenIfOld() {
        val running = listOf(info("M", ageSeconds = 3600), info("O"))
        val local = mapOf("M" to LocalLaunch(sessionId = "M", projectPath = "/w/Mobile", cliTool = "claude", title = null))
        val state = buildMirrorState(null, running, local, now = now)
        assertFalse(state.snapshotAvailable)
        assertEquals(listOf(MirrorGroupKind.MobileRemote, MirrorGroupKind.Orphan), state.groups.map { it.kind })
        assertEquals("Mobile", state.groups[0].cards.first().title)
        assertEquals(1, state.mobileProjectCounts["/w/mobile"])
        assertEquals(listOf("mobile", "orphan"), state.groups.map { it.id })
    }

    @Test
    fun testStaleSnapshotFlagged() {
        val state = buildMirrorState(snapshot(savedAgo = 200), emptyList(), emptyMap(), now = now)
        assertTrue(state.stale)
        assertTrue(state.isEmpty)
        assertTrue(state.snapshotAvailable)
    }

    @Test
    fun testWorkspaceSortAndMetrics() {
        val json = """
        [{"name":"zeta","projects":[{"id":"1","path":"/a"}]},
         {"name":"alpha","hidden":true,"projects":[]},
         {"name":"pinned","pinned":true,"projects":[{"id":"2","path":"/b"},{"id":"3","path":"/c"}]},
         {"name":"gone","archivedAt":"2026-01-01","projects":[]}]
        """
        val list = WorkspacesModel.sorted(CoreJson.decodeFromString(ListSerializer(Workspace.serializer()), json))
        assertEquals(listOf("pinned", "alpha", "zeta"), list.map { it.name })
        assertEquals(listOf("pinned", "alpha", "zeta"), list.map { it.id }, "id 缺失取 name")
        assertEquals(WorkspaceMetrics(workspaces = 3, projects = 3, pinned = 1, hidden = 1), WorkspaceMetrics(list))
    }

    @Test
    fun testWorkspaceDecodingToleratesDesktopFieldTypes() {
        val json = """{"name":"w","alias":"","sortOrder":"3","isDefault":"yes","isAgentChat":true,"color":5,
            "projects":[{"id":"p","path":"C:\\code\\app","ssh":{"host":"h"}},{"id":"q","path":"/a/b","ssh":null}]}"""
        val ws = CoreJson.decodeFromString(Workspace.serializer(), json)
        assertEquals("w", ws.displayName)
        assertNull(ws.sortOrder)
        assertNull(ws.color)
        assertFalse(ws.isDefault)
        assertTrue(ws.isAgentChat)
        assertEquals("Agent Chat", ws.launchLabel)
        assertEquals(listOf(Presence, null), ws.projects.map { it.ssh })
        assertEquals("app", ws.projects[0].displayName)
    }

    /** 分屏标签的每张卡带上自己那一格的 id（定时任务要发到指定的格）；没分屏的不带。 */
    @Test
    fun testSplitPaneIdOnlyForSplitTabs() {
        val snapshot = LayoutSnapshot.parse(
            """{"payload":{"currentLayoutId":"l","layouts":[{"id":"l","name":"L","rootPane":{"type":"panel","id":"p","tabs":[
                {"id":"t1","title":"a","contentType":"terminal","projectPath":"/a","terminalRootPane":{"type":"leaf","id":"x","sessionId":"s1"}},
                {"id":"t2","title":"b","contentType":"terminal","projectPath":"/b","terminalRootPane":{"type":"split","children":[
                    {"type":"leaf","id":"y","sessionId":"s2"},{"type":"leaf","id":"z","sessionId":"s3"}]}}]}}]}}""",
        )
        assertEquals(
            listOf("s1" to null, "s2" to "y", "s3" to "z"),
            collectSessionCards(snapshot).map { it.sessionId to it.tab?.splitPaneId },
        )
    }
}
