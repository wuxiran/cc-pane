package com.ccpanes.android

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.android.tabschedules.TabSchedulesModel
import com.ccpanes.chat.AcpEnvironment
import com.ccpanes.terminal.TerminalDebug
import com.ccpanes.chat.ChatListModel
import com.ccpanes.contacts.ContactReadMarks
import com.ccpanes.contacts.ContactsModel
import com.ccpanes.contacts.ContactsService
import com.ccpanes.contacts.LiveContactsService
import com.ccpanes.contacts.MockContactsService
import com.ccpanes.core.APIClient
import com.ccpanes.core.AddressBook
import com.ccpanes.core.AddressProbe
import com.ccpanes.core.AuthStatus
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.ChatListSource
import com.ccpanes.core.Computer
import com.ccpanes.core.ComputerNaming
import com.ccpanes.core.DeviceInfo
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.MemoryKeyValueStore
import com.ccpanes.core.MirrorModel
import com.ccpanes.core.Probe
import com.ccpanes.core.RefreshOutcome
import com.ccpanes.core.TokenVault
import com.ccpanes.core.WorkspacesModel
import com.ccpanes.core.addressString
import java.time.Instant
import kotlin.coroutines.cancellation.CancellationException
import kotlin.math.min
import kotlin.math.pow
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.HttpUrl

/**
 * 一台电脑的常驻连接：择优地址 + 鉴权 + 该电脑的列表模型（对话 / 工作区 / 镜像）。
 * 只做 REST；WebSocket 仍只在打开的对话 / 终端页上建立。
 *
 * 状态是 Compose 快照状态；方法都在主线程（[scope] 的调度器）上调用。
 */
