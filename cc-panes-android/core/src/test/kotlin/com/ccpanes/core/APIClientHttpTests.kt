package com.ccpanes.core

import java.util.concurrent.TimeUnit
import org.junit.After
import org.junit.Before
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.milliseconds
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import mockwebserver3.MockResponse
import mockwebserver3.MockWebServer
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener

/** 真 HTTP 往返（MockWebServer）：端点、请求体字段、状态码映射、Cookie 会话、WS 封装。 */
class APIClientHttpTests {
    private val server = MockWebServer()

    @Before
    fun start() = server.start()

    @After
    fun stop() = server.close()

    private fun json(code: Int = 200, body: String = "") = MockResponse.Builder().code(code).body(body).build()

    private fun api(token: String? = null, cookies: CookieStore = CookieStore(), prefix: String = "/") =
        APIClient(server.url(prefix), token = token, cookies = cookies)

    private fun fields(body: String?): Map<String, String> =
        (CoreJson.parseToJsonElement(body.orEmpty()) as JsonObject).mapValues { (it.value as JsonPrimitive).content }

    @Test
    fun testNullAndEmptyBodiesDecodeAsNoSnapshot() = runBlocking<Unit> {
        server.enqueue(json(body = "null"))
        server.enqueue(json(body = ""))
        server.enqueue(json(body = """{"delta":"abc","endSeq":42,"checkpoint":{"snapshotAnsi":"x","cols":80,"rows":24}}"""))
        val api = api()
        assertNull(api.layoutSnapshot(scopedLayoutProfileId))
        assertNull(api.recoverySnapshot("s1"))
        val snapshot = api.recoverySnapshot("s1")
        assertEquals(42, snapshot?.endSeq)
        assertEquals(TerminalGeometry(80, 24), snapshot?.geometry)
        assertEquals("/api/layout-snapshot/layout-scope.workspace.default", server.takeRequest().url.encodedPath)
        assertEquals("/api/sessions/s1/recovery-snapshot", server.takeRequest().url.encodedPath)
    }

    @Test
    fun testSessionsDecodeAndTolerateUnknownFields() = runBlocking<Unit> {
        server.enqueue(json(body = """[{"sessionId":"a","status":"idle","exitCode":3221225786,"newField":{"x":1}},
            {"sessionId":"b","status":"toolRunning","currentToolName":"Bash","updatedAt":1700000000000}]"""))
        val sessions = api().sessions()
        assertEquals(listOf("a", "b"), sessions.map { it.id })
        assertTrue(sessions[0].exited, "Windows 退出码超出 Int32 也能解")
        assertEquals("Bash", sessions[1].currentToolName)
    }

    @Test
    fun testPathPrefixQueryAndOutputLines() = runBlocking<Unit> {
        server.enqueue(json(body = """{"lines":["a","b"]}"""))
        server.enqueue(json(body = "null"))
        server.enqueue(json(body = "[]"))
        val api = api(prefix = "/ccpanes/")
        assertEquals(listOf("a", "b"), api.sessionOutput("s 1", lines = 24))
        assertEquals(emptyList(), api.sessionOutput("s2"))
        api.launchHistory(limit = 100)
        assertEquals("/ccpanes/api/sessions/s%201/output?lines=24", server.takeRequest().target)
        assertEquals("/ccpanes/api/sessions/s2/output?lines=2", server.takeRequest().target)
        assertEquals("/ccpanes/api/launch-history?limit=100", server.takeRequest().target)
    }

    @Test
    fun testErrorMapping() = runBlocking<Unit> {
        server.enqueue(json(403, """{"message":"只读模式"}"""))
        server.enqueue(json(403, ""))
        server.enqueue(json(500, "boom"))
        server.enqueue(json(200, """{"sessionId":7}"""))
        server.enqueue(json(200, "[]"))
        val api = api()
        assertEquals("只读模式", assertFailsWith<APIError.Forbidden> { api.sessions() }.message)
        assertEquals("访问被拒绝", assertFailsWith<APIError.Forbidden> { api.sessions() }.message)
        val http = assertFailsWith<APIError.Http> { api.sessions() }
        assertEquals(500, http.code)
        assertEquals("boom", http.message)
        assertFailsWith<APIError.Decoding> { api.sessions() }
        // 非空类型遇到空结果也按解码错处理
        assertFailsWith<APIError.Decoding> { api.authStatus() }
    }

