package com.ccpanes.android

import com.ccpanes.contacts.MockContactsService
import com.ccpanes.core.Computer
import com.ccpanes.core.ComputerBookStore
import com.ccpanes.core.MemoryKeyValueStore
import com.ccpanes.core.MemorySecretStore
import com.ccpanes.core.PairResult
import com.ccpanes.core.PairingError
import com.ccpanes.core.Probe
import com.ccpanes.core.TokenVault
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runTest
import org.junit.Test

/** iOS `AddressBookTests` / `PairingTests` 里依赖 AppModel 的用例（地址簿、令牌、配对、连接状态）。 */
class AppModelTests {
    private fun model(
        scope: CoroutineScope,
        defaults: MemoryKeyValueStore = MemoryKeyValueStore(),
        secrets: MemorySecretStore = MemorySecretStore(),
        args: LaunchArgs = LaunchArgs.None,
        pairer: Pairer = { _, _, _ -> throw PairingError.Rejected },
        probe: Probe = { false },
    ) = AppModel(
        scope = scope, store = ComputerBookStore(defaults), vault = TokenVault(secrets), probe = probe, args = args,
        deviceName = "测试机", contactsService = MockContactsService.shared, pairer = pairer,
    )

    private val home = Computer(id = "a", name = "家里", addresses = listOf("http://192.168.1.2:18080"), tokenAccount = "a")
    private val office = Computer(id = "b", name = "公司", addresses = listOf("http://10.0.0.2:18080"))

    @Test
    fun testAppModelRemoveDeletesKeychainItem() {
        val defaults = MemoryKeyValueStore()
        val secrets = MemorySecretStore(mapOf("a" to "ccp_dev_a"))
        ComputerBookStore(defaults).save(listOf(home, office), "a")
        val model = model(TestScope(), defaults, secrets)
        model.rename("b", "  公司 Mac  ")
        assertTrue(model.addAddress("b", "100.70.0.1:18080"))
        assertFalse(model.addAddress("b", "http://100.70.0.1:18080"), "重复地址")
        model.remove("a")
        assertTrue(secrets.all.isEmpty())
        assertEquals("b", model.currentId)
        val reloaded = ComputerBookStore(defaults).load()
        assertEquals(listOf("公司 Mac"), reloaded.computers.map { it.name })
        assertEquals(listOf("http://10.0.0.2:18080", "http://100.70.0.1:18080"), reloaded.computers[0].addresses)
    }

    @Test
    fun testConnectWithMissingTokenAsksForRepair() = runTest {
        val defaults = MemoryKeyValueStore()
        ComputerBookStore(defaults).save(listOf(home), "a")
        val model = model(this, defaults, probe = { true })
        model.connect()
        assertEquals(AppModel.State.TokenRejected, model.state)
    }

    @Test
    fun testConnectOfflineComputer() = runTest {
        val defaults = MemoryKeyValueStore()
        ComputerBookStore(defaults).save(listOf(office.copy(id = "a")), "a")
        val model = model(this, defaults)
        model.connect()
        assertEquals(AppModel.Reachability.Offline, model.reachability["a"])
        assertIs<AppModel.State.Failed>(model.state)
    }

    @Test
    fun testAddressBookEditsKeepHubInSync() {
        val defaults = MemoryKeyValueStore()
        ComputerBookStore(defaults).save(listOf(home, office), "a")
        val model = model(TestScope(), defaults)
        assertTrue(model.showsHome, "地址簿非空即进首页")
        assertEquals(listOf("a", "b"), model.hub.links.map { it.id })
        model.setKeepConnected("b", false)
        assertEquals(listOf("a"), model.hub.links.map { it.id })
        assertEquals(false, ComputerBookStore(defaults).load().computers[1].keepConnected)
        model.rename("a", "   ")
        assertEquals("家里", model.computers[0].name, "空名字不生效")
        model.removeAddress("a", "http://192.168.1.2:18080")
        assertEquals(1, model.computers[0].addresses.size, "最后一条地址不能删")
        assertFalse(model.addAddress("a", "   "), "无效地址")
        model.remove("a")
        model.remove("b")
        assertFalse(model.showsHome)
        assertNull(model.currentId)
        assertTrue(model.hub.links.isEmpty())
    }

    @Test
    fun testLocalOnlyShowsHomeAndPersists() {
        val defaults = MemoryKeyValueStore()
        val model = model(TestScope(), defaults)
        assertFalse(model.showsHome)
        model.localOnly = true
        assertTrue(model.showsHome)
        assertTrue(model(TestScope(), defaults).localOnly, "重启后仍是只用本机")
        assertTrue(model(TestScope(), args = LaunchArgs(mapOf("localMock" to "YES"))).localOnly)
    }

    @Test
    fun testAddDirectRecordsEachAddressAndDirectOnlyPausesOthers() {
        val defaults = MemoryKeyValueStore()
        ComputerBookStore(defaults).save(listOf(office), "b")
        val model = model(TestScope(), defaults, args = LaunchArgs(mapOf("directOnly" to "YES")))
        model.addDirect(listOf("127.0.0.1:18081", "http://127.0.0.1:18080/", "not a url ^"))
        assertEquals(
            listOf("http://10.0.0.2:18080", "http://127.0.0.1:18081", "http://127.0.0.1:18080"),
            model.computers.map { it.addresses.single() },
        )
        assertEquals(AppModel.State.Connected, model.state)
        assertEquals(2, model.hub.links.size, "directOnly：地址簿里其他电脑暂停")
        assertEquals(false, model.computers[0].keepConnected)
        model.addDirect(listOf("http://127.0.0.1:18081"))
        assertEquals(3, model.computers.size, "同一地址不重复建电脑")
    }

    @Test
    fun testPairRejectsInvalidAddressAndReportsPairingErrors() = runTest {
        val model = model(this)
        model.pair("", "123456")
        assertEquals("电脑地址无效", model.pairError)
        assertIs<AppModel.State.Failed>(model.state)
        model.pair("192.168.1.9:18080", "123456")
        assertEquals(PairingError.Rejected.message, model.pairError)
        assertFalse(model.pairingBusy)
        assertTrue(model.computers.isEmpty(), "配对失败不留下电脑")
    }

    @Test
    fun testPairStoresTokenUnderComputerId() = runTest {
        val secrets = MemorySecretStore()
        var reported = ""
        val model = model(this, secrets = secrets, pairer = { _, code, name ->
            reported = "$code/$name"
            PairResult(token = "ccp_dev_new", hostname = "studio")
        })
        // 127.0.0.1:1 没有服务：配对（注入）成功，随后的 /api/auth/status 连不上
        model.pair("127.0.0.1:1", "123456")
        assertEquals("123456/测试机", reported)
        val computer = model.computers.single()
        assertEquals("studio", computer.name)
        assertEquals(computer.id, computer.tokenAccount)
        assertEquals(mapOf(computer.id to "ccp_dev_new"), secrets.all)
        assertEquals(computer.id, model.currentId)
        assertNull(model.pairError)
        assertIs<AppModel.State.Failed>(model.state)
        // 重新配对同一地址：复用同一条
        model.pair("http://127.0.0.1:1/", "654321")
        assertEquals(1, model.computers.size)
    }
}