class ComputerLink(
    val id: String,
    private val scope: CoroutineScope,
    private val now: () -> Instant = Instant::now,
) {
    sealed interface Status {
        data object Connecting : Status
        data object Online : Status
        data object Offline : Status

        /** 设备令牌被拒：需重新配对。 */
        data object Unauthorized : Status

        /** 服务端要求账号密码（Cookie 登录未完成）。 */
        data object NeedsLogin : Status
        data class Failed(val message: String) : Status

        val isOnline: Boolean get() = this == Online

        val label: String
            get() = when (this) {
                Connecting -> "连接中"
                Online -> "在线"
                Offline -> "离线"
                Unauthorized -> "令牌失效"
                NeedsLogin -> "需要登录"
                is Failed -> "连接失败"
            }
    }

    var status by mutableStateOf<Status>(Status.Connecting)
        private set
    var api by mutableStateOf<APIClient?>(null)
        private set
    var auth by mutableStateOf<AuthStatus?>(null)
        private set
    var via by mutableStateOf<AddressBook.Kind?>(null)
        private set

    /** `/api/device/info`（机器名、版本）。 */
    var info by mutableStateOf<DeviceInfo?>(null)
        private set
    var chats by mutableStateOf<ChatListModel?>(null)
        private set
    var workspaces by mutableStateOf<WorkspacesModel?>(null)
        private set
    var mirror by mutableStateOf<MirrorModel?>(null)
        private set

    /** 标签定时任务（docs/127）。 */
    var tabSchedules by mutableStateOf<TabSchedulesModel?>(null)
        private set

    /** 连续失败次数（退避用）与下次重试时间。 */
    var failures by mutableIntStateOf(0)
        private set
    var nextAttempt: Instant = Instant.MIN
        private set

    /** 在线期间连续刷新失败（非网络错）的次数；到 [maxRefreshFailures] 即降级重连。 */
    var refreshFailures = 0
        private set

    /** 在线连接被要求重新择优（refreshAll 遇到 linkFailing）。 */
    var reconnectRequested = false
        private set
    private var connecting = false

    val canWrite: Boolean get() = auth?.canWrite ?: false

    /** 这台电脑的 CC-Panes 还没有对话（ACP）接口。 */
    val chatsUnsupported: Boolean get() = chats?.unsupported == true

    /** 电脑可达，但桌面端 CC-Panes 没在运行（对话 503）。 */
    val hostDown: Boolean get() = chats?.hostUnavailable == true

    /** 电脑端布局里有这个 chatId 的 Agent 对话标签（镜像卡）——用来区分「还没开始」与「真的不在了」。 */
    fun hasDesktopChatTab(chatId: String): Boolean =
        mirror?.state?.groups?.any { group -> group.cards.any { it.chat?.chatId == chatId } } == true

    /** 已连上但最近一轮镜像拉取失败（网络抖动 / 电脑休眠）。 */
    val linkFailing: Boolean get() = status == Status.Online && mirror?.lastRefreshFailed == true

    suspend fun connect(
        computer: Computer,
        vault: TokenVault,
        probe: Probe,
        mocks: ConnectionHub.Mocks,
        onInfo: (String, HttpUrl, DeviceInfo?) -> Unit,
    ) {
        if (connecting) return
        connecting = true
        try {
            if (status != Status.Online) status = Status.Connecting
            val url = AddressProbe.pickBest(computer.addresses, probe = probe) ?: return fail(Status.Offline)
            val token = computer.tokenAccount?.let(vault::token)
            if (computer.isPaired && token == null) return fail(Status.Unauthorized)
            // 回调可能在任意线程触发：切回主线程
            val client = APIClient(baseURL = url, token = token) { scope.launch { fail(Status.Unauthorized) } }
            try {
                val auth = client.authStatus()
                if (token != null && !auth.authenticated) return fail(Status.Unauthorized)
                if (!auth.authenticated) return fail(Status.NeedsLogin)
                this.auth = auth
                via = AddressBook.kind(url)
                // 同一地址已在用就沿用模型（保留滚动 / 预览）；地址变了（局域网 ↔ Tailscale）才重建。
                if (api?.baseURL != url || api?.token != token) {
                    api = client
                    val mockHere = mocks.ownerId == id
                    val service = AcpEnvironment.service(client, mock = mocks.acp && mockHere)
                    chats = ChatListModel(service).also { it.computerId = id }
                    workspaces = WorkspacesModel(scope, client, mock = mocks.mirror && mockHere)
                    mirror = MirrorModel(
                        scope, client, chatService = ChatListSource { service.chats() }, mock = mocks.mirror && mockHere, now = now,
                    )
                    tabSchedules = TabSchedulesModel(scope, client, now)
                }
                tabSchedules?.markDue()
                status = Status.Online
                failures = 0
                refreshFailures = 0
                reconnectRequested = false
                nextAttempt = Instant.MAX
                info = try {
                    client.deviceInfo()
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    null
                }
                onInfo(id, url, info)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                fail(Status.Offline)
            }
        } finally {
            connecting = false
            reconnectRequested = false
        }
    }

    /**
     * 按 tab 刷新该电脑的数据。
     * 刷新后按结果判健康度：网络错立即降级，其他失败连续 [maxRefreshFailures] 轮降级。
     */
    suspend fun refresh(parts: Set<ConnectionHub.Part>) {
        if (status != Status.Online) return
        val chats = chats.takeIf { ConnectionHub.Part.Chats in parts }
        val workspaces = workspaces.takeIf { ConnectionHub.Part.Workspaces in parts }
        val mirror = mirror.takeIf { ConnectionHub.Part.Mirror in parts }
        coroutineScope {
            if (chats != null) launch { chats.reload() }
            if (workspaces != null) launch { workspaces.reload() }
            if (mirror != null) launch { mirror.refresh() }
            // 自带节流；失败不计入链路健康度（旧版电脑没有这组接口）
            tabSchedules?.let { launch { it.reloadIfDue() } }
        }
        recordRefresh(RefreshOutcome.combine(listOfNotNull(chats?.lastOutcome, workspaces?.lastOutcome, mirror?.lastOutcome)))
    }

    /**
     * 在线连接的健康度记账。降级 = 置 offline 并立即到期，下一轮 reconnectDue 重新择优地址
     * （局域网 ↔ Tailscale 切换、电脑休眠后都靠这一步回到正确线路）。
     */
    fun recordRefresh(outcome: RefreshOutcome) {
        if (status != Status.Online) return // 令牌失效等已在别处改了状态
        when (outcome) {
            RefreshOutcome.Skipped -> return
            RefreshOutcome.Ok -> refreshFailures = 0
            RefreshOutcome.Network -> demote()
            RefreshOutcome.Failed -> {
                refreshFailures += 1
                if (refreshFailures >= maxRefreshFailures) demote()
            }
        }
    }

    /** 是否该在这一轮（重新）连接：离线到期，或在线但被要求重新择优。 */
    fun isDue(at: Instant): Boolean = (!status.isOnline || reconnectRequested) && nextAttempt <= at

    fun markDue() {
        nextAttempt = Instant.MIN
    }

    /** 在线但链路可疑：保留当前模型（画面不清空），下一轮强制重新择优。 */
    fun requestReconnect() {
        reconnectRequested = true
        markDue()
    }

    /** 单测：不经网络直接置状态。 */
    internal fun setStatusForTesting(next: Status) {
        status = next
    }

    private fun demote() {
        refreshFailures = 0
        status = Status.Offline
        markDue()
    }

    private fun fail(next: Status) {
        status = next
        failures += 1
        // 令牌失效 / 需要登录不自动重试（重试也是同样结果），等用户处理
        nextAttempt = if (next == Status.Unauthorized || next == Status.NeedsLogin) {
            Instant.MAX
        } else {
            now().plusMillis(backoff(failures).inWholeMilliseconds)
        }
    }

    companion object {
        /** 在线时连续几轮刷新失败就判离线、重新择优地址。 */
        const val maxRefreshFailures = 3

        /** 退避：2s、4s、8s… 封顶 60s。 */
        fun backoff(failures: Int): Duration = min(60.0, 2 * 2.0.pow(maxOf(0, failures - 1).coerceAtMost(30))).seconds
    }
}

