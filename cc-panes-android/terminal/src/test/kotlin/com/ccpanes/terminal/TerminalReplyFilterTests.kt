package com.ccpanes.terminal

import org.junit.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class TerminalReplyFilterTests {
    @Test
    fun testAutomaticRepliesAreDropped() {
        for (reply in listOf(
            "\u001b[?1;2c", "\u001b[>0;276;0c", "\u001b[12;40R", "\u001b[0n",
            "\u001b[?2026;2\$y", "\u001b[?0u", "\u001b]11;rgb:0000/0000/0000\u0007",
            "\u001b]10;rgb:ffff/ffff/ffff\u001b\\", "\u001bP>|SwiftTerm\u001b\\",
            // libvterm：DA2、DECXCPR、DECRQSS 应答
            "\u001b[>0;100;0c", "\u001b[?12;40R", "\u001bP1\$r0m\u001b\\",
        )) {
            assertTrue(TerminalReplyFilter.isAutomaticReply(reply), reply.replace("\u001b", "ESC"))
        }
    }

    @Test
    fun testUserKeysPass() {
        for (key in listOf("a", "\r", "\u001b", "\u001b[A", "\u001bOB", "\u001b[15~", "\u001b[1;5D", "\u0003", "中文", "\u001b[Z", "\u001b[200~ls\u001b[201~")) {
            assertFalse(TerminalReplyFilter.isAutomaticReply(key), key.replace("\u001b", "ESC"))
        }
    }
}
