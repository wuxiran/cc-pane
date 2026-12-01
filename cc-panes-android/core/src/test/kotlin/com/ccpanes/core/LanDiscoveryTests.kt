package com.ccpanes.core

import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class LanDiscoveryTests {
    @Test
    fun testPickIPv4PrefersPrivateAndSkipsLoopbackLinkLocal() {
        assertEquals(
            "192.168.1.20",
            LanDiscovery.pickIPv4(listOf("127.0.0.1", "169.254.3.4", "8.8.8.8", "100.101.1.2", "192.168.1.20%en0")),
        )
        assertEquals("100.101.1.2", LanDiscovery.pickIPv4(listOf("8.8.8.8", "100.101.1.2")))
        assertNull(LanDiscovery.pickIPv4(listOf("127.0.0.1", "fe80::1", "garbage")))
        // 模拟器与宿主共用网络栈：回环只作最后选择
        assertEquals("127.0.0.1", LanDiscovery.pickIPv4(listOf("127.0.0.1"), allowLoopback = true))
        assertEquals("10.0.0.8", LanDiscovery.pickIPv4(listOf("127.0.0.1", "10.0.0.8"), allowLoopback = true))
        // 同级保持候选顺序
        assertEquals("10.0.0.8", LanDiscovery.pickIPv4(listOf("10.0.0.8", "192.168.1.3")))
    }

    @Test
    fun testTxtAndMergeDedupByInstance() {
        val txt = mapOf("instanceId" to "abc", "name" to "wuxiran-MBP", "port" to "18081", "version" to "0.13.6")
        val first = LanDiscovery.computer("wuxiran-MBP-abc123", txt, servicePort = 9)
        assertEquals("abc", first.id)
        assertEquals(18081, first.port) // TXT 端口优先

        val resolved = first.copy(host = "192.168.1.20")
        var list = LanDiscovery.merge(emptyList(), resolved)
        // 同一实例再次回报（另一网卡 / 结果刷新，未解析）：不重复、不丢已解析地址
        list = LanDiscovery.merge(list, first)
        assertEquals(1, list.size)
        assertEquals("http://192.168.1.20:18081", list[0].address)

        // 缺 instanceId 退回服务名作键
        val other = LanDiscovery.computer("box", emptyMap(), servicePort = 18080)
        list = LanDiscovery.merge(list, other)
        assertEquals(listOf("box", "abc"), list.map { it.id })
        assertEquals("box", list[0].name)
    }

    /** Android 的 NSD 解析后才有 TXT：条目先按服务名出现，解析完按 instanceId 合并。 */
    @Test
    fun testResolvedEntriesFoldIntoOneComputerPerInstance() {
        val txt = mapOf("instanceId" to "abc", "name" to "wuxiran-MBP", "port" to "18081")
        val pending = LanDiscovery.computer("wuxiran-MBP-abc123", emptyMap(), null)
        assertEquals("wuxiran-MBP-abc123", pending.id)
        assertNull(pending.address)

        val wifi = LanDiscovery.resolved("wuxiran-MBP-abc123", txt, servicePort = 9, candidates = listOf("fe80::1%wlan0", "192.168.1.20"))
        val loopbackOnly = LanDiscovery.resolved("wuxiran-MBP-abc123 (2)", txt, servicePort = 9, candidates = listOf("127.0.0.1"))
        assertEquals("192.168.1.20", wifi.host)
        assertTrue(loopbackOnly.resolveFailed)

        // 两个网卡各回报一条：合成一台，已解析的地址不被解析失败的那条冲掉
        val list = LanDiscovery.list(listOf(wifi, loopbackOnly))
        assertEquals(1, list.size)
        assertEquals("http://192.168.1.20:18081", list[0].address)
        assertEquals(false, list[0].resolveFailed)

        val failedOnly = LanDiscovery.list(listOf(loopbackOnly))
        assertTrue(failedOnly.single().resolveFailed)
        assertNull(failedOnly.single().address)
    }

    @Test
    fun testNamesSortNaturally() {
        val names = listOf("mac 10", "Mac 2", "box").map { LanDiscovery.computer(it, emptyMap(), 1) }
        assertEquals(listOf("box", "Mac 2", "mac 10"), LanDiscovery.list(names).map { it.name })
    }
}
