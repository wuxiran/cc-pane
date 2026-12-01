package com.ccpanes.core

import java.io.IOException
import java.net.Proxy
import java.net.ProxySelector
import java.net.SocketAddress
import java.net.URI
import okhttp3.HttpUrl

/**
 * 本机 / 局域网地址一律直连，不走系统代理。
 *
 * 实测（iOS 模拟器继承 Mac 的 HTTP 代理；Android 模拟器 / 配了 Wi-Fi 代理的真机同理）：
 * REST 经代理能通，WebSocket 升级却在代理处被断开。连电脑本就该直连；
 * 公网 / Tailscale HTTPS 地址仍尊重系统代理。
 */
object DirectRoute {
    fun isLocal(url: HttpUrl): Boolean = isLocalHost(url.host)

    fun isLocalHost(rawHost: String): Boolean {
        val host = rawHost.lowercase().removePrefix("[").removeSuffix("]")
        if (host == "localhost" || host.endsWith(".local") || host == "::1") return true
        val parts = host.split(".").mapNotNull { it.toIntOrNull() }
        if (parts.size != 4) return false
        val (a, b) = parts
        return when {
            a == 127 || a == 10 -> true
            a == 192 && b == 168 -> true
            a == 169 && b == 254 -> true
            a == 172 && b in 16..31 -> true
            a == 100 && b in 64..127 -> true // CGNAT / Tailscale 100.x
            else -> false
        }
    }

    /** OkHttp 用的代理选择器：本机 / 局域网主机返回 `NO_PROXY`，其余交给系统默认选择器。 */
    fun proxySelector(fallback: () -> ProxySelector? = ProxySelector::getDefault): ProxySelector =
        DirectRouteProxySelector(fallback)
}

private class DirectRouteProxySelector(private val fallback: () -> ProxySelector?) : ProxySelector() {
    private fun system(): ProxySelector? = fallback()?.takeIf { it !== this }

    override fun select(uri: URI?): List<Proxy> {
        val host = uri?.host
        if (uri == null || host == null || DirectRoute.isLocalHost(host)) return listOf(Proxy.NO_PROXY)
        return system()?.select(uri)?.takeIf { it.isNotEmpty() } ?: listOf(Proxy.NO_PROXY)
    }

    override fun connectFailed(uri: URI?, address: SocketAddress?, failure: IOException?) {
        if (uri == null || address == null || failure == null) return
        if (uri.host?.let(DirectRoute::isLocalHost) == true) return
        system()?.connectFailed(uri, address, failure)
    }
}
