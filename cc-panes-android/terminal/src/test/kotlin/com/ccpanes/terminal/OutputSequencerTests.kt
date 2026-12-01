package com.ccpanes.terminal

import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

private typealias Frame = OutputSequencer.OutputFrame

class OutputSequencerTests {
    @Test
    fun testBufferedFramesCoveredBySnapshotAreDropped() {
        val s = OutputSequencer()
        assertNull(s.accept(Frame("abc", 3)))
        assertNull(s.accept(Frame("def", 6)))
        assertEquals("", s.snapshotApplied(6))
    }

    @Test
    fun testStraddlingFrameIsTrimmed() {
        val s = OutputSequencer()
        s.accept(Frame("abcdef", 6))
        assertEquals("ef", s.snapshotApplied(4))
    }

    @Test
    fun testLiveFramesAfterSnapshotPassAndDuplicatesDrop() {
        val s = OutputSequencer()
        assertEquals("", s.snapshotApplied(10))
        assertEquals("xy", s.accept(Frame("xy", 12)))
        assertNull(s.accept(Frame("xy", 12)))
        assertEquals("z", s.accept(Frame("z", 13)))
    }

    @Test
    fun testTrimRespectsUtf8Boundary() {
        // "中" 是 3 字节；快照恰好截在它中间时不能吐出半个字符
        val frame = Frame("a中b", 5)
        assertEquals("b", OutputSequencer.trim(frame, after = 2, buffered = true))
        assertEquals("中b", OutputSequencer.trim(frame, after = 1, buffered = true))
    }

    @Test
    fun testLegacySnapshotWithoutSeqDropsBufferAndPassesLive() {
        val s = OutputSequencer()
        s.accept(Frame("old", null))
        assertEquals("", s.snapshotApplied(null))
        assertEquals("new", s.accept(Frame("new", null)))
    }

    /** 缓冲帧跨过快照末尾后，后续实时帧按推进后的游标去重（Android 补充）。 */
    @Test
    fun testBufferedFramesAdvanceCursorForLiveFrames() {
        val s = OutputSequencer()
        s.accept(Frame("abc", 3))
        s.accept(Frame("def", 6))
        s.accept(Frame("ghi", 9))
        assertEquals("efghi", s.snapshotApplied(4))
        assertEquals(9L, s.snapshotEnd)
        assertNull(s.accept(Frame("ghi", 9)))
        assertEquals("j", s.accept(Frame("ij", 10)))
        s.reset()
        assertNull(s.snapshotEnd)
        assertNull(s.accept(Frame("k", 11)))
    }
}