    @Test
    fun testNetworkFailureIsNetworkError() = runBlocking<Unit> {
        val port = server.port
        server.close()
        val error = assertFailsWith<APIError.Network> { APIClient("http://127.0.0.1:$port".toHttpUrl()).sessions() }
        assertTrue(error.isNetwork)
        assertFalse(AddressProbe.healthProbe("http://127.0.0.1:$port".toHttpUrl()))
    }

    @Test
    fun testPublicCleartextIsBlockedBeforeConnecting() = runBlocking<Unit> {
        val error = assertFailsWith<APIError.Network> { APIClient("http://example.com".toHttpUrl()).sessions() }
        assertTrue(error.message.orEmpty().contains(CleartextPolicy.MESSAGE))
    }

    @Test
    fun testCreateSessionRegistersLaunchRecordFirst() = runBlocking<Unit> {
        server.enqueue(json(204))
        server.enqueue(json(body = """{"sessionId":"new-1"}"""))
        val id = api(token = "ccp_dev_x").createSession(
            projectPath = "C:\\code\\app", workspaceName = "ws", workspacePath = null,
            cliTool = CliTool.Codex, resumeId = null, cols = 60, rows = 40,
        )
        assertEquals("new-1", id)

        val record = server.takeRequest()
        assertEquals("POST /api/launch-history", "${record.method} ${record.url.encodedPath}")
        assertEquals("application/json", record.headers["Content-Type"])
        val recordBody = fields(record.body?.utf8())
        assertEquals("app", recordBody["projectName"])
        assertEquals("codex", recordBody["cliTool"])
        assertTrue(recordBody.getValue("projectId").startsWith("android-"))

        val create = server.takeRequest()
        assertEquals("POST /api/sessions", "${create.method} ${create.url.encodedPath}")
        val body = fields(create.body?.utf8())
        assertEquals(recordBody["projectId"], body["launchId"], "同一个 launchId 把 PTY 绑到启动记录上")
        assertEquals("true", body["launchClaude"])
        assertEquals("60", body["cols"])
        assertEquals(setOf("projectPath", "workspaceName", "cliTool", "launchClaude", "cols", "rows", "launchId"), body.keys, "null 字段不下发")
    }

    @Test
    fun testCreateSessionSurvivesLaunchRecordFailureAndPlainTerminal() = runBlocking<Unit> {
        server.enqueue(json(500, "no table"))
        server.enqueue(json(body = """{"sessionId":"t-1"}"""))
        server.enqueue(json(204))
        val api = api()
        assertEquals("t-1", api.createSession("/w", null, cliTool = CliTool.None, resumeId = "r1", cols = 80, rows = 24))
        server.takeRequest()
        val body = fields(server.takeRequest().body?.utf8())
        assertEquals("false", body["launchClaude"])
        assertEquals("none", body["cliTool"])
        assertEquals("r1", body["resumeId"])
        api.killSession("t-1")
        val kill = server.takeRequest()
        assertEquals("DELETE /api/sessions/t-1", "${kill.method} ${kill.url.encodedPath}")
    }

    @Test
    fun testCookieSessionLoginIsReusedByRestAndWebSocket() = runBlocking<Unit> {
        server.enqueue(MockResponse.Builder().code(200).addHeader("Set-Cookie", "ccp_web_session=abc; Path=/; HttpOnly").build())
        server.enqueue(json(body = """{"authRequired":true,"authenticated":true,"username":"u","readOnly":true,"remoteAuthenticatedWrite":true}"""))
        val cookies = CookieStore()
        val api = api(cookies = cookies)
        api.login("u", "p")
        val status = api.authStatus()
        assertTrue(status.canWrite)
        server.takeRequest()
        assertEquals("ccp_web_session=abc", server.takeRequest().headers["Cookie"])
        // WS 握手手动带 Cookie；带令牌的客户端不带
        assertEquals("ccp_web_session=abc", api.terminalSocketRequest("s").header("Cookie"))
        assertNull(api(token = "ccp_dev_x", cookies = cookies).terminalSocketRequest("s").header("Cookie"))
        // 别的服务器拿不到这台的 Cookie
        assertNull(cookies.header("http://192.168.9.9:18080/".toHttpUrl()))
        cookies.clear(server.url("/"))
        assertNull(cookies.header(server.url("/")))
    }

