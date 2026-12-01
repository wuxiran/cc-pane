package com.ccpanes.core

import java.io.IOException
import java.net.SocketTimeoutException
import org.junit.After
import org.junit.Before
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking
import mockwebserver3.MockResponse
import mockwebserver3.MockWebServer
import okhttp3.HttpUrl.Companion.toHttpUrl

// PR #131 审阅修复的回归测试里属于 :core 的部分（心跳 / 退避 / 通讯录 / 本机会话的用例在各自模块）。

class LogRedactionTests {
    private val secretURL = "ws://192.168.1.2:18080/ws/abc?token=ccp_dev_SECRET"

    @Test
    fun testExceptionDescribedByTypeOnly() {
        val text = LogRedaction.describe(IOException("lost $secretURL", RuntimeException(secretURL)))
        assertEquals("java.io.IOException", text)
        assertFalse(text.contains("ccp_dev"))
    }

    @Test
    fun testTimeoutAndAPIErrorRedacted() {
        assertFalse(LogRedaction.describe(SocketTimeoutException("timeout $secretURL")).contains("token"))
        assertEquals("APIError.network", LogRedaction.describe(APIError.Network("failed $secretURL")))
        assertEquals("APIError.http(502)", LogRedaction.describe(APIError.Http(502, secretURL)))
        assertEquals("APIError.forbidden", LogRedaction.describe(APIError.Forbidden(secretURL)))
        assertEquals("none", LogRedaction.describe(null))
    }
}

class WebSocketRequestTests {
    @Test
    fun testWebSocketRequestKeepsPrefixAndToken() {
        val api = APIClient("https://box.tail.ts.net/ccpanes/".toHttpUrl(), token = "ccp_dev_x")
        assertEquals(
            "wss://box.tail.ts.net/ccpanes/ws/s1?afterSeq=3&token=ccp_dev_x",
            api.webSocketURL("/ws/s1", listOf("afterSeq" to "3")),
        )
        // OkHttp 内部把 ws(s) 记成 http(s)，路径与查询不变
        assertEquals(
            "https://box.tail.ts.net/ccpanes/ws/s1?afterSeq=3&token=ccp_dev_x",
            api.webSocketRequest("/ws/s1", listOf("afterSeq" to "3")).url.toString(),
        )

        val plain = APIClient("http://192.168.1.2:18080".toHttpUrl(), cookies = CookieStore())
        assertEquals("ws://192.168.1.2:18080/ws/abc", plain.terminalSocketURL("abc"))
    }

    @Test
    fun testTokenIsPercentEncodedInQuery() {
        val api = APIClient("http://192.168.1.2:18080".toHttpUrl(), token = "a+b c")
        assertEquals("ws://192.168.1.2:18080/ws/s?token=a%2Bb%20c", api.terminalSocketURL("s"))
    }

    @Test
    fun testHeartbeatIsWiderThanHandshake() {
        assertTrue(WebSocketKeepAlive.pingInterval > WebSocketKeepAlive.handshakeTimeout)
        assertEquals(25_000, WebSocketKeepAlive.client().pingIntervalMillis)
        assertEquals(0, WebSocketKeepAlive.client().cookieJar.loadForRequest("http://192.168.1.2".toHttpUrl()).size)
    }
}

class LoginErrorTests {
    private val server = MockWebServer()

    @Before
    fun start() = server.start()

    @After
    fun stop() = server.close()

    private fun api(token: String? = null) = APIClient(server.url("/"), token = token, cookies = CookieStore())

    @Test
    fun testLogin401MapsToInvalidCredentials() = runBlocking<Unit> {
        server.enqueue(MockResponse.Builder().code(401).build())
        val error = assertFailsWith<APIError> { api().login("u", "wrong") }
        assertEquals("APIError.invalidCredentials", LogRedaction.describe(error))
        assertEquals("用户名或密码错误", error.message)
        val request = server.takeRequest()
        assertEquals("POST", request.method)
        assertEquals("/api/auth/login", request.url.encodedPath)
        assertEquals("""{"username":"u","password":"wrong"}""", request.body?.utf8())
    }

    @Test
    fun testOther401StillMeansSessionExpired() = runBlocking<Unit> {
        server.enqueue(MockResponse.Builder().code(401).build())
        val error = assertFailsWith<APIError> { api().sessions() }
        assertEquals("APIError.unauthorized", LogRedaction.describe(error))
    }

    @Test
    fun test401WithTokenMeansTokenRejected() = runBlocking<Unit> {
        server.enqueue(MockResponse.Builder().code(401).build())
        var fired = 0
        val api = APIClient(server.url("/"), token = "ccp_dev_x", cookies = CookieStore(), onTokenRejected = { fired++ })
        assertFailsWith<APIError.TokenRejected> { api.sessions() }
        assertEquals(1, fired)
        assertEquals("Bearer ccp_dev_x", server.takeRequest().headers["Authorization"])
    }
}

class InsecureAddressTests {
    @Test
    fun testClassification() {
        assertTrue(AddressBook.isInsecurePublic("http://example.com:18080".toHttpUrl()))
        assertTrue(AddressBook.isInsecurePublic("http://8.8.8.8:18080".toHttpUrl()))
        assertFalse(AddressBook.isInsecurePublic("https://example.com".toHttpUrl()))
        assertFalse(AddressBook.isInsecurePublic("http://192.168.1.2:18080".toHttpUrl()))
        assertFalse(AddressBook.isInsecurePublic("http://box.tail1234.ts.net:18080".toHttpUrl()))
        assertFalse(AddressBook.isInsecurePublic("http://100.101.1.2:18080".toHttpUrl()))
        assertFalse(AddressBook.isInsecurePublic("http://mac.local:18080".toHttpUrl()))
    }

    @Test
    fun testPairingRejectsPublicPlaintext() {
        assertFailsWith<PairingError.InsecureAddress> {
            DevicePairing.pairRequest("http://example.com".toHttpUrl(), code = "123456", deviceName = "x")
        }
        DevicePairing.pairRequest("https://example.com".toHttpUrl(), code = "123456", deviceName = "x")
    }
}

class LinkHealthTests {
    @Test
    fun testOutcomeClassification() {
        assertEquals(RefreshOutcome.Network, RefreshOutcome.of(APIError.Network("x")))
        assertEquals(RefreshOutcome.Network, RefreshOutcome.of(SocketTimeoutException()))
        assertEquals(RefreshOutcome.Failed, RefreshOutcome.of(APIError.Http(500, "")))
        assertEquals(RefreshOutcome.Failed, RefreshOutcome.of(IllegalStateException()))
        assertEquals(RefreshOutcome.Ok, RefreshOutcome.combine(listOf(RefreshOutcome.Ok, RefreshOutcome.Failed)))
        assertEquals(RefreshOutcome.Network, RefreshOutcome.combine(listOf(RefreshOutcome.Ok, RefreshOutcome.Network)))
        assertEquals(RefreshOutcome.Failed, RefreshOutcome.combine(listOf(RefreshOutcome.Failed)))
        assertEquals(RefreshOutcome.Skipped, RefreshOutcome.combine(emptyList()))
    }
}
