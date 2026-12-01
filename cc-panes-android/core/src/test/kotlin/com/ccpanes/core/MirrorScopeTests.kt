package com.ccpanes.core

import java.time.Instant
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class MirrorScopeTests {
    private fun group(computer: String, layout: String, current: Boolean = false, waiting: Int = 0): MirrorGroup {
        val cards = (0 until maxOf(1, waiting)).map { i ->
            MirrorCard(
                sessionId = "$computer-$layout-$i", title = layout,
                info = SessionInfo(sessionId = "$computer-$layout-$i", status = if (waiting > 0) "waitingInput" else "idle"),
            )
        }
        return MirrorGroup(
            kind = MirrorGroupKind.Layout, title = layout, cards = cards, layoutId = layout, isCurrentLayout = current,
            computerId = computer, computerName = computer,
        )
    }

    private val computers = listOf(
        MirrorComputer(
            id = "mac", name = "MacBook",
            groups = listOf(group("mac", "cc-pane", current = true, waiting = 2), group("mac", "api"), group("mac", "notes")),
            savedAt = Instant.ofEpochSecond(100),
        ),
        MirrorComputer(id = "win", name = "Windows 工作站", groups = listOf(group("win", "game", current = true), group("win", "wsl"))),
        MirrorComputer(id = "nas", name = "build-nas", groups = emptyList(), isOnline = false),
    )

    private fun layout(id: String) = MirrorScope.Focus.Layout(id)

    @Test
    fun testAutoFocusPicksFirstLayoutOrDebugName() {
        val auto = resolveMirrorScope(MirrorScope(), computers)
        assertNull(auto.computerId)
        assertEquals("mac|layout:cc-pane", auto.layout?.id)
        val named = resolveMirrorScope(MirrorScope(), computers, preferredLayoutName = "wsl")
        assertEquals("win|layout:wsl", named.layout?.id)
        // 名字找不到 → 仍回落第一个
        assertEquals("mac|layout:cc-pane", resolveMirrorScope(MirrorScope(), computers, preferredLayoutName = "nope").layout?.id)
    }

    @Test
    fun testStaleSelectionsFallBack() {
        // 布局被删：回落到范围内第一个（桌面当前）
        val deleted = resolveMirrorScope(MirrorScope("win", layout("win|layout:gone")), computers)
        assertEquals("win", deleted.computerId)
        assertEquals("win|layout:game", deleted.layout?.id)
        // 电脑被移除：回到全部电脑
        val removed = resolveMirrorScope(MirrorScope("old", MirrorScope.Focus.All), computers)
        assertNull(removed.computerId)
        assertTrue(removed.isAll)
        assertEquals(5, removed.groups.size)
    }

    @Test
    fun testPagingOrderAndLabel() {
        val all = resolveMirrorScope(MirrorScope(focus = layout("mac|layout:notes")), computers)
        assertEquals(
            listOf(null, "mac|layout:cc-pane", "mac|layout:api", "mac|layout:notes", "win|layout:game", "win|layout:wsl"),
            all.pageIds,
        )
        assertEquals("3/5", all.pageLabel)

        val win = resolveMirrorScope(MirrorScope("win", layout("win|layout:wsl")), computers)
        assertEquals(listOf(null, "win|layout:game", "win|layout:wsl"), win.pageIds)
        assertEquals("2/2", win.pageLabel)

        // 全部页无页码；只有一个布局时不加「全部」页
        assertNull(resolveMirrorScope(MirrorScope.computer("mac"), computers).pageLabel)
        val single = listOf(MirrorComputer(id = "mac", name = "Mac", groups = listOf(group("mac", "only"))))
        val one = resolveMirrorScope(MirrorScope(), single)
        assertEquals(listOf<String?>("mac|layout:only"), one.pageIds)
        assertNull(one.pageLabel)
        assertEquals(emptyList(), resolveMirrorScope(MirrorScope(), emptyList()).pageIds)
    }

    @Test
    fun testPagingKeepsComputerScope() {
        val scope = MirrorScope("win", layout("win|layout:game"))
        assertEquals(MirrorScope("win", layout("win|layout:wsl")), scope.paging("win|layout:wsl"))
        assertEquals(MirrorScope.computer("win"), scope.paging(null))
    }

    @Test
    fun testSelectionsFromPicker() {
        val wsl = computers[1].groups[1]
        // 按布局：限定的是别的电脑 → 回全部电脑；同一台 → 保留限定
        assertEquals(MirrorScope(null, layout(wsl.id)), MirrorScope.computer("mac").selectingLayout(wsl))
        assertEquals(MirrorScope("win", layout(wsl.id)), MirrorScope.computer("win").selectingLayout(wsl))
        // 按电脑：展开后选布局 → 限定到该电脑；点电脑行 → 该电脑全部布局
        assertEquals(MirrorScope("win", layout(wsl.id)), MirrorScope.layout(wsl, onComputer = true))
        assertEquals(MirrorScope(null, layout(wsl.id)), MirrorScope.layout(wsl, onComputer = false))
        val computerScope = resolveMirrorScope(MirrorScope.computer("win"), computers)
        assertTrue(computerScope.isAll)
        assertEquals(listOf("game", "wsl"), computerScope.groups.map { it.title })
        assertEquals(5, resolveMirrorScope(MirrorScope.everything, computers).groups.size)
    }

    @Test
    fun testHeaderTexts() {
        val layout = resolveMirrorScope(MirrorScope(), computers)
        val h1 = mirrorHeader(layout, computers)
        assertEquals("cc-pane", h1.title)
        assertEquals("桌面当前 · MacBook · 2 会话", h1.subtitle)
        assertEquals(Instant.ofEpochSecond(100), h1.savedAt)

        val all = mirrorHeader(resolveMirrorScope(MirrorScope.everything, computers), computers)
        assertEquals(MirrorHeader("全部会话", "全部电脑 · 5 个布局", null), all)

        val win = mirrorHeader(resolveMirrorScope(MirrorScope.computer("win"), computers), computers)
        assertEquals("Windows 工作站", win.title)
        assertEquals("全部布局 · 2 会话", win.subtitle)

        val single = computers.take(1)
        assertEquals(
            MirrorHeader("全部会话", "MacBook · 3 个布局", Instant.ofEpochSecond(100)),
            mirrorHeader(resolveMirrorScope(MirrorScope.everything, single), single),
        )
    }

    @Test
    fun testSearchFiltersLayoutsAndComputers() {
        assertEquals(3, filterMirrorComputers(computers, "  ").size)
        // 布局名命中：只留命中的布局，丢掉没命中的电脑
        val api = filterMirrorComputers(computers, "API")
        assertEquals(listOf("mac"), api.map { it.id })
        assertEquals(listOf("api"), api.first().groups.map { it.title })
        // 电脑名命中：保留其全部布局（含无布局的离线电脑）
        assertEquals(2, filterMirrorComputers(computers, "windows").first().groups.size)
        assertEquals(listOf("nas"), filterMirrorComputers(computers, "nas").map { it.id })
        assertTrue(filterMirrorComputers(computers, "zzz").isEmpty())
    }

    @Test
    fun testCompactSummary() {
        val (r, w, i, e) = listOf(SessionPhase.Running, SessionPhase.Waiting, SessionPhase.Idle, SessionPhase.Exited)
        assertEquals("4 会话 · 1 等待 · 3 运行", PhaseCounts(listOf(r, w, r, r)).compactSummary)
        assertEquals("2 会话 · 1 空闲 · 1 结束", PhaseCounts(listOf(i, e)).compactSummary)
        assertEquals("0 会话", PhaseCounts().compactSummary)
    }

    @Test
    fun testComputerAggregates() {
        assertEquals(4, computers[0].sessionCount)
        assertEquals(2, computers[0].waitingCount)
        assertEquals(0, computers[2].sessionCount)
    }
}
