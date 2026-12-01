package com.ccpanes.core

import java.time.Instant
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.builtins.ListSerializer

/** 首页外壳里属于 :core 的部分：多电脑命名 / 去重。（统一搜索、状态条、tab、ConnectionHub 的用例在 :app。） */
class HomeShellTests {
    // region 命名

    @Test
    fun testSameHostReleaseAndDevGetDistinctNames() {
        val release = Computer(
            id = "r", name = "127.0.0.1", addresses = listOf("http://127.0.0.1:18080"),
            hostname = "wuxirandeMBP-6", isDevInstance = false,
        )
        val dev = Computer(
            id = "d", name = "127.0.0.1", addresses = listOf("http://127.0.0.1:18081"),
            hostname = "wuxirandeMBP-6", isDevInstance = true,
        )
        val names = ComputerNaming.displayNames(listOf(release, dev))
        assertEquals("wuxirandeMBP-6", names["r"])
        assertEquals("wuxirandeMBP-6 · 开发版", names["d"])
    }

    @Test
    fun testUnknownHostsFallBackToHostPortAndStayUnique() {
        val a = Computer(id = "a", name = "127.0.0.1", addresses = listOf("http://127.0.0.1:18080"))
        val b = Computer(id = "b", name = "127.0.0.1", addresses = listOf("http://127.0.0.1:18081"))
        val names = ComputerNaming.displayNames(listOf(a, b))
        assertEquals("127.0.0.1:18080", names["a"])
        assertEquals("127.0.0.1:18081", names["b"])
    }

    @Test
    fun testSameNameNoDevFlagGetsPortSuffix() {
        val a = Computer(id = "a", name = "", addresses = listOf("http://10.0.0.2:18080"), hostname = "mac")
        val b = Computer(id = "b", name = "", addresses = listOf("http://10.0.0.3:18090"), hostname = "mac")
        val names = ComputerNaming.displayNames(listOf(a, b))
        assertEquals("mac :18080", names["a"])
        assertEquals("mac :18090", names["b"])
    }

    @Test
    fun testUserNameWinsOverHostname() {
        val a = Computer(id = "a", name = "公司台式机", addresses = listOf("http://10.0.0.2:18080"), hostname = "DESKTOP-X")
        assertEquals("公司台式机", ComputerNaming.displayNames(listOf(a))["a"])
        assertFalse(ComputerNaming.isAutoName(a))
    }

    @Test
    fun testAutoNamesAndPrimaryAddress() {
        val c = Computer(id = "a", name = "mac.local:18080", addresses = listOf("https://mac.tail1.ts.net", "http://mac.local:18080"))
        assertTrue(ComputerNaming.isAutoName(c), "host:port 充当的名字不是用户起的")
        assertEquals("http://mac.local:18080", ComputerNaming.primaryAddress(c), "没有 lastAddress 时取局域网优先")
        assertEquals("https://mac.tail1.ts.net", ComputerNaming.primaryAddress(c.copy(lastAddress = "https://mac.tail1.ts.net")))
        assertEquals("mac.tail1.ts.net", ComputerNaming.hostPort("https://mac.tail1.ts.net"), "默认端口不显示")
        assertNull(ComputerNaming.hostPort(null))
        assertTrue(ComputerNaming.isAutoName(c.copy(name = "我的电脑")))
    }

    @Test
    fun testDevDetectionFromDefaultCwd() {
        assertTrue(ComputerNaming.isDev(DeviceInfo(defaultCwd = "/Users/x/.cc-panes-dev")))
        assertFalse(ComputerNaming.isDev(DeviceInfo(defaultCwd = "/Users/x/.cc-panes")))
    }

    // endregion

    // region 去重

    @Test
    fun testDedupeMergesSameInstanceKeepingToken() {
        val lan = Computer(
            id = "lan", name = "192.168.1.2", addresses = listOf("http://192.168.1.2:18080"), instanceId = "inst-1",
            lastSeen = Instant.ofEpochSecond(10), keepConnected = false,
        )
        val ts = Computer(
            id = "ts", name = "家里", addresses = listOf("http://100.70.0.1:18080"), tokenAccount = "ts",
            instanceId = "inst-1", lastSeen = Instant.ofEpochSecond(20), keepConnected = true,
        )
        val other = Computer(id = "o", name = "o", addresses = listOf("http://10.0.0.9:18080"))
        val result = ComputerDedupe.merge(listOf(lan, other, ts))
        assertEquals(listOf("lan", "o"), result.computers.map { it.id })
        assertEquals(listOf("ts"), result.removed)
        assertEquals(listOf("http://192.168.1.2:18080", "http://100.70.0.1:18080"), result.computers[0].addresses)
        assertEquals("ts", result.computers[0].tokenAccount, "带令牌的身份保留")
        assertEquals("家里", result.computers[0].name, "用户起的名字保留")
        assertEquals(Instant.ofEpochSecond(20), result.computers[0].lastSeen)
        assertEquals(true, result.computers[0].keepConnected, "任一条开着「保持连接」就保持")
    }

    @Test
    fun testDedupeIgnoresMissingInstanceId() {
        val a = Computer(id = "a", name = "a", addresses = listOf("http://127.0.0.1:18080"))
        val b = Computer(id = "b", name = "b", addresses = listOf("http://127.0.0.1:18081"), instanceId = "")
        assertEquals(2, ComputerDedupe.merge(listOf(a, b)).computers.size)
    }

    @Test
    fun testLegacyComputerDecodesAsKeepConnected() {
        val json = """[{"id":"a","name":"n","addresses":["http://1.2.3.4:1"]}]"""
        val list = CoreJson.decodeFromString(ListSerializer(Computer.serializer()), json)
        assertTrue(list[0].isEnabled)
        assertNull(list[0].instanceId)
    }

    // endregion
}
