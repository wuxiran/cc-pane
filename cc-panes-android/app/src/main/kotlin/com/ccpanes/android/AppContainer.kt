package com.ccpanes.android

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateList
import com.ccpanes.android.home.HomeUiState
import com.ccpanes.android.transfer.TransferCenter
import com.ccpanes.core.ComputerBookStore
import com.ccpanes.core.CookieStore
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.TokenVault
import com.ccpanes.core.platform.AndroidDeviceName
import com.ccpanes.core.platform.DataStoreKeyValueStore
import com.ccpanes.chat.ChatHandoffStore
import com.ccpanes.core.platform.installAndroidLog
import com.ccpanes.core.platform.liveTokenVault
import com.ccpanes.local.LocalEnvironment
import com.ccpanes.local.platform.localEnvironment
import kotlin.concurrent.thread
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/**
 * App 级容器（进程里只有一个，[CCPanesApplication] 创建）：持久化存储、令牌库、外观，
 * 以及当前「会话」（[AppSession]：AppModel + 路由 + 本机环境）。不用 DI 框架，往下逐层传参。
 */
class AppContainer(context: Context) {
    private val app: Context = context.applicationContext

    /** 非机密设置（地址簿、偏好…），对应 iOS 的 UserDefaults。 */
    val prefs: DataStoreKeyValueStore = DataStoreKeyValueStore.open(app)

    /** 设备令牌（Keystore 加密后落盘）。 */
    val vault: TokenVault by lazy { liveTokenVault(app) }

    val appearance: AppearanceStore = AppearanceStore(prefs)

    /** 手机 ⇄ 电脑文件传输（进程级：后台任务与分享入口没有首页会话时也要用）。 */
    val transfers: TransferCenter by lazy { TransferCenter(app, prefs, ComputerBookStore(prefs), vault) }

    /** 通知点按「打开传输页」：首页消费后清掉。 */
    var openTransfersRequested by mutableStateOf(false)

    var session: AppSession? = null
        private set

    /** 本次进程是否已经问过本地网络权限（Android 17+；每次启动最多自动问一次）。 */
    var localNetworkAsked: Boolean = false

    init {
        installAndroidLog()
        // 两个 DataStore 文件首次读取会阻塞：先在后台读进缓存，主线程稍后读到的是内存值
        thread(name = "ccpanes-preload") {
            prefs.preload()
            DataStoreKeyValueStore.open(app, DataStoreKeyValueStore.SECRETS_NAME).preload()
        }
        // 直连模式的登录 Cookie 跨启动保留（对应 iOS 的 HTTPCookieStorage.shared）
        CookieStore.shared = CookieStore(prefs)
        // 对话交接（换引擎续聊）的待办跨重启保留
        ChatHandoffStore.shared = ChatHandoffStore(prefs)
    }

    /**
     * 取当前会话。调试启动参数是进程级的：带了不同参数的**全新启动**（`fresh`，不是旋转 / 恢复）会重建会话，
     * 否则沿用已有的（界面重建不丢连接与路由）。
     */
    fun session(args: LaunchArgs, fresh: Boolean): AppSession {
        val existing = session
        if (existing != null && (!fresh || args.isEmpty || existing.args == args)) return existing
        existing?.close()
        return AppSession(app, this, args).also { session = it }
    }
}

/** 外观设置（设置页与主题共用的一份可观察状态）。调试参数 `appearance` 只覆盖本次运行，不落盘。 */
class AppearanceStore(private val prefs: KeyValueStore) {
    private var stored by mutableStateOf(AppAppearance.of(prefs.string(AppAppearance.KEY)) ?: AppAppearance.default)
    var override by mutableStateOf<AppAppearance?>(null)

    var appearance: AppAppearance
        get() = override ?: stored
        set(value) {
            override = null
            stored = value
            prefs.set(AppAppearance.KEY, value.rawValue)
        }
}

/**
 * 一组调试参数下的运行状态：常驻作用域 + AppModel（含 ConnectionHub）+ 首页路由 + 导航栈 + 本机环境。
 * 活在进程里（不随 Activity 重建），所以旋转屏幕不会断开连接或丢导航。
 */
class AppSession(context: Context, container: AppContainer, val args: LaunchArgs) {
    val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    val model: AppModel = AppModel(
        scope = scope,
        store = ComputerBookStore(container.prefs),
        vault = container.vault,
        args = args,
        deviceName = AndroidDeviceName.deviceName(),
    )
    val hub: ConnectionHub get() = model.hub

    val router: HomeRouter = HomeRouter(tab = HomeTab.initial(args), sheet = HomeTab.initialSheet(args))

    /** 根导航栈（Navigation 3）：首页在底，终端 / 对话 / Bot 详情等推在上面。 */
    val backStack: SnapshotStateList<Screen> = mutableStateListOf(Screen.Home)

    /** 手机本机会话（直连模型 API）。 */
    val local: LocalEnvironment = localEnvironment(context, scope, mock = args.bool("localMock"))

    /** 首页界面状态（跨 tab / 进出子页保留）。 */
    val ui: HomeUiState = HomeUiState(showLayoutPicker = args.bool("layoutPicker"))

    /** 只消费一次的调试参数（`openSession` / `openChat` 等）。 */
    val consumed: MutableSet<String> = mutableSetOf()

    init {
        AppAppearance.of(args.string(AppAppearance.KEY))?.let { container.appearance.override = it }
        scope.launch { AppBootstrap.run(model, args) }
        // 前台每 15s 拉一次电脑发来的文件（后台由 WorkManager 兜底）
        scope.launch { container.transfers.runForeground(hub) }
    }

    /** 某个一次性调试参数还没用过则返回它的值并标记已用。 */
    fun takeArg(key: String): String? = args.string(key)?.takeIf { consumed.add(key) }

    fun close() {
        scope.cancel()
    }
}

/** 启动逻辑：调试参数配对 / 直连。 */
object AppBootstrap {
    suspend fun run(model: AppModel, args: LaunchArgs) {
        val pairAddress = args.string("pairAddress")
        val pairCode = args.string("pairCode")
        val direct = args.string("directAddress")
        if (pairAddress != null && pairCode != null) {
            // 调试：`pairAddress <url>` + `pairCode <6位>` 启动即配对（配合本地假服务验证）
            model.pair(pairAddress, pairCode)
        } else if (direct != null) {
            // 调试：`directAddress <url>[,<url>…]` 启动即把这些地址记为电脑并同时连接（免登录服务端 / 截图用）
            model.addDirect(direct.split(",").map { it.trim() }.filter { it.isNotEmpty() })
        }
    }
}