/**
 * 所有「保持连接」电脑的常驻连接。按可见 tab 刷新：可见 tab 的数据 5s 一轮，
 * 角标所需数据（对话待审批、终端等待输入）30s 一轮，工作区只在可见时 30s 一轮；离线电脑指数退避重连。
 *
 * @param args 调试开关：`acpMock` / `mockMirror` / `mockContacts` / `directAddress`（mock 挂在哪台电脑）。
 * @param contactsService 测试注入；null = 按 `mockContacts` 选 mock / live。
 * @param prefs 通讯录已读标记的存放处。
 */
class ConnectionHub(
    private val scope: CoroutineScope,
    private val vault: TokenVault,
    private val probe: Probe,
    args: LaunchArgs = LaunchArgs.None,
    contactsService: ContactsService? = null,
    prefs: KeyValueStore = MemoryKeyValueStore(),
    deviceName: String = BuildTarget.deviceName,
    private val now: () -> Instant = Instant::now,
) {
    enum class Part { Chats, Workspaces, Mirror }

    data class Mocks(
        val acp: Boolean = false,
        val mirror: Boolean = false,
        /** mock 数据只挂在第一台电脑上，免得多台电脑各显示一份同样的样例。 */
        val ownerId: String? = null,
    )

    var links by mutableStateOf<List<ComputerLink>>(emptyList())
        private set

    /** 电脑 id → 显示名（已去重）。 */
    var names by mutableStateOf<Map<String, String>>(emptyMap())
        private set
    var computers by mutableStateOf<List<Computer>>(emptyList())
        private set
    var visibleTab by mutableStateOf(HomeTab.Chat)
    val contacts: ContactsModel

    private var mocks = Mocks(acp = args.bool("acpMock"), mirror = args.bool("mockMirror"))

    init {
        // 终端调试开关（对应 iOS 的 `-mockMirror` / `-mockTermCols` / `-fitOnOpen` / `-terminalFocus`）
        TerminalDebug.mockMirror = args.bool("mockMirror")
        TerminalDebug.mockTermCols = args.string("mockTermCols")?.toIntOrNull() ?: 0
        TerminalDebug.mockTermResizeAfterSeconds = args.string("mockTermResizeAfter")?.toDoubleOrNull() ?: 0.0
        TerminalDebug.fitOnOpen = args.bool("fitOnOpen")
        TerminalDebug.terminalFocus = args.bool("terminalFocus")
    }

    /** mock 优先挂在 `directAddress` 的第一个地址那台电脑上。 */
    private val mockAddress: String? =
        args.string("directAddress")?.split(",")?.firstOrNull()?.let { AddressBook.normalize(it)?.addressString }
    var onInfo: (String, HttpUrl, DeviceInfo?) -> Unit = { _, _, _ -> }
    private var tick = 0
    private var looping = false

    init {
        val service = contactsService
            ?: if (args.bool("mockContacts")) MockContactsService.shared else LiveContactsService(resolver = { client(it) }, deviceName = deviceName)
        contacts = ContactsModel(scope, service, ContactReadMarks(prefs))
    }

    val enabled: List<Computer> get() = computers.filter { it.isEnabled }

    fun link(id: String): ComputerLink? = links.firstOrNull { it.id == id }

    fun name(id: String): String = names[id] ?: "电脑"

    fun computer(id: String): Computer? = computers.firstOrNull { it.id == id }

    /** 地址簿变化：为「保持连接」的电脑建连接，关掉的 / 删掉的断开。 */
    fun sync(computers: List<Computer>) {
        this.computers = computers
        names = ComputerNaming.displayNames(computers)
        val wanted = computers.filter { it.isEnabled }.map { it.id }
        if (mocks.ownerId == null || mocks.ownerId !in wanted) {
            val preferred = computers.firstOrNull { it.isEnabled && mockAddress != null && mockAddress in it.addresses }
            mocks = mocks.copy(ownerId = preferred?.id ?: wanted.firstOrNull())
        }
        val existing = links.associateBy { it.id }
        val next = wanted.map { existing[it] ?: ComputerLink(it, scope, now) }
        if (next != links) links = next
    }

    /** 常驻循环（首页存活期间）。同时只有一个循环真正轮询（连接全局共享、不重复建连）。 */
    suspend fun run() {
        if (looping) return
        looping = true
        try {
            while (currentCoroutineContext().isActive) {
                cycle()
                delay(CYCLE)
            }
        } finally {
            looping = false
        }
    }

    /** 当前可见的 tab（手机只有一个窗口）。 */
    fun setVisible(tab: HomeTab) {
        visibleTab = tab
    }

    val visibleTabs: Set<HomeTab> get() = setOf(visibleTab)

    /** 一轮：到期的离线电脑重连；在线电脑刷新可见 tab 的数据。 */
    suspend fun cycle() {
        tick += 1
        reconnectDue()
        val visible = visibleTabs
        val parts = parts(visible).toMutableSet()
        if (tick % 6 == 1) parts += setOf(Part.Chats, Part.Mirror) // 角标数据 30s 兜底
        if (HomeTab.Workspace in visible && tick % 6 != 1) parts -= Part.Workspaces
        if (tick == 1) parts += Part.Workspaces
        val contactsEvery = if (HomeTab.Contacts in visible || HomeTab.Search in visible) 2 else 6
        refresh(parts, includeContacts = tick == 1 || tick % contactsEvery == 0)
    }

    /** 下拉刷新 / 回前台：立即重连所有离线电脑并刷新全部数据。 */
    suspend fun refreshAll() {
        for (link in links) {
            if (!link.status.isOnline) link.markDue() else if (link.linkFailing) link.requestReconnect()
        }
        reconnectDue()
        refresh(Part.entries.toSet(), includeContacts = true)
    }

    suspend fun reconnect(id: String) {
        val link = link(id) ?: return
        val computer = computer(id) ?: return
        link.markDue()
        link.connect(computer, vault, probe, mocks, onInfo)
        link.refresh(Part.entries.toSet())
    }

    private suspend fun reconnectDue() {
        val at = now()
        val due = links.filter { it.isDue(at) }
        if (due.isEmpty()) return
        coroutineScope {
            for (link in due) {
                val computer = computer(link.id) ?: continue
                launch { link.connect(computer, vault, probe, mocks, onInfo) }
            }
        }
    }

    private suspend fun refresh(parts: Set<Part>, includeContacts: Boolean) {
        coroutineScope {
            for (link in links) if (link.status.isOnline) launch { link.refresh(parts) }
            if (includeContacts) {
                // 通讯录分组头用去重后的显示名
                val named = enabled.map { it.copy(name = name(it.id)) }
                launch { contacts.reload(named, null) }
            }
        }
    }

    /** 通讯录取某台电脑的已连客户端（离线 = null）。 */
    fun client(id: String): Pair<APIClient, AddressBook.Kind>? {
        val link = link(id)?.takeIf { it.status.isOnline } ?: return null
        val api = link.api ?: return null
        return api to (link.via ?: AddressBook.kind(api.baseURL))
    }

    // region 聚合

    val onlineCount: Int get() = links.count { it.status.isOnline }

    /** 「保持连接」却连不上 / 被拒的电脑。 */
    val troubled: List<ComputerLink>
        get() = links.filter { !it.status.isOnline && it.status != ComputerLink.Status.Connecting }
    val chatPending: Int get() = links.sumOf { it.chats?.pendingNonBot ?: 0 }
    val terminalWaiting: Int get() = links.sumOf { it.mirror?.state?.waitingCount ?: 0 }

    // endregion

    companion object {
        val CYCLE: Duration = 5.seconds

        fun parts(tabs: Set<HomeTab>): Set<Part> = tabs.flatMapTo(mutableSetOf(), ::parts)

        fun parts(tab: HomeTab): Set<Part> = when (tab) {
            HomeTab.Chat -> setOf(Part.Chats)
            HomeTab.Contacts -> emptySet()
            HomeTab.Terminal -> setOf(Part.Mirror)
            HomeTab.Workspace -> setOf(Part.Workspaces, Part.Mirror)
            HomeTab.Search -> setOf(Part.Chats, Part.Mirror)
        }
    }
}