    @Test
    fun testCookieStorePersistsOnlyCookiesWithExpiry() {
        val backing = MemoryKeyValueStore()
        val url = "http://192.168.1.2:18080/".toHttpUrl()
        val store = CookieStore(backing)
        store.saveFromResponse(
            url,
            listOfNotNull(
                okhttp3.Cookie.parse(url, "keep=1; Max-Age=3600; Path=/"),
                okhttp3.Cookie.parse(url, "session=2; Path=/"),
            ),
        )
        assertEquals("keep=1; session=2", store.header(url))
        assertEquals("keep=1", CookieStore(backing).header(url), "重启后只剩带过期时间的")
        store.saveFromResponse(url, listOfNotNull(okhttp3.Cookie.parse(url, "keep=; Max-Age=0; Path=/")))
        assertNull(CookieStore(backing).header(url), "服务端清 Cookie（退出登录）")
    }

    @Test
    fun testHealthProbeAndPairOverHttp() = runBlocking<Unit> {
        server.enqueue(json(body = """{"ok":true}"""))
        server.enqueue(json(body = """{"ok":false}"""))
        server.enqueue(json(body = "pong"))
        server.enqueue(json(503))
        server.enqueue(json(body = """{"token":"ccp_dev_new","hostname":"mac"}"""))
        server.enqueue(json(403, "This computer does not accept device connections"))
        val base = server.url("/")
        assertTrue(AddressProbe.healthProbe(base))
        assertFalse(AddressProbe.healthProbe(base))
        assertTrue(AddressProbe.healthProbe(base), "旧服务端不回 JSON：200 即视为在线")
        assertFalse(AddressProbe.healthProbe(base))
        assertEquals("/api/health", server.takeRequest().url.encodedPath)
        repeat(3) { server.takeRequest() }

        assertEquals(PairResult("ccp_dev_new", "mac"), DevicePairing.pair(base, "123 456", "Pixel 9"))
        assertEquals(mapOf("code" to "123456", "name" to "Pixel 9"), fields(server.takeRequest().body?.utf8()))
        assertFailsWith<PairingError.NotAccepting> { DevicePairing.pair(base, "123456", "Pixel 9") }
    }

    @Test
    fun testSocketConnectionDeliversFramesThenClosed() = runBlocking<Unit> {
        server.enqueue(
            MockResponse.Builder().webSocketUpgrade(object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    webSocket.send("""{"type":"output","data":"hi"}""")
                }

                override fun onMessage(webSocket: WebSocket, text: String) {
                    webSocket.send("echo:$text")
                    webSocket.close(1000, null)
                }
            }).build(),
        )
        val api = api(token = "ccp_dev_x")
        val socket = SocketConnection(api.terminalSocketRequest("s1"), category = "test")
        val frames = mutableListOf<SocketFrame>()
        withTimeout(10_000) {
            socket.open().collect { frame ->
                frames += frame
                if (frame == SocketFrame.Text("""{"type":"output","data":"hi"}""")) assertTrue(socket.send("ping"))
            }
        }
        assertEquals(
            listOf(SocketFrame.Opened, SocketFrame.Text("""{"type":"output","data":"hi"}"""), SocketFrame.Text("echo:ping"), SocketFrame.Closed),
            frames,
        )
        assertEquals("/ws/s1?token=ccp_dev_x", server.takeRequest(5, TimeUnit.SECONDS)?.target)
        assertFalse(socket.send("late"), "关闭后发送失败")
    }

    @Test
    fun testSocketConnectionRejectedHandshakeEndsWithClosed() = runBlocking<Unit> {
        server.enqueue(json(401))
        val socket = SocketConnection(api().terminalSocketRequest("s1"), category = "test", handshakeTimeout = 500.milliseconds)
        val frames = withTimeout(10_000) { socket.open().toList() }
        assertEquals(listOf<SocketFrame>(SocketFrame.Closed), frames)
    }
}
