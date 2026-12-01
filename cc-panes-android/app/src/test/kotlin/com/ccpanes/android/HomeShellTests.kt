package com.ccpanes.android

import com.ccpanes.contacts.MockContactsService
import com.ccpanes.core.AddressBook
import com.ccpanes.core.Computer
import com.ccpanes.core.MemorySecretStore
import com.ccpanes.core.TokenVault
import java.time.Instant
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runTest
import org.junit.Test

/** iOS `HomeShellTests` 里依赖外壳类型（HomeStatus / HomeTab / HomeRouter / ConnectionHub）的用例。 */
class HomeShellTests {
    // region 状态条

    private fun entry(
        name: String,
        status: ComputerLink.Status,
        via: AddressBook.Kind? = null,
        hostDown: Boolean = false,
        linkFailing: Boolean = false,
    ) = HomeStatus.Entry(name, status, via, hostDown, linkFailing)

    @Test
    fun testStatusSingleComputerShowsRoute() {
        val status = HomeStatus.make(listOf(entry("Mac", ComputerLink.Status.Online, AddressBook.Kind.Tailscale)), pending = 0)
        assertEquals(HomeStatus(HomeStatus.Level.Online, "Mac", "Tailscale", 0), status)
    }

    @Test
    fun testStatusAggregatesAndFlagsOffline() {
        val entries = listOf(
            entry("A", ComputerLink.Status.Online, AddressBook.Kind.Lan),
            entry("B", ComputerLink.Status.Online, AddressBook.Kind.Lan),
            entry("C", ComputerLink.Status.Offline),
        )
        val status = HomeStatus.make(entries, pending = 3)
        assertEquals(HomeStatus.Level.Warning, status.level)
        assertEquals("2 台在线", status.title)
        assertEquals("C 离线", status.detail)
        assertEquals(3, status.pending)
        assertEquals("局域网", HomeStatus.make(entries.take(2), pending = 0).detail)
    }

    @Test
    fun testStatusUnauthorizedAndHostDown() {
        assertEquals("令牌失效", HomeStatus.make(listOf(entry("A", ComputerLink.Status.Unauthorized)), 0).detail)
        val down = HomeStatus.make(listOf(entry("A", ComputerLink.Status.Online, AddressBook.Kind.Lan, hostDown = true)), 0)
        assertEquals(HomeStatus.Level.Warning, down.level)
        assertEquals("CC-Panes 未运行", down.detail)
        assertEquals(
            "连接中断",
            HomeStatus.make(listOf(entry("A", ComputerLink.Status.Online, AddressBook.Kind.Lan, linkFailing = true)), 0).detail,
        )
    }

    @Test
    fun testStatusEmptyConnectingAndMixedRoutes() {
        val none = HomeStatus.make(emptyList(), pending = 1)
        assertEquals(HomeStatus(HomeStatus.Level.Warning, "没有保持连接的电脑", "点按添加", 1), none)
        assertEquals(
            HomeStatus(HomeStatus.Level.Connecting, "Mac", "连接中…", 0),
            HomeStatus.make(listOf(entry("Mac", ComputerLink.Status.Connecting)), 0),
        )
        val allConnecting = HomeStatus.make(
            listOf(entry("A", ComputerLink.Status.Connecting), entry("B", ComputerLink.Status.Connecting)), 0,
        )
        assertEquals(HomeStatus(HomeStatus.Level.Connecting, "连接中…", null, 0), allConnecting)
        val mixed = HomeStatus.make(
            listOf(
                entry("A", ComputerLink.Status.Online, AddressBook.Kind.Lan),
                entry("B", ComputerLink.Status.Online, AddressBook.Kind.Tailscale),
            ),
            0,
        )
        assertEquals(HomeStatus(HomeStatus.Level.Online, "2 台在线", null, 0), mixed)
        val twoDown = HomeStatus.make(
            listOf(entry("A", ComputerLink.Status.Offline), entry("B", ComputerLink.Status.Failed("x")), entry("C", ComputerLink.Status.Online)), 0,
        )
        assertEquals("2 台离线", twoDown.detail)
        assertEquals("1 台在线", twoDown.title)
    }

    // endregion

    // region tab / 退避

    @Test
    fun testInitialTabSettingsOpensSheet() {
        val settings = LaunchArgs(mapOf("initialTab" to "settings"))
        assertEquals(HomeTab.Chat, HomeTab.initial(settings))
        assertEquals(ComputerSheetPage.Settings, HomeTab.initialSheet(settings))
        val search = LaunchArgs(mapOf("initialTab" to "search"))
        assertEquals(HomeTab.Search, HomeTab.initial(search))
        assertNull(HomeTab.initialSheet(search))
    }

    @Test
    fun testInitialTabFollowsOpenArguments() {
        assertEquals(HomeTab.Workspace, HomeTab.initial(LaunchArgs.None))
        assertEquals(HomeTab.Terminal, HomeTab.initial(LaunchArgs(mapOf("openSession" to "s1"))))
        assertEquals(HomeTab.Chat, HomeTab.initial(LaunchArgs(mapOf("openChat" to "c1", "openSession" to "s1"))))
        assertEquals(HomeTab.Contacts, HomeTab.initial(LaunchArgs(mapOf("openContact" to "mock-mac/b1"))))
        assertEquals(ComputerSheetPage.Automations, HomeTab.initialSheet(LaunchArgs(mapOf("initialTab" to "automations"))))
    }

