package com.ccpanes.android

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.contacts.ContactsService
import com.ccpanes.core.APIClient
import com.ccpanes.core.APIError
import com.ccpanes.core.AddressBook
import com.ccpanes.core.AddressProbe
import com.ccpanes.core.AuthStatus
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.Computer
import com.ccpanes.core.ComputerBookStore
import com.ccpanes.core.ComputerDedupe
import com.ccpanes.core.ComputerNaming
import com.ccpanes.core.DeviceInfo
import com.ccpanes.core.DevicePairing
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.PairResult
import com.ccpanes.core.PairingError
import com.ccpanes.core.Probe
import com.ccpanes.core.TokenVault
import com.ccpanes.core.addressString
import java.time.Instant
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import okhttp3.HttpUrl

/** 配对码换令牌（可注入，单测不走网络）。 */
typealias Pairer = suspend (baseURL: HttpUrl, code: String, deviceName: String) -> PairResult

/**
 * 全局连接状态：电脑地址簿 + 当前电脑 + 鉴权结果。
 * 非机密元数据存 [KeyValueStore]（ComputerBookStore），设备令牌存密钥库（TokenVault）。
 *
 * 状态是 Compose 快照状态；所有方法在主线程（[scope] 的调度器）上调用，对应 iOS 的 `@MainActor`。
 *
 * @param scope 常驻作用域（App 进程级）：hub 的列表模型、令牌失效回调都跑在这里。
 * @param args 调试启动参数（`localMock` / `directOnly` / hub 的 mock 开关）。
 * @param deviceName 配对时报给电脑端的设备名。
 * @param contactsService 测试注入；null = 按 `mockContacts` 选 mock / live。
 */
