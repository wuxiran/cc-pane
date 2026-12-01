package com.ccpanes.core

import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runTest

@OptIn(ExperimentalCoroutinesApi::class)
class AddressBookTests {
    @Test
    fun testKinds() {
        assertEquals(AddressBook.Kind.Lan, AddressBook.kind("192.168.1.10:18080"))
        assertEquals(AddressBook.Kind.Lan, AddressBook.kind("http://10.0.0.2"))
        assertEquals(AddressBook.Kind.Lan, AddressBook.kind("http://172.20.1.1"))
        assertEquals(AddressBook.Kind.Lan, AddressBook.kind("http://127.0.0.1:18080"))
        assertEquals(AddressBook.Kind.Lan, AddressBook.kind("http://mac.local:18080"))
        assertEquals(AddressBook.Kind.Lan, AddressBook.kind("http://[::1]:18080"))
        assertEquals(AddressBook.Kind.Tailscale, AddressBook.kind("http://100.101.102.103:18080"))
        assertEquals(AddressBook.Kind.Tailscale, AddressBook.kind("https://mac.tail1234.ts.net"))
        assertEquals(AddressBook.Kind.Other, AddressBook.kind("http://100.20.0.1"), "100.x 只有 64-127 段是 CGNAT")
        assertEquals(AddressBook.Kind.Other, AddressBook.kind("https://example.com"))
    }

    @Test
    fun testOrderedPutsLanFirstAndKeepsInsertionOrder() {
        val list = listOf("http://100.64.0.1", "https://example.com", "http://192.168.1.2", "http://10.0.0.3")
        assertEquals(
            listOf("http://192.168.1.2", "http://10.0.0.3", "http://100.64.0.1", "https://example.com"),
            AddressBook.ordered(list),
        )
    }

    @Test
    fun testServerURLNormalization() {
        assertEquals("http://192.168.1.2:18080", AddressBook.normalize("192.168.1.2:18080/")?.addressString)
        assertEquals("https://box.tail.ts.net/ccpanes", AddressBook.normalize(" https://box.tail.ts.net/ccpanes// ")?.addressString)
        assertNull(AddressBook.normalize("ftp://x"))
        assertNull(AddressBook.normalize("   "))
    }

    // region 择优

    private fun fake(table: Map<String, Pair<Int, Boolean>>): Probe = { url ->
        val (ms, ok) = table[url.addressString] ?: (0 to false)
        delay(ms.milliseconds)
        ok
    }

    @Test
    fun testLanWinsWithinHeadStartEvenIfTailscaleIsFaster() = runTest {
        val probe = fake(mapOf("http://192.168.1.2" to (300 to true), "http://100.64.0.1" to (5 to true)))
        val best = AddressProbe.pickBest(listOf("http://100.64.0.1", "http://192.168.1.2"), probe = probe)
        assertEquals("http://192.168.1.2", best?.addressString)
    }

    @Test
    fun testFallbackWinsWhenLanIsTooSlow() = runTest {
        val probe = fake(mapOf("http://192.168.1.2" to (2000 to true), "http://100.64.0.1" to (5 to true)))
        val best = AddressProbe.pickBest(listOf("http://192.168.1.2", "http://100.64.0.1"), probe = probe)
        assertEquals("http://100.64.0.1", best?.addressString)
        assertEquals(505, currentTime, "领跑 500ms 后才开探 Tailscale；胜出后不等慢的局域网探测")
    }

    @Test
    fun testFallbackStartsImmediatelyWhenLanFailsFast() = runTest {
        val probe = fake(mapOf("http://192.168.1.2" to (0 to false), "http://100.64.0.1" to (5 to true)))
        val best = AddressProbe.pickBest(listOf("http://192.168.1.2", "http://100.64.0.1"), headStart = 3.seconds, probe = probe)
        assertEquals("http://100.64.0.1", best?.addressString)
        assertTrue(currentTime < 1000, "局域网全挂不必等满领跑时间")
    }

    @Test
    fun testAllOfflineReturnsNil() = runTest {
        val best = AddressProbe.pickBest(
            listOf("http://192.168.1.2", "http://100.64.0.1"), headStart = 50.milliseconds, probe = fake(emptyMap()),
        )
        assertNull(best)
        assertNull(AddressProbe.pickBest(emptyList(), probe = fake(emptyMap())))
    }

    @Test
    fun testFallbackOnlyAddressesDoNotWaitForHeadStart() = runTest {
        val best = AddressProbe.pickBest(listOf("http://100.64.0.1"), probe = fake(mapOf("http://100.64.0.1" to (5 to true))))
        assertEquals("http://100.64.0.1", best?.addressString)
        assertEquals(5, currentTime)
    }

    @Test
    fun testProbeAllReportsEachAddress() = runTest {
        val probe = fake(mapOf("http://192.168.1.2" to (10 to true)))
        assertEquals(
            mapOf("http://192.168.1.2" to true, "http://100.64.0.1" to false, "ftp://bad" to false),
            AddressProbe.probeAll(listOf("http://192.168.1.2", "http://100.64.0.1", "ftp://bad"), probe),
        )
    }

    // endregion

    // region 持久化 / 迁移

    @Test
    fun testMigratesLegacyServerURL() {
        val defaults = MemoryKeyValueStore()
        defaults.set(ComputerBookStore.LEGACY_SERVER_KEY, "http://192.168.1.10:18080/")
        val loaded = ComputerBookStore(defaults).load()
        assertEquals(1, loaded.computers.size)
        assertEquals(listOf("http://192.168.1.10:18080"), loaded.computers[0].addresses)
        assertEquals("192.168.1.10", loaded.computers[0].name)
        assertFalse(loaded.computers[0].isPaired)
        assertEquals(loaded.computers[0].id, loaded.currentId)
        // 迁移只发生一次：再读得到同一条
        assertEquals(loaded, ComputerBookStore(defaults).load())
    }

    @Test
    fun testRoundTripAndStaleCurrentId() {
        val store = ComputerBookStore(MemoryKeyValueStore())
        assertEquals(ComputerBookStore.Loaded(emptyList()), store.load())
        val a = Computer(
            id = "a", name = "家里", addresses = listOf("http://192.168.1.2:18080", "http://100.64.0.1:18080"),
            tokenAccount = "a", lastSeen = java.time.Instant.ofEpochMilli(1_700_000_000_123),
        )
        val b = Computer(id = "b", name = "公司", addresses = listOf("http://10.0.0.2:18080"))
        store.save(listOf(a, b), currentId = "b")
        assertEquals(ComputerBookStore.Loaded(listOf(a, b), "b"), store.load())
        store.save(listOf(a), currentId = "gone")
        assertEquals("a", store.load().currentId)
    }

    @Test
    fun testCorruptListFallsBackToEmpty() {
        val defaults = MemoryKeyValueStore(mapOf(ComputerBookStore.LIST_KEY to "{not json"))
        assertEquals(ComputerBookStore.Loaded(emptyList()), ComputerBookStore(defaults).load())
    }

    // endregion
}
