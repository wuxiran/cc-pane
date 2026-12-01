package com.ccpanes.core

import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class MacPrivacyHintTests {
    private fun decode(json: String) = CoreJson.decodeFromString(DeviceInfo.serializer(), json)

    @Test
    fun testDeniedShowsHint() {
        val info = decode("""{"hostname":"mac","macPrivacy":{"fullDiskAccess":"denied"}}""")
        assertTrue(MacPrivacyHint.needsHint(info))
    }

    @Test
    fun testGrantedUnknownOrMissingStaysQuiet() {
        assertFalse(MacPrivacyHint.needsHint(decode("""{"macPrivacy":{"fullDiskAccess":"granted"}}""")))
        assertFalse(MacPrivacyHint.needsHint(decode("""{"macPrivacy":{"fullDiskAccess":"unknown"}}""")))
        // 旧服务端 / Windows / Linux 没有该字段
        assertFalse(MacPrivacyHint.needsHint(decode("""{"hostname":"win"}""")))
        assertFalse(MacPrivacyHint.needsHint(null))
        assertEquals("macPrivacyHint.dismissed.c1", MacPrivacyHint.dismissKey("c1"))
    }
}
