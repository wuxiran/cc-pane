package com.ccpanes.core

import java.util.concurrent.atomic.AtomicInteger
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.Request
import okio.Buffer

internal fun Request.bodyText(): String = Buffer().also { body?.writeTo(it) }.readUtf8()

class PairingTests {
    private val base = "http://192.168.1.10:18080".toHttpUrl()

    private fun body(request: Request): Map<String, String> =
        (CoreJson.parseToJsonElement(request.bodyText()) as JsonObject).mapValues { (it.value as JsonPrimitive).content }

    @Test
    fun testPairRequestShape() {
        val request = DevicePairing.pairRequest(base, code = " 012 345 ", deviceName = "吴的 Pixel")
        assertEquals("http://192.168.1.10:18080/api/device/pair", request.url.toString())
        assertEquals("POST", request.method)
        assertEquals("application/json", request.body?.contentType().toString())
        assertNull(request.header("Authorization"), "配对是免鉴权路由")
        assertEquals(mapOf("code" to "012345", "name" to "吴的 Pixel"), body(request))
    }

    @Test
    fun testPairRequestKeepsPathPrefix() {
        val request = DevicePairing.pairRequest("https://box.ts.net/ccpanes/".toHttpUrl(), "123456", "x")
        assertEquals("https://box.ts.net/ccpanes/api/device/pair", request.url.toString())
    }

    @Test
    fun testEmptyDeviceNameFallsBack() {
        val request = DevicePairing.pairRequest(base, code = "123456", deviceName = "  ")
        assertEquals("Android", body(request)["name"])
    }

    @Test
    fun testInvalidCodesRejectedBeforeNetwork() {
        for (code in listOf("12345", "1234567", "12a456", "１２３４５６", "")) {
            assertFailsWith<PairingError.InvalidCode>(code) { DevicePairing.pairRequest(base, code, "x") }
        }
        assertEquals("123456", DevicePairing.normalizeCode("123-456"))
    }

    @Test
    fun testParseSuccessAndErrors() {
        val ok = DevicePairing.parse(200, """{"token":"ccp_dev_abc","hostname":"mac-mini","appVersion":"0.13.5"}""")
        assertEquals(PairResult("ccp_dev_abc", "mac-mini", "0.13.5"), ok)
        assertFailsWith<PairingError.Server> { DevicePairing.parse(200, """{"token":""}""") }
        assertFailsWith<PairingError.Server> { DevicePairing.parse(200, "not json") }
        assertFailsWith<PairingError.Rejected> { DevicePairing.parse(401, "") }
        assertFailsWith<PairingError.NotAccepting> {
            DevicePairing.parse(403, "This computer does not accept device connections")
        }
        assertFailsWith<PairingError.RemoteForbidden> { DevicePairing.parse(403, "Remote access is not allowed") }
        assertFailsWith<PairingError.Unavailable> { DevicePairing.parse(503, "") }
        assertEquals("配对失败（HTTP 500）", assertFailsWith<PairingError.Server> { DevicePairing.parse(500, "") }.message)
        assertEquals("配对失败：boom", assertFailsWith<PairingError.Server> { DevicePairing.parse(500, "boom") }.message)
    }

    @Test
    fun testDeviceInfoDecodes() {
        val json = """{"hostname":"mac-mini","os":"macos","osVersion":"15","arch":"aarch64","appVersion":"0.13.5","uptimeSecs":12,"homeDir":"/Users/x","defaultCwd":"/Users/x","headless":false}"""
        val info = CoreJson.decodeFromString(DeviceInfo.serializer(), json)
        assertEquals("mac-mini", info.hostname)
        assertEquals(false, info.headless)
    }
}

/** 鉴权注入：REST Bearer、WS `?token=`、401 → 令牌失效回调。 */
class APIClientAuthTests {
    private val base = "http://192.168.1.10:18080".toHttpUrl()

    @Test
    fun testTokenGoesToBearerAndWebSocketQuery() {
        val api = APIClient(base, token = "ccp_dev_xyz")
        val request = api.authorize(Request.Builder().url(base)).build()
        assertEquals("Bearer ccp_dev_xyz", request.header("Authorization"))

        assertEquals("ws://192.168.1.10:18080/ws/s-1?token=ccp_dev_xyz", api.terminalSocketURL("s-1"))
        assertNull(api.terminalSocketRequest("s-1").header("Cookie"))

        // 对话 WS（:chat 的 AcpClient.socketRequest 就是这样拼的）
        assertEquals(
            "ws://192.168.1.10:18080/ws/acp/mobile-1?afterSeq=42&token=ccp_dev_xyz",
            api.webSocketURL("/ws/acp/mobile-1", listOf("afterSeq" to "42")),
        )
    }

    @Test
    fun testNoTokenMeansNoAuthHeaderAndNoQuery() {
        val api = APIClient("https://box.tail.ts.net".toHttpUrl(), cookies = CookieStore())
        assertNull(api.authorize(Request.Builder().url(api.baseURL)).build().header("Authorization"))
        assertEquals("wss://box.tail.ts.net/ws/s", api.terminalSocketURL("s"))
    }

    @Test
    fun testUnauthorizedWithTokenNotifies() {
        val fired = AtomicInteger()
        val api = APIClient(base, token = "ccp_dev_xyz", onTokenRejected = { fired.incrementAndGet() })
        val error = api.unauthorizedError()
        assertIs<APIError.TokenRejected>(error)
        assertEquals("令牌失效，请重新配对", error.message)
        assertEquals(1, fired.get())
        assertEquals("会话已过期，请重新登录", APIClient(base).unauthorizedError().message)
    }
}
