package com.ccpanes.core.platform

import android.content.Context
import android.content.pm.PackageManager
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.core.CoreLog
import com.ccpanes.core.LanBrowser
import com.ccpanes.core.LanDiscovery
import com.ccpanes.core.NearbyComputer
import java.net.Inet4Address
import java.net.InetAddress

/**
 * 用系统 NSD（mDNS）浏览 `_ccpanes._tcp`，再逐个解析出 IPv4 / 端口 / TXT。
 * 解析不建 TCP 连接：对端端口暂时不通（未开局域网访问）也能拿到地址。
 *
 * 与 iOS 的差别：Android 的 NSD 在「发现」阶段拿不到 TXT，要解析完才有 instanceId / name，
 * 所以条目先以服务名出现（「解析中」），解析后才按 instanceId 合并。
 * 回调统一切到主线程，[computers] / [status] 只在主线程改。
 *
 * Android 17（API 37）起访问局域网需要运行时权限 `ACCESS_LOCAL_NETWORK`：没授权时 [status] 为
 * [LanBrowser.Status.Denied]，由页面去申请（权限已在本模块的清单里声明）。
 */
class NsdLanBrowser(context: Context) : LanBrowser {
    override var computers by mutableStateOf<List<NearbyComputer>>(emptyList())
        private set
    override var status by mutableStateOf<LanBrowser.Status>(LanBrowser.Status.Idle)
        private set

    private val app = context.applicationContext
    private val nsd: NsdManager? = app.getSystemService(NsdManager::class.java)
    private val main = Handler(Looper.getMainLooper())

    /** 服务名 → 当前条目（未解析 / 已解析）。 */
    private val services = LinkedHashMap<String, NearbyComputer>()
    private val resolveQueue = ArrayDeque<NsdServiceInfo>()
    private var resolving = false
    private var discovery: NsdManager.DiscoveryListener? = null

    override fun start() {
        if (discovery != null) return
        val manager = nsd ?: run {
            status = LanBrowser.Status.Failed("系统不支持局域网发现")
            return
        }
        if (!hasLocalNetworkPermission(app)) {
            status = LanBrowser.Status.Denied
            return
        }
        val listener = Listener()
        discovery = listener
        status = LanBrowser.Status.Searching
        try {
            manager.discoverServices(LanDiscovery.serviceType, NsdManager.PROTOCOL_DNS_SD, listener)
        } catch (e: SecurityException) {
            discovery = null
            status = LanBrowser.Status.Denied
        } catch (e: RuntimeException) {
            discovery = null
            status = LanBrowser.Status.Failed(e.javaClass.simpleName)
        }
    }

    override fun stop() {
        val listener = discovery
        discovery = null
        if (listener != null) runCatching { nsd?.stopServiceDiscovery(listener) }
        services.clear()
        resolveQueue.clear()
        resolving = false
        computers = emptyList()
        status = LanBrowser.Status.Idle
    }

    private inner class Listener : NsdManager.DiscoveryListener {
        private val active get() = discovery === this

        override fun onDiscoveryStarted(serviceType: String) = onMain { if (active) status = LanBrowser.Status.Searching }

        override fun onDiscoveryStopped(serviceType: String) = Unit

        override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) = onMain {
            if (!active) return@onMain
            discovery = null
            status = LanBrowser.Status.Failed("局域网发现启动失败（$errorCode）")
        }

        override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) = Unit

        override fun onServiceFound(info: NsdServiceInfo) = onMain {
            if (!active) return@onMain
            val name = info.serviceName ?: return@onMain
            if (name !in services) {
                services[name] = LanDiscovery.computer(name, emptyMap(), null)
                publish()
            }
            resolveQueue.addLast(info)
            pumpResolve(this)
        }

        // 服务下线（电脑关了广播）：从列表移除
        override fun onServiceLost(info: NsdServiceInfo) = onMain {
            if (!active) return@onMain
            if (services.remove(info.serviceName) != null) publish()
        }
    }

    /** 旧系统同一时间只能解析一个服务（并发会报 FAILURE_ALREADY_ACTIVE），所以排队逐个来。 */
    private fun pumpResolve(owner: Listener) {
        if (resolving || discovery !== owner) return
        val next = resolveQueue.removeFirstOrNull() ?: return
        val name = next.serviceName
        resolving = true
        val callback = object : NsdManager.ResolveListener {
            override fun onResolveFailed(info: NsdServiceInfo, errorCode: Int) = onMain {
                CoreLog.info(TAG, "resolve failed code=$errorCode")
                finish(name, null)
            }

            override fun onServiceResolved(info: NsdServiceInfo) = onMain { finish(name, info) }

            private fun finish(name: String, info: NsdServiceInfo?) {
                if (discovery !== owner) return
                resolving = false
                if (name in services) {
                    services[name] = if (info == null) {
                        services.getValue(name).copy(resolveFailed = true)
                    } else {
                        LanDiscovery.resolved(
                            serviceName = name,
                            txt = txt(info),
                            servicePort = info.port.takeIf { it > 0 },
                            candidates = addresses(info),
                            allowLoopback = isEmulator, // 模拟器经端口转发访问宿主机，回环只作最后选择
                        )
                    }
                    publish()
                }
                pumpResolve(owner)
            }
        }
        try {
            @Suppress("DEPRECATION") // registerServiceInfoCallback 要 API 34；minSdk 29 统一用 resolveService
            nsd?.resolveService(next, callback)
        } catch (e: RuntimeException) {
            resolving = false
            pumpResolve(owner)
        }
    }

    private fun publish() {
        computers = LanDiscovery.list(services.values)
    }

    private fun onMain(block: () -> Unit) {
        if (Looper.myLooper() == main.looper) block() else main.post(block)
    }

    companion object {
        private const val TAG = "lan-browser"

        /** Android 17（API 37）才有的运行时权限；更早的系统不需要。 */
        const val LOCAL_NETWORK_PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"
        private const val LOCAL_NETWORK_PERMISSION_SDK = 37

        fun hasLocalNetworkPermission(context: Context): Boolean =
            Build.VERSION.SDK_INT < LOCAL_NETWORK_PERMISSION_SDK ||
                context.checkSelfPermission(LOCAL_NETWORK_PERMISSION) == PackageManager.PERMISSION_GRANTED

        private val isEmulator: Boolean
            get() = Build.FINGERPRINT.startsWith("generic") || Build.HARDWARE.contains("ranchu") ||
                Build.HARDWARE.contains("goldfish") || Build.PRODUCT.startsWith("sdk")

        private fun txt(info: NsdServiceInfo): Map<String, String> =
            info.attributes.orEmpty().mapNotNull { (key, value) ->
                value?.let { key to String(it, Charsets.UTF_8) }
            }.toMap()

        private fun addresses(info: NsdServiceInfo): List<String> {
            val hosts: List<InetAddress> = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                info.hostAddresses
            } else {
                @Suppress("DEPRECATION")
                listOfNotNull(info.host)
            }
            return hosts.filterIsInstance<Inet4Address>().mapNotNull { it.hostAddress }
        }
    }
}