class AppModel(
    private val scope: CoroutineScope,
    val store: ComputerBookStore,
    val vault: TokenVault,
    private val probe: Probe = AddressProbe::healthProbe,
    private val args: LaunchArgs = LaunchArgs.None,
    private val deviceName: String = BuildTarget.deviceName,
    contactsService: ContactsService? = null,
    private val pairer: Pairer = { url, code, name -> DevicePairing.pair(url, code, name) },
    private val now: () -> Instant = Instant::now,
) {
    sealed interface State {
        data object Disconnected : State
        data object Connecting : State
        data object NeedsLogin : State
        data object Connected : State

        /** 设备令牌被拒（吊销 / 过期）：回连接页并引导重新配对。 */
        data object TokenRejected : State
        data class Failed(val message: String) : State
    }

    enum class Reachability { Unknown, Checking, Online, Offline }

    private val prefs: KeyValueStore get() = store.defaults

    var state by mutableStateOf<State>(State.Disconnected)
        private set
    var api by mutableStateOf<APIClient?>(null)
        private set
    var auth by mutableStateOf<AuthStatus?>(null)
        private set
    var computers by mutableStateOf<List<Computer>>(emptyList())
        private set
    var currentId by mutableStateOf<String?>(null)
        private set

    /** 在线状态点（电脑 id → 可达性）。 */
    var reachability by mutableStateOf<Map<String, Reachability>>(emptyMap())
        private set

    /** 配对进行中 / 最近一次配对错误（已连接时配对失败不打断当前连接）。 */
    var pairingBusy by mutableStateOf(false)
        private set
    var pairError by mutableStateOf<String?>(null)
        private set

    /** 最近一次登录失败的提示（如「用户名或密码错误」）；保持 `NeedsLogin` 让用户直接重输。 */
    var loginError by mutableStateOf<String?>(null)
        private set

    /** 连接页「直连」输入框。 */
    var serverURL by mutableStateOf("")

    /** 所有「保持连接」电脑的常驻连接（首页数据源）。`currentId` 只剩「连接页默认选中」的意义。 */
    val hub: ConnectionHub

    private var localOnlyState by mutableStateOf(prefs.bool(LOCAL_ONLY_KEY) || args.bool("localMock"))

    /** 不连电脑、只用本机模型（docs/112 §6）：连接页「先在本机使用」打开；调试 `localMock` 时默认打开。 */
    var localOnly: Boolean
        get() = localOnlyState
        set(value) {
            localOnlyState = value
            prefs.setBool(LOCAL_ONLY_KEY, value)
        }

    init {
        hub = ConnectionHub(
            scope = scope, vault = vault, probe = probe, args = args, contactsService = contactsService,
            prefs = prefs, deviceName = deviceName, now = now,
        )
        val loaded = store.load()
        computers = loaded.computers
        currentId = loaded.currentId
        serverURL = loaded.computers.firstOrNull { it.id == loaded.currentId }?.addresses?.firstOrNull()
            ?: "http://127.0.0.1:18080"
        hub.onInfo = ::recordInfo
        hub.sync(computers)
    }

    /** 地址簿非空即进首页（多电脑同时在线）；直连时服务端要求登录则留在连接页完成登录。 */
    val showsHome: Boolean get() = (computers.isNotEmpty() || localOnly) && state != State.NeedsLogin

    fun setKeepConnected(id: String, on: Boolean) {
        val computer = computers.firstOrNull { it.id == id } ?: return
        replace(computer.copy(keepConnected = on))
    }

    /** 调试：`directAddress a,b` 把多个地址各记成一台电脑（免登录服务端），由 hub 同时连接。 */
    fun addDirect(addresses: List<String>) {
        for (raw in addresses) {
            val url = AddressBook.normalize(raw) ?: continue
            val computer = upsert(url.addressString, url.host.ifEmpty { "电脑" })
            if (computer.keepConnected == false) replace(computer.copy(keepConnected = true))
        }
        // 调试：`directOnly YES` 只保持这几台连接（地址簿里其他电脑暂停），截图 / 联调用
        if (args.bool("directOnly")) {
            val keep = addresses.mapNotNull { AddressBook.normalize(it)?.addressString }.toSet()
            for (computer in computers.toList()) {
                if (computer.isEnabled && computer.addresses.none { it in keep }) {
                    replace(computer.copy(keepConnected = false))
                }
            }
        }
        if (state != State.Connected) state = State.Connected
    }

    val canWrite: Boolean get() = auth?.canWrite ?: false
    val current: Computer? get() = computers.firstOrNull { it.id == currentId }

    // region Connect

    /** 连当前电脑：并发探测全部地址择优（局域网领跑），带令牌则走 Bearer。 */
    suspend fun connect() {
        val computer = current ?: return connectDirect()
        state = State.Connecting
        setReachability(computer.id, Reachability.Checking)
        val url = AddressProbe.pickBest(computer.addresses, probe = probe)
        if (url == null) {
            setReachability(computer.id, Reachability.Offline)
            state = State.Failed("「${computer.name}」不在线（已尝试 ${computer.addresses.size} 个地址）")
            return
        }
        setReachability(computer.id, Reachability.Online)
        val token = computer.tokenAccount?.let(vault::token)
        if (computer.isPaired && token == null) {
            state = State.TokenRejected
            return
        }
        open(url, token, computer.id)
    }

    /** 「直连」：按输入地址连接（Cookie 登录 / 免登录），地址并入地址簿。 */
    suspend fun connectDirect() {
        val url = AddressBook.normalize(serverURL)
        if (url == null) {
            state = State.Failed("地址无效")
            return
        }
        serverURL = url.addressString
        val computer = upsert(url.addressString, url.host.ifEmpty { "电脑" })
        state = State.Connecting
        open(url, computer.tokenAccount?.let(vault::token), computer.id)
    }

    private suspend fun open(url: HttpUrl, token: String?, computerId: String) {
        // 回调可能在任意线程触发：切回模型的调度器
        val client = APIClient(baseURL = url, token = token) { scope.launch { handleTokenRejected() } }
        try {
            val status = client.authStatus()
            // /api/auth/status 免鉴权：带了令牌却未认证 = 令牌已失效。
            if (token != null && !status.authenticated) {
                state = State.TokenRejected
                return
            }
            api = client
            auth = status
            touch(computerId, url.addressString)
            state = if (status.authenticated) State.Connected else State.NeedsLogin
            if (status.authenticated) hub.reconnect(computerId)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            state = State.Failed(describe(e))
        }
    }

    suspend fun login(username: String, password: String) {
        val api = api ?: return
        loginError = null
        try {
            api.login(username, password)
            val status = api.authStatus()
            auth = status
            if (!status.authenticated) {
                // 登录接口返回成功但会话仍未认证（Cookie 没落上）：留在登录表单
                loginError = "登录失败，请重试"
                state = State.NeedsLogin
                return
            }
            state = State.Connected
            currentId?.let { hub.reconnect(it) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: APIError.InvalidCredentials) {
            loginError = describe(e)
            state = State.NeedsLogin
        } catch (e: Exception) {
            state = State.Failed(describe(e))
        }
    }

    fun disconnect() {
        loginError = null
        api = null
        auth = null
        state = State.Disconnected
    }

    private fun handleTokenRejected() {
        if (state != State.Connected && state != State.Connecting) return
        api = null
        auth = null
        state = State.TokenRejected
    }

    // endregion

    // region Pairing

    /** 配对码换令牌 → 密钥库 → 拉设备名 → 设为当前电脑并连接。 */
    suspend fun pair(address: String, code: String) {
        pairError = null
        val url = AddressBook.normalize(address) ?: return failPairing(PairingError.InvalidAddress)
        pairingBusy = true
        try {
            val result = pairer(url, code, deviceName)
            val computer = upsert(url.addressString, result.hostname ?: url.host.ifEmpty { "电脑" })
            vault.save(result.token, computer.id)
            replace(computer.copy(tokenAccount = computer.id))
            state = State.Connecting
            open(url, result.token, computer.id)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            failPairing(e)
        } finally {
            pairingBusy = false
        }
    }

    private fun failPairing(error: Exception) {
        val message = describe(error)
        pairError = message
        if (state != State.Connected) state = State.Failed(message)
    }

    // endregion

    // region Address book

    suspend fun switchTo(id: String) {
        if (computers.none { it.id == id }) return
        currentId = id
        persist()
        disconnect()
        connect()
    }

    fun rename(id: String, name: String) {
        val trimmed = name.trim()
        val computer = computers.firstOrNull { it.id == id } ?: return
        if (trimmed.isEmpty()) return
        replace(computer.copy(name = trimmed))
    }

    fun remove(id: String) {
        val computer = computers.firstOrNull { it.id == id } ?: return
        computer.tokenAccount?.let(vault::remove)
        computers = computers.filter { it.id != id }
        reachability = reachability - id
        if (currentId == id) {
            currentId = computers.firstOrNull()?.id
            disconnect()
        }
        persist()
    }

    /** 给电脑加一条地址（如 Tailscale 100.x）；返回 false = 地址无效或已存在。 */
    fun addAddress(id: String, raw: String): Boolean {
        val url = AddressBook.normalize(raw) ?: return false
        val computer = computers.firstOrNull { it.id == id } ?: return false
        if (url.addressString in computer.addresses) return false
        replace(computer.copy(addresses = computer.addresses + url.addressString))
        return true
    }

    fun removeAddress(id: String, address: String) {
        val computer = computers.firstOrNull { it.id == id } ?: return
        if (computer.addresses.size <= 1) return
        replace(computer.copy(addresses = computer.addresses.filter { it != address }))
    }

    /** 探测所有电脑的在线状态（任一地址 /api/health 通即在线）。 */
    suspend fun refreshReachability() {
        val probe = probe
        coroutineScope {
            val jobs = computers.map { computer ->
                setReachability(computer.id, Reachability.Checking)
                async { computer.id to (AddressProbe.pickBest(computer.addresses, probe = probe) != null) }
            }
            for (job in jobs) {
                val (id, ok) = job.await()
                setReachability(id, if (ok) Reachability.Online else Reachability.Offline)
                if (ok) touch(id, null)
            }
        }
    }

    // endregion

    // region Plumbing

    private fun setReachability(id: String, value: Reachability) {
        reachability = reachability + (id to value)
    }

    /** 按地址找到已有电脑（重新配对复用同一条），找不到则新建；设为当前。 */
    private fun upsert(address: String, name: String): Computer {
        val existing = computers.firstOrNull { address in it.addresses }
        if (existing != null) {
            val next = if (existing.name.isEmpty()) existing.copy(name = name) else existing
            currentId = next.id
            replace(next)
            return next
        }
        val computer = Computer(name = name, addresses = listOf(address))
        computers = computers + computer
        currentId = computer.id
        persist()
        return computer
    }

    private fun replace(computer: Computer) {
        computers = computers.map { if (it.id == computer.id) computer else it }
        persist()
    }

    private fun touch(id: String, address: String?) {
        val computer = computers.firstOrNull { it.id == id } ?: return
        replace(computer.copy(lastSeen = now(), lastAddress = address ?: computer.lastAddress))
    }

    /** hub 连上一台电脑：记下机器名 / 实例 id / 开发版标记 / 线路，按 instanceId 去重。 */
    private fun recordInfo(id: String, url: HttpUrl, info: DeviceInfo?) {
        setReachability(id, Reachability.Online)
        var computer = computers.firstOrNull { it.id == id } ?: return
        computer = computer.copy(lastSeen = now(), lastAddress = url.addressString)
        if (info != null) {
            computer = computer.copy(
                hostname = info.hostname?.takeIf { it.isNotEmpty() } ?: computer.hostname,
                instanceId = info.instanceId?.takeIf { it.isNotEmpty() } ?: computer.instanceId,
                isDevInstance = ComputerNaming.isDev(info),
            )
        }
        val updated = computers.map { if (it.id == id) computer else it }
        val merged = ComputerDedupe.merge(updated)
        if (merged.removed.isEmpty()) {
            computers = updated
        } else {
            val liveAccounts = merged.computers.mapNotNull { it.tokenAccount }.toSet()
            for (removedId in merged.removed) if (removedId !in liveAccounts) vault.remove(removedId)
            computers = merged.computers
            if (currentId in merged.removed) currentId = computers.firstOrNull()?.id
        }
        persist()
    }

    private fun persist() {
        store.save(computers, currentId)
        hub.sync(computers)
    }

    // endregion

    companion object {
        const val LOCAL_ONLY_KEY = "ccpanes.localOnly"

        /** 给用户看的错误文案（对应 iOS `localizedDescription`）。 */
        fun describe(error: Throwable): String = error.message?.takeIf { it.isNotEmpty() } ?: error.javaClass.simpleName
    }
}
