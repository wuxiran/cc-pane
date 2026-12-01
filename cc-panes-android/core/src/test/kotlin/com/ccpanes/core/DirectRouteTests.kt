package com.ccpanes.core

import java.io.IOException
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.ProxySelector
import java.net.SocketAddress
import java.net.URI
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import okhttp3.HttpUrl.Companion.toHttpUrl

class DirectRouteTests {
    @Test
    fun testLocalHostsBypassProxy() {
        for (s in listOf(
            "http://127.0.0.1:18080", "http://192.168.1.5", "http://10.0.0.2", "http://172.20.1.1",
            "http://mac.local", "http://100.101.2.3", "http://localhost:1", "http://[::1]:18080",
        )) {
            assertTrue(DirectRoute.isLocal(s.toHttpUrl()), s)
        }
        for (s in listOf("https://host.ts.net", "http://8.8.8.8", "http://172.32.0.1")) {
            assertFalse(DirectRoute.isLocal(s.toHttpUrl()), s)
        }
    }

    @Test
    fun testProxySelectorOnlyDelegatesPublicHosts() {
        val systemProxy = Proxy(Proxy.Type.HTTP, InetSocketAddress.createUnresolved("proxy.corp", 8080))
        val asked = mutableListOf<String>()
        val system = object : ProxySelector() {
            override fun select(uri: URI): List<Proxy> {
                asked += uri.host
                return listOf(systemProxy)
            }

            override fun connectFailed(uri: URI, sa: SocketAddress, ioe: IOException) = Unit
        }
        val selector = DirectRoute.proxySelector { system }
        assertEquals(listOf(Proxy.NO_PROXY), selector.select(URI("http://192.168.1.5:18080/api/health")))
        assertEquals(listOf(Proxy.NO_PROXY), selector.select(URI("http://[::1]:18080/")))
        assertEquals(listOf(systemProxy), selector.select(URI("https://box.tail1.ts.net/")))
        assertEquals(listOf("box.tail1.ts.net"), asked)
        // 没有系统选择器时一律直连
        assertEquals(listOf(Proxy.NO_PROXY), DirectRoute.proxySelector { null }.select(URI("https://example.com/")))
    }

    /** 与 iOS ATS 同口径：IP / 无点主机名 / .local / *.ts.net 可明文，其余公网域名必须 https。 */
    @Test
    fun testCleartextPolicyMatchesAts() {
        for (s in listOf(
            "http://192.168.1.5:18080", "http://100.101.2.3", "http://8.8.8.8", "http://[fd7a::1]:18080",
            "http://mac.local:18080", "http://my-mac:18080", "http://box.tail1.ts.net", "https://example.com",
        )) {
            assertTrue(CleartextPolicy.isPermitted(s.toHttpUrl()), s)
        }
        for (s in listOf("http://example.com", "http://evil-ts.net", "http://ts.net.example.org:18080")) {
            assertFalse(CleartextPolicy.isPermitted(s.toHttpUrl()), s)
        }
    }
}
