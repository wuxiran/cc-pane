package com.ccpanes.core

import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/** 桌面布局条的数据（iOS 用例在 CCPanesPadTests/LayoutBarModelTests，这里只取 Core 的部分）。 */
class DesktopLayoutsTests {
    @Test
    fun testTypeCountsFromFixture() {
        val infos = desktopLayoutInfos(MirrorFixture.snapshot())
        val main = infos.first { it.id == "L-main" }
        // 三个终端 + 一个浏览器标签：各桁之和 = 标签总数
        assertEquals(LayoutTypeCounts(terminal = 3, browser = 1), main.typeCounts)
        assertEquals(4, main.typeCounts.total)
        assertEquals(1, main.typeCounts.count(LayoutTypeCounts.Group.Browser))
        // agent-chat 归终端桁
        assertEquals(LayoutTypeCounts(terminal = 4), infos.first { it.id == "L-agent" }.typeCounts)
        // 空布局也在条上
        assertEquals(0, infos.first { it.id == "L-empty" }.typeCounts.total)
        assertEquals(10, infos.size)
        assertEquals("L-main", infos.single { it.isCurrent }.id)
    }

    @Test
    fun testStarredSkippedAndWorkspaceBinding() {
        val derived = LayoutTab(id = "t", title = "x", projectPath = "/p", sessionId = "s")
        val withWorkspace = derived.copy(workspaceName = " infra ")
        val snapshot = LayoutSnapshot(
            currentLayoutId = "b",
            layouts = listOf(
                LayoutEntry(id = "star", name = "星标", kind = "starred", rootPane = PaneNode.Panel("p0", tabs = listOf(derived))),
                LayoutEntry(id = "a", name = "A", rootPane = PaneNode.Panel("p1", tabs = listOf(withWorkspace))),
                LayoutEntry(id = "b", name = "B", rootPane = PaneNode.Panel("p2", tabs = listOf(withWorkspace)), workspaceName = "cc-pane"),
                LayoutEntry(id = "c", name = "C", rootPane = null),
                LayoutEntry(id = "", name = "坏条目", rootPane = null),
            ),
        )
        val infos = desktopLayoutInfos(snapshot)
        assertEquals(listOf("a", "b", "c"), infos.map { it.id })
        assertEquals(LayoutWorkspaceBinding("infra", manual = false), infos[0].workspace)
        assertEquals(LayoutWorkspaceBinding("cc-pane", manual = true), infos[1].workspace, "手动绑定优先")
        assertNull(infos[2].workspace)
        assertEquals(listOf(false, true, false), infos.map { it.isCurrent })
        assertEquals(emptyList(), desktopLayoutInfos(null))
    }

    @Test
    fun testUnknownAndLegacyContentTypes() {
        fun tab(type: String, sessionId: String? = null) =
            LayoutTab(id = "t", title = "", contentType = type, projectPath = "", sessionId = sessionId)
        assertEquals(LayoutTypeCounts.Group.Files, LayoutTypeCounts.group(tab("review")))
        assertEquals(LayoutTypeCounts.Group.Tools, LayoutTypeCounts.group(tab("memory-manager")))
        assertNull(LayoutTypeCounts.group(tab("whiteboard")), "映射表外的类型不进任何桁")
        assertEquals(LayoutTypeCounts.Group.Terminal, LayoutTypeCounts.group(tab("", sessionId = "s")), "旧快照缺 contentType")
        assertNull(LayoutTypeCounts.group(tab("")))
    }
}
