package com.ccpanes.android

import com.ccpanes.android.home.HomeStatusModel
import com.ccpanes.android.home.SearchCorpus
import com.ccpanes.chat.AcpService
import com.ccpanes.contacts.BotContact
import com.ccpanes.contacts.BotRemoteChange
import com.ccpanes.contacts.ContactNode
import com.ccpanes.contacts.ContactsService
import com.ccpanes.contacts.NodeDirectory
import com.ccpanes.contacts.NodeStatus
import com.ccpanes.core.Computer
import com.ccpanes.core.MemorySecretStore
import com.ccpanes.core.TokenVault
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.test.runTest
import org.junit.Test

/** 底部状态条的数据与点按动作（iOS `HomeStatusModel`）。 */
class HomeStatusModelTests {
    @Test
    fun testNoComputersOpensComputerPanel() = runTest {
        val hub = ConnectionHub(this, TokenVault(MemorySecretStore()), probe = { false }, contactsService = EmptyContactsService)
        val router = HomeRouter()
        val model = HomeStatusModel(hub, router, local = null, scope = this)
        assertEquals(HomeStatus(HomeStatus.Level.Warning, "没有保持连接的电脑", "点按添加", 0), model.status)
        assertTrue(SearchCorpus.build(hub, null).computers.isEmpty())
        model.tapped()
        assertEquals(ComputerSheetPage.Computers, router.sheet)
    }

    @Test
    fun testOfflineComputerShowsWarningAndTapReconnects() = runTest {
        var probes = 0
        val hub = ConnectionHub(
            this, TokenVault(MemorySecretStore()),
            probe = {
                probes += 1
                false
            },
            contactsService = EmptyContactsService,
        )
        hub.sync(listOf(Computer(id = "a", name = "家里", addresses = listOf("http://10.0.0.1:1"))))
        val router = HomeRouter()
        val model = HomeStatusModel(hub, router, local = null, scope = this)
        assertEquals(HomeStatus(HomeStatus.Level.Connecting, "家里", "连接中…", 0), model.status)
        hub.cycle()
        assertEquals(HomeStatus(HomeStatus.Level.Warning, "家里", "离线", 0), model.status)
        assertEquals(1, probes)
        model.tapped()
        testScheduler.advanceUntilIdle()
        assertEquals(2, probes, "点按状态条立即重连，不等退避到期")
        assertNull(router.sheet)
        assertEquals(2, hub.links[0].failures)
    }

    @Test
    fun testUnpairedTokenOpensComputerPanelInsteadOfRetrying() = runTest {
        val hub = ConnectionHub(this, TokenVault(MemorySecretStore()), probe = { true }, contactsService = EmptyContactsService)
        // 已配对但密钥库里没有令牌：令牌失效，重试也没用
        hub.sync(listOf(Computer(id = "a", name = "家里", addresses = listOf("http://10.0.0.1:1"), tokenAccount = "a")))
        hub.cycle()
        assertEquals(ComputerLink.Status.Unauthorized, hub.links[0].status)
        val router = HomeRouter()
        val model = HomeStatusModel(hub, router, local = null, scope = this)
        assertEquals("令牌失效", model.status.detail)
        model.tapped()
        assertEquals(ComputerSheetPage.Computers, router.sheet)
        hub.cycle()
        assertEquals(1, hub.links[0].failures, "令牌失效不自动重试")
    }

    @Test
    fun testSimulateOfflineOnlyChangesTheDisplay() = runTest {
        val hub = ConnectionHub(this, TokenVault(MemorySecretStore()), probe = { false }, contactsService = EmptyContactsService)
        hub.sync(listOf(Computer(id = "a", name = "家里", addresses = listOf("http://10.0.0.1:1"))))
        val model = HomeStatusModel(hub, HomeRouter(), local = null, scope = this, simulateOffline = true)
        assertEquals("离线", model.status.detail)
        assertEquals(ComputerLink.Status.Connecting, hub.links[0].status)
    }
}

/** 没有任何 Bot 的通讯录（状态条的待审批数只来自对话）。 */
private object EmptyContactsService : ContactsService {
    override val canEditPolicy: Boolean get() = false

    override fun nodes(computers: List<Computer>, currentId: String?): List<ContactNode> = emptyList()

    override suspend fun directory(node: ContactNode): NodeDirectory = NodeDirectory(NodeStatus.Offline)

    override suspend fun chatService(contact: BotContact, node: ContactNode): AcpService? = null

    override suspend fun beginRefresh() = Unit

    override suspend fun update(change: BotRemoteChange, contact: BotContact, node: ContactNode): BotContact? = null
}