    @Test
    fun testLaunchArgsBooleans() {
        val args = LaunchArgs(mapOf("a" to "YES", "b" to "true", "c" to "1", "d" to "no", "e" to ""))
        assertTrue(args.bool("a") && args.bool("b") && args.bool("c"))
        assertTrue(!args.bool("d") && !args.bool("e") && !args.bool("missing"))
        assertNull(args.string("e"), "空串视为没传")
    }

    @Test
    fun testBackoffCapsAtSixtySeconds() {
        assertEquals(2.seconds, ComputerLink.backoff(failures = 1))
        assertEquals(8.seconds, ComputerLink.backoff(failures = 3))
        assertEquals(60.seconds, ComputerLink.backoff(failures = 20))
        assertEquals(60.seconds, ComputerLink.backoff(failures = 5000))
    }

    @Test
    fun testRouterHandsDestinationToItsTabOnly() {
        val router = HomeRouter()
        router.open(HomeDestination.Terminal(TerminalRoute(sessionId = "s", title = "t", computerId = "m")))
        assertEquals(HomeTab.Terminal, router.tab)
        assertNull(router.take(HomeTab.Chat))
        assertNotNull(router.take(HomeTab.Terminal))
        assertNull(router.take(HomeTab.Terminal), "只消费一次")
    }

    @Test
    fun testDestinationTabs() {
        assertEquals(HomeTab.Chat, HomeDestination.ChatList.tab)
        assertEquals(HomeTab.Contacts, HomeDestination.Contact("m/b", detail = true).tab)
        assertEquals(HomeTab.Workspace, HomeDestination.Project("m", "w", "p").tab)
    }

    // endregion

    // region hub

    private fun hub(scope: CoroutineScope, now: () -> Instant = Instant::now) = ConnectionHub(
        scope = scope, vault = TokenVault(MemorySecretStore()), probe = { false },
        contactsService = MockContactsService.shared, now = now,
    )

    @Test
    fun testHubLinksFollowKeepConnected() {
        val hub = hub(TestScope())
        val a = Computer(id = "a", name = "a", addresses = listOf("http://10.0.0.1:1"))
        val paused = Computer(id = "b", name = "b", addresses = listOf("http://10.0.0.2:1"), keepConnected = false)
        hub.sync(listOf(a, paused))
        assertEquals(listOf("a"), hub.links.map { it.id })
        val first = hub.links[0]
        hub.sync(listOf(a, paused.copy(keepConnected = true)))
        assertEquals(listOf("a", "b"), hub.links.map { it.id })
        assertSame(first, hub.links[0], "已有连接复用，不重建")
        assertEquals(listOf("a", "b"), hub.enabled.map { it.id })
    }

    @Test
    fun testHubMarksUnreachableComputerOffline() = runTest {
        val start = Instant.parse("2026-01-01T00:00:00Z")
        val hub = hub(this) { start }
        hub.sync(listOf(Computer(id = "a", name = "a", addresses = listOf("http://10.0.0.1:1"))))
        hub.cycle()
        assertEquals(ComputerLink.Status.Offline, hub.links[0].status)
        assertEquals(listOf("a"), hub.troubled.map { it.id })
        assertEquals(start.plusSeconds(2), hub.links[0].nextAttempt, "首次失败 2 秒后重试")
        assertEquals(0, hub.onlineCount)
        assertNull(hub.client("a"), "离线电脑不给通讯录客户端")
        hub.cycle()
        assertEquals(1, hub.links[0].failures, "未到期不重试")
    }

    @Test
    fun testHubNamesAreDeduplicated() {
        val hub = hub(TestScope())
        hub.sync(
            listOf(
                Computer(id = "a", name = "mac", addresses = listOf("http://10.0.0.1:18080"), hostname = "mac"),
                Computer(id = "b", name = "mac", addresses = listOf("http://10.0.0.1:18081"), hostname = "mac", isDevInstance = true),
            ),
        )
        assertEquals("mac", hub.name("a"))
        assertEquals("mac · 开发版", hub.name("b"))
        assertEquals("电脑", hub.name("missing"))
    }

    @Test
    fun testPartsPerVisibleTab() {
        assertEquals(setOf(ConnectionHub.Part.Chats), ConnectionHub.parts(HomeTab.Chat))
        assertEquals(emptySet(), ConnectionHub.parts(HomeTab.Contacts))
        assertEquals(setOf(ConnectionHub.Part.Workspaces, ConnectionHub.Part.Mirror), ConnectionHub.parts(HomeTab.Workspace))
        assertEquals(
            setOf(ConnectionHub.Part.Chats, ConnectionHub.Part.Mirror),
            ConnectionHub.parts(setOf(HomeTab.Chat, HomeTab.Terminal)),
        )
    }

    // endregion
}
