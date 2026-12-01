package com.ccpanes.terminal

import org.junit.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/** 终端按键栏：锁住字节映射与布局（Claude Code / Codex 常用组合键必须一键可达）。 */
class TerminalKeyBarTests {
    private fun bytes(id: String): ByteArray? =
        (TerminalKeyBarLayout.spec(id)?.action as? TerminalKeyAction.Send)?.bytes

    private fun b(vararg values: Int) = ByteArray(values.size) { values[it].toByte() }

    private fun utf8(s: String) = s.toByteArray(Charsets.UTF_8)

    @Test
    fun testControlComboBytes() {
        assertContentEquals(b(0x03), bytes("ctrl-c"))
        assertContentEquals(utf8("\u001b[Z"), bytes("shift-tab"))
        assertContentEquals(b(0x1b, 0x5b, 0x5a), bytes("shift-tab"))
        assertContentEquals(b(0x0f), bytes("ctrl-o"))
        assertContentEquals(b(0x12), bytes("ctrl-r"))
        assertContentEquals(b(0x04), bytes("ctrl-d"))
        assertContentEquals(b(0x0c), bytes("ctrl-l"))
        assertContentEquals(b(0x1b), bytes("esc"))
        assertContentEquals(b(0x09), bytes("tab"))
        assertContentEquals(b(0x7e), bytes("~"))
        assertContentEquals(b(0x7c), bytes("|"))
        assertContentEquals(b(0x2f), bytes("/"))
        assertContentEquals(b(0x2d), bytes("-"))
    }

    @Test
    fun testControlHelper() {
        assertEquals(0x01.toByte(), TerminalKeyBarLayout.control('a'))
        assertEquals(0x03.toByte(), TerminalKeyBarLayout.control('C'))
        assertEquals(0x1a.toByte(), TerminalKeyBarLayout.control('z'))
    }

    @Test
    fun testFunctionKeysMatchXterm() {
        assertContentEquals(utf8("\u001bOP"), bytes("f1"))
        assertContentEquals(utf8("\u001bOS"), bytes("f4"))
        assertContentEquals(utf8("\u001b[15~"), bytes("f5"))
        assertContentEquals(utf8("\u001b[19~"), bytes("f8"))
    }

    @Test
    fun testLayoutPriorities() {
        // ⌃C 固定在左端，任何宽度都不会滚走
        assertEquals(listOf("esc", "ctrl-c"), TerminalKeyBarLayout.leading.map { it.id })
        assertTrue(TerminalKeyBarLayout.spec("ctrl-c")?.emphasized == true)
        // 常用页：组合键排在符号键之前，F 键不在常用页
        val primary = TerminalKeyBarLayout.primary.map { it.id }
        assertEquals(
            listOf("shift-tab", "ctrl-o", "ctrl-r", "tab"), primary.take(4),
            "窄屏不滑动可见的前几个必须是 Claude Code 组合键",
        )
        assertTrue("ctrl-d" in primary && "ctrl-l" in primary)
        assertFalse(primary.any { it.startsWith("f") && it.length <= 3 })
        assertEquals("more", primary.last())
        // 更多页：F1–F8 + 手势 + 返回
        val more = TerminalKeyBarLayout.more.map { it.id }
        assertEquals("back", more.first())
        assertEquals((1..8).map { "f$it" }, more.filter { it.startsWith("f") })
        assertTrue("touch" in more)
        // 方向键 + 收键盘固定在右端
        assertEquals(listOf("left", "down", "up", "right", "hide"), TerminalKeyBarLayout.trailing.map { it.id })
        assertEquals(TerminalKeyAction.DismissKeyboard, TerminalKeyBarLayout.spec("hide")?.action)
        assertEquals(TerminalKeyAction.CtrlModifier, TerminalKeyBarLayout.spec("ctrl")?.action)
    }

    @Test
    fun testIdsAreUnique() {
        val ids = TerminalKeyBarLayout.all.map { it.id }
        assertEquals(ids.size, ids.toSet().size)
        assertTrue(TerminalKeyBarLayout.all.all { it.accessibility.isNotEmpty() })
    }

    // region 粘滞 ctrl 作用到按键栏自己的键

    @Test
    fun testStickyControlFoldsSinglePrintableByte() {
        val apply = TerminalKeyBarLayout::applyingControl
        assertContentEquals(b(0x0f), apply(utf8("/")))
        assertContentEquals(b(0x0d), apply(utf8("-")))
        assertContentEquals(b(0x1e), apply(utf8("~")))
        assertContentEquals(b(0x1c), apply(utf8("|")))
        assertContentEquals(b(0x03), apply(utf8("c")))
    }

    @Test
    fun testStickyControlLeavesOtherKeysAlone() {
        val apply = TerminalKeyBarLayout::applyingControl
        assertContentEquals(b(0x1b), apply(b(0x1b)), "esc 本身是控制字节")
        assertContentEquals(b(0x03), apply(b(0x03)), "⌃C 不会被二次折叠")
        assertContentEquals(b(0x09), apply(b(0x09)))
        assertContentEquals(b(0x1b, 0x5b, 0x5a), apply(b(0x1b, 0x5b, 0x5a)), "⇧Tab 多字节序列原样发")
        assertContentEquals(TerminalKeyBarLayout.functionKey(5), apply(TerminalKeyBarLayout.functionKey(5)))
        assertContentEquals(b(0x7f), apply(b(0x7f)))
        assertContentEquals(b(), apply(b()))
    }

    @Test
    fun testControlBadgeShownOnlyWhenCtrlKeyIsOffPage() {
        val more = assertNotNull(TerminalKeyBarLayout.spec("more"))
        val back = assertNotNull(TerminalKeyBarLayout.spec("back"))
        val f1 = assertNotNull(TerminalKeyBarLayout.spec("f1"))
        assertTrue(
            TerminalKeyBarLayout.showsControlBadge(back, TerminalKeyPage.More, controlLocked = true),
            "「更多」页看不到 ctrl 键：在返回键上标出锁定",
        )
        assertFalse(TerminalKeyBarLayout.showsControlBadge(back, TerminalKeyPage.More, controlLocked = false))
        assertFalse(
            TerminalKeyBarLayout.showsControlBadge(more, TerminalKeyPage.Primary, controlLocked = true),
            "常用页 ctrl 键自己高亮，不重复标",
        )
        assertFalse(TerminalKeyBarLayout.showsControlBadge(f1, TerminalKeyPage.More, controlLocked = true), "只挂在翻页键上")
    }

    // endregion

    /** 设置 →「按键栏」：自动 = 有实体键盘时隐藏（iOS 无对应用例，Android 补充）。 */
    @Test
    fun testKeyBarModeFollowsHardwareKeyboard() {
        assertTrue(TerminalKeyBarMode.Auto.showsKeyBar(hardwareKeyboard = false))
        assertFalse(TerminalKeyBarMode.Auto.showsKeyBar(hardwareKeyboard = true))
        assertTrue(TerminalKeyBarMode.Always.showsKeyBar(hardwareKeyboard = true))
        assertFalse(TerminalKeyBarMode.Never.showsKeyBar(hardwareKeyboard = false))
        val store = com.ccpanes.core.MemoryKeyValueStore()
        assertEquals(TerminalKeyBarMode.Auto, TerminalKeyBarMode.current(store))
        store.set(TerminalKeyBarMode.key, "never")
        assertEquals(TerminalKeyBarMode.Never, TerminalKeyBarMode.current(store))
    }
}
