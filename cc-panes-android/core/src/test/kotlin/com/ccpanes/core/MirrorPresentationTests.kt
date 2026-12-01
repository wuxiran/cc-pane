package com.ccpanes.core

import java.time.Instant
import java.time.ZoneOffset
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class MirrorPresentationTests {
    private val footer = listOf(
        "", "─".repeat(40), "❯", "─".repeat(40),
        "  ⏵⏵ bypass permissions on (shift+tab to cycle) · esc to interrupt · ← 1 agent",
    )

    @Test
    fun testPreviewSkipsClaudeFooterNoise() {
        val lines = listOf("⏺ Bash(ls)", "", "✻ Julienning… (6m 26s · ↓ 3.5k tokens)") + footer
        assertEquals("Julienning… (6m 26s · ↓ 3.5k tokens)", meaningfulPreview(lines))
    }

    @Test
    fun testPreviewJoinsWrappedRecapAndDropsConfigHint() {
        val lines = listOf(
            "※ recap: 在清 Mac 磁盘，现在有 73G 可用。下一步等你回\"做\"。 (turn",
            "  off recaps in /config)",
        ) + footer
        assertEquals("在清 Mac 磁盘，现在有 73G 可用。下一步等你回\"做\"。", meaningfulPreview(lines))
    }

    @Test
    fun testPreviewAllNoiseIsNil() {
        assertNull(meaningfulPreview(footer))
        assertNull(meaningfulPreview(emptyList()))
    }

    @Test
    fun testPreviewTakesAtMostFourLinesOfTheLastBlock() {
        val lines = listOf("old block", "", "a", "b", "c", "d", "e  with   gaps") + footer
        assertEquals("b c d e with gaps", meaningfulPreview(lines))
    }

    @Test
    fun testFixtureOutputsProducePreviews() {
        assertEquals("Compiling… (1m 12s · ↓ 2.1k tokens)", meaningfulPreview(MirrorFixture.output("s-run")))
        assertEquals(
            "终端 tab 的布局切换已经完成，测试全绿。下一步等你确认截图后再合并。",
            meaningfulPreview(MirrorFixture.output("s-idle")),
        )
        assertNull(meaningfulPreview(MirrorFixture.output("unknown")))
    }

    @Test
    fun testCleanTitleStripsCliSuffix() {
        assertEquals("cc-pane", cleanSessionTitle("cc-pane (Claude)"))
        assertEquals("vms (1)", cleanSessionTitle("vms (Claude) (1)"))
        assertEquals("Terminal", cleanSessionTitle("Terminal"))
        assertEquals("(Codex)", cleanSessionTitle("(Codex)"))
    }

    private fun panel(id: String) = PaneNode.Panel(id)

    @Test
    fun testLayoutShapeOrdinalsFollowPanelOrder() {
        val root = PaneNode.Split(
            listOf(panel("a"), PaneNode.Split(listOf(panel("b"), panel("c")), horizontal = false, sizes = listOf(60.0, 40.0))),
            horizontal = true, sizes = listOf(50.0, 50.0),
        )
        val shape = layoutShape(root)
        assertEquals(
            LayoutShape.Split(
                horizontal = true,
                children = listOf(
                    LayoutShape.Pane(1),
                    LayoutShape.Split(false, listOf(LayoutShape.Pane(2), LayoutShape.Pane(3)), listOf(60.0, 40.0)),
                ),
                weights = listOf(50.0, 50.0),
            ),
            shape,
        )
        assertEquals(3, shape?.paneCount)
        assertEquals(listOf("a", "b", "c"), collectPanels(root).map { it.id })
    }

    @Test
    fun testLayoutShapeEqualWeightsWhenSizesMissing() {
        val root = PaneNode.Split(listOf(panel("a"), panel("b")))
        assertEquals(
            LayoutShape.Split(true, listOf(LayoutShape.Pane(1), LayoutShape.Pane(2)), listOf(1.0, 1.0)),
            layoutShape(root),
        )
        // 只剩一个子节点的 split 折叠成那个子节点；空 split 没有形状
        assertEquals(LayoutShape.Pane(1), layoutShape(PaneNode.Split(listOf(panel("a")))))
        assertNull(layoutShape(PaneNode.Split(emptyList())))
        assertNull(layoutShape(null))
    }

    @Test
    fun testSplitDirectionDecodes() {
        val json = """{"type":"split","direction":"vertical","sizes":[30,70],"children":[{"id":"a","tabs":[]},{"id":"b","tabs":[]}]}"""
        val node = PaneNode.parse(CoreJson.parseToJsonElement(json))
        assertEquals(
            LayoutShape.Split(false, listOf(LayoutShape.Pane(1), LayoutShape.Pane(2)), listOf(30.0, 70.0)),
            layoutShape(node),
        )
    }

    @Test
    fun testPhaseMappingAndCounts() {
        assertEquals(SessionPhase.Waiting, SessionPhase.of("waitingInput", exited = false))
        assertEquals(SessionPhase.Running, SessionPhase.of("toolRunning", exited = false))
        assertEquals(SessionPhase.Idle, SessionPhase.of("idle", exited = false))
        assertEquals(SessionPhase.Exited, SessionPhase.of("idle", exited = true))
        val counts = PhaseCounts(listOf(SessionPhase.Idle, SessionPhase.Waiting, SessionPhase.Running, SessionPhase.Running))
        assertEquals(SessionPhase.Waiting, counts.top)
        assertEquals(4, counts.total)
        assertNull(PhaseCounts().top)
        // 「紧急程度」可比较：等待输入 > 运行中 > 空闲 > 已退出
        assertEquals(SessionPhase.Waiting, SessionPhase.entries.max())
        assertTrue(SessionPhase.Running > SessionPhase.Idle && SessionPhase.Idle > SessionPhase.Exited)
        assertEquals(listOf("已退出", "空闲", "运行中", "等待输入"), SessionPhase.entries.map { it.label })
    }

    @Test
    fun testLooseISO8601ParsesMicroseconds() {
        assertNotNull(parseLooseISO8601("2026-11-27T09:59:00.649625+00:00"))
        assertNotNull(parseLooseISO8601("2026-11-27T10:38:45.746Z"))
        assertEquals(Instant.parse("2026-11-27T06:00:00Z"), parseISO8601("2026-11-27T14:00:00+08:00"))
        assertNull(parseISO8601("yesterday"))
    }

    // DesignKit 里的纯函数（iOS 写在 DesignKit.swift）

    @Test
    fun testShortRelative() {
        val now = Instant.parse("2026-11-30T12:00:00Z")
        assertNull(shortRelative(null, now))
        assertEquals("刚刚", shortRelative(now.minusSeconds(59), now))
        assertEquals("刚刚", shortRelative(now.plusSeconds(30), now), "时钟偏差不出现负数")
        assertEquals("3 分钟前", shortRelative(now.minusSeconds(200), now))
        assertEquals("2 小时前", shortRelative(now.minusSeconds(7300), now))
        assertEquals("29 天前", shortRelative(now.minusSeconds(86_400L * 29), now))
        assertEquals("10月1日", shortRelative(Instant.parse("2026-10-01T12:00:00Z"), now, ZoneOffset.UTC))
        assertEquals(Instant.ofEpochMilli(1500), dateFromMillis(1500))
        assertNull(dateFromMillis(null))
    }

    @Test
    fun testAbbreviatePath() {
        assertEquals("~/workspace/cc-pane", abbreviatePath("/Users/dev/workspace/cc-pane"))
        assertEquals("~/code", abbreviatePath("/home/me/code"))
        assertEquals("/opt/tools", abbreviatePath("/opt/tools"))
        assertEquals("C:\\code", abbreviatePath("C:\\code"))
    }
}
