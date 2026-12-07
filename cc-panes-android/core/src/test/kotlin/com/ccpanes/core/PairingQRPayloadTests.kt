package com.ccpanes.core

import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/** 桌面端配对二维码内容解析（DevicePairingQr.tsx → PairingQRPayload），用例同 iOS PairingQRPayloadTests。 */
class PairingQRPayloadTests {
    @Test
    fun testQRPayloadFromDesktopURLWithCode() {
        assertEquals(
            PairingQRPayload("http://192.168.1.10:18080", "012345"),
            PairingQRPayload.parse(" http://192.168.1.10:18080/?pair=012345 \n"),
        )
        assertEquals(
            PairingQRPayload("https://mac.tail1234.ts.net", "123456"),
            PairingQRPayload.parse("https://mac.tail1234.ts.net/login?code=123-456#x"),
        )
    }

    @Test
    fun testQRPayloadAddressOnlyFromOlderDesktop() {
        assertEquals(PairingQRPayload("http://192.168.1.10:18080", null), PairingQRPayload.parse("http://192.168.1.10:18080"))
        assertEquals(
            PairingQRPayload("http://[fe80::1]:18080", null),
            PairingQRPayload.parse("http://[fe80::1]:18080/?pair=12"),
            "坏码丢弃，地址照用",
        )
    }

    @Test
    fun testQRPayloadCustomScheme() {
        assertEquals(
            PairingQRPayload("http://10.0.0.5:18080", "654321"),
            PairingQRPayload.parse("ccpanes://pair?host=http%3A%2F%2F10.0.0.5%3A18080&code=654321"),
        )
        assertNull(PairingQRPayload.parse("ccpanes://pair?code=654321"))
    }

    @Test
    fun testQRPayloadRejectsForeignCodes() {
        for (raw in listOf("", "hello", "WIFI:S:home;T:WPA;P:x;;", "ftp://192.168.1.10", "http://", "mailto:a@b.c")) {
            assertNull(PairingQRPayload.parse(raw), raw)
        }
    }
}
