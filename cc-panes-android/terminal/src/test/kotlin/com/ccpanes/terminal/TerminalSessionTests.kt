package com.ccpanes.terminal

import com.ccpanes.core.CoreJson
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import com.ccpanes.core.APIClient
import com.ccpanes.core.TerminalGeometry
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import mockwebserver3.Dispatcher
import mockwebserver3.MockResponse
import mockwebserver3.MockWebServer
import mockwebserver3.RecordedRequest
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.junit.After
import org.junit.Before

/**
 * 会话状态机对着本地假服务端跑一遍（iOS 没有对应用例，Android 补充）：
 * 先连 WS 缓冲 → 取恢复快照 → 按 endSeq 拼接；desync 原地重取；世代号丢弃迟到结果；旧服务端回落。
 * 会话的「主线程」用一条单线程调度器代替。
 */
class TerminalSessionTests {
    private val server = MockWebServer()
    private val executor = Executors.newSingleThreadExecutor()
    private val dispatcher = executor.asCoroutineDispatcher()
    private val scope = CoroutineScope(dispatcher + SupervisorJob())

    private class RecordingSink : TerminalSink {
        val log = CopyOnWriteArrayList<String>()
        override fun reset(geometry: TerminalGeometry?) {
            log += "reset(${geometry?.let { "${it.cols}x${it.rows}" }})"
        }

        override fun resize(geometry: TerminalGeometry) {
            log += "resize(${geometry.cols}x${geometry.rows})"
        }

        override fun write(text: String) {
            log += "write($text)"
        }
    }

    /** 假服务端：`/ws/` 升级后回调 [onSocket]；REST 交给 [rest]。 */
    private class FakeServer(val rest: (String) -> MockResponse) : Dispatcher() {
        @Volatile var socket: WebSocket? = null
        val opened = CountDownLatch(1)
        val received = CopyOnWriteArrayList<String>()
        var onSocket: (WebSocket) -> Unit = {}

        override fun dispatch(request: RecordedRequest): MockResponse {
            val path = request.url.encodedPath
            if (!path.startsWith("/ws/")) return rest(path)
            return MockResponse.Builder().webSocketUpgrade(object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    socket = webSocket
                    onSocket(webSocket)
                    opened.countDown()
                }

                override fun onMessage(webSocket: WebSocket, text: String) {
                    received += text
                }
            }).build()
        }
    }

    @Before
    fun start() = server.start()

    @After
    fun stop() {
        scope.cancel()
        executor.shutdownNow()
        server.close()
    }

    private fun json(body: String, code: Int = 200) = MockResponse.Builder().code(code).body(body).build()

    private fun output(data: String, endSeq: Long) = """{"type":"output","data":"$data","endSeq":$endSeq}"""

    private fun session(canWrite: Boolean = true) =
        TerminalSession("s1", APIClient(server.url("/")), canWrite = canWrite, scope = scope)

    private fun <T> onSession(block: () -> T): T = runBlocking(dispatcher) { block() }

    private fun await(what: String, condition: () -> Boolean) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
        while (!condition()) {
            check(System.nanoTime() < deadline) { "超时：$what" }
            Thread.sleep(10)
        }
    }

    @Test
    fun testSnapshotAndLiveStreamAreSplicedWithoutLossOrDuplication() {
        val snapshots = ArrayDeque(
            listOf(
                """{"delta":"abcd","endSeq":4,"deltaGeometry":{"cols":100,"rows":30}}""",
                """{"delta":"abcdefg","endSeq":7,"deltaGeometry":{"cols":80,"rows":24}}""",
            ),
        )
        lateinit var fake: FakeServer
        fake = FakeServer { path ->
            assertEquals("/api/sessions/s1/recovery-snapshot", path)
            // 快照在 WS 已经推了两帧之后才返回：这两帧被缓冲，按 endSeq 裁掉与快照重叠的部分
            fake.opened.await(5, TimeUnit.SECONDS)
            Thread.sleep(150)
            json(synchronized(snapshots) { snapshots.removeFirst() })
        }
        fake.onSocket = { ws ->
            ws.send(output("bc", 3))
            ws.send(output("de", 5))
        }
        server.dispatcher = fake
        val sink = RecordingSink()
        val session = session()
        onSession {
            session.sink = sink
            session.attach()
            assertEquals(TerminalSession.Phase.Connecting, session.phase)
        }
        await("connected") { onSession { session.phase } == TerminalSession.Phase.Connected }
        await("backlog flushed") { sink.log.size >= 3 }
        assertEquals(listOf("reset(100x30)", "write(abcd)", "write(e)"), sink.log.toList())
        assertEquals(TerminalGeometry(cols = 100, rows = 30), onSession { session.ptyGeometry })

        // 实时帧：新的写入，重复的丢弃
        val ws = checkNotNull(fake.socket)
        ws.send(output("fg", 7))
        ws.send(output("fg", 7))
        await("live frame") { sink.log.size >= 4 }
        assertEquals("write(fg)", sink.log.last())

        // 上行：输入与 resize（本端 resize 同步换网格）
        onSession {
            assertTrue(session.isInteractive)
            session.send("x")
            session.resizePty(cols = 80, rows = 24)
        }
        await("upstream frames") { fake.received.size >= 2 }
        val frames = fake.received.map { CoreJson.parseToJsonElement(it).jsonObject }
        assertEquals(2, frames.size)
        assertEquals(2, frames.map { java.util.UUID.fromString(it.getValue("requestId").jsonPrimitive.content) }.distinct().size)
        assertTrue(frames.all { it["version"].toString() == "1" })
        assertEquals(CoreJson.parseToJsonElement("""{"type":"input","data":"x"}""").jsonObject, frames[0] - "version" - "requestId")
        assertEquals(CoreJson.parseToJsonElement("""{"type":"resize","cols":80,"rows":24}""").jsonObject, frames[1] - "version" - "requestId")
        assertEquals("resize(80x24)", sink.log.last())

        // desync：同一条 WS 上原地重取快照（不重连），重放成全新一屏
        val before = sink.log.size
        ws.send("""{"type":"desync"}""")
        await("resync") { sink.log.size >= before + 2 }
        assertEquals(listOf("reset(80x24)", "write(abcdefg)"), sink.log.drop(before))
        assertEquals(1, server.requestCount - 2, "只握了一次 WS")

        // 带网格的输出帧 = 电脑端 resize 了 PTY：先换网格再写
        ws.send("""{"type":"output","data":"h","endSeq":8,"geometry":{"cols":120,"rows":40}}""")
        await("remote resize") { sink.log.last() == "write(h)" }
        assertEquals("resize(120x40)", sink.log[sink.log.size - 2])

        // exit：停在 exited，不再重连
        ws.send("""{"type":"exit","exitCode":0}""")
        await("exited") { onSession { session.phase } == TerminalSession.Phase.Exited(0) }
        onSession { session.attach() }
        assertEquals(TerminalSession.Phase.Exited(0), onSession { session.phase })
    }

    @Test
    fun testLateSnapshotOfOldGenerationIsDiscarded() {
        val release = CountDownLatch(1)
        val fake = FakeServer {
            release.await(5, TimeUnit.SECONDS)
            json("""{"delta":"late","endSeq":4}""")
        }
        server.dispatcher = fake
        val sink = RecordingSink()
        val session = session()
        onSession {
            session.sink = sink
            session.attach()
            // 切后台：世代推进，途中的快照回来也不能写屏
            session.suspend()
            assertEquals(TerminalSession.Phase.Suspended, session.phase)
        }
        release.countDown()
        Thread.sleep(400)
        assertTrue(sink.log.isEmpty(), sink.log.toString())
        assertEquals(TerminalSession.Phase.Suspended, onSession { session.phase })

        // 回前台：重新 attach，新世代的快照照常生效
        onSession { session.resume() }
        await("reconnected") { onSession { session.phase } == TerminalSession.Phase.Connected }
        assertEquals(listOf("reset(null)", "write(late)"), sink.log.toList())
    }

    @Test
    fun testLegacyServerFallsBackToPlainSnapshotAndReadOnlyIgnoresInput() {
        val fake = FakeServer { path ->
            if (path.endsWith("/recovery-snapshot")) json("""{"message":"not found"}""", 404) else json("""{"data":"legacy"}""")
        }
        server.dispatcher = fake
        val sink = RecordingSink()
        val session = session(canWrite = false)
        onSession {
            session.sink = sink
            session.attach()
        }
        await("connected") { onSession { session.phase } == TerminalSession.Phase.Connected }
        assertEquals(listOf("reset(null)", "write(legacy)"), sink.log.toList())
        // 只读：不发输入、不改 PTY 尺寸、不给「适配本机」
        onSession {
            assertFalse(session.isInteractive)
            session.send("x")
            session.resizePty(80, 24)
            session.setFitsLocal(true)
            assertFalse(session.fitsLocal)
        }
        Thread.sleep(200)
        assertTrue(fake.received.isEmpty())
        onSession { session.detach() }
    }

    @Test
    fun testServerErrorFailsWithoutRetry() {
        server.dispatcher = FakeServer { json("""{"message":"会话不存在"}""", 500) }
        val session = session()
        onSession { session.attach() }
        await("failed") { onSession { session.phase } is TerminalSession.Phase.Failed }
        assertEquals(TerminalSession.Phase.Failed("会话不存在"), onSession { session.phase })
    }

    /** 「适配本机」：连上后把 PTY 改成本机网格；电脑端改回别的尺寸即视为收回。 */
    @Test
    fun testFitLocalResizesPtyAndStopsWhenDesktopTakesBack() {
        val fake = FakeServer { json("""{"delta":"","endSeq":0,"deltaGeometry":{"cols":200,"rows":50}}""") }
        server.dispatcher = fake
        val sink = RecordingSink()
        val session = session()
        onSession {
            session.sink = sink
            session.localGridChanged(TerminalGeometry(cols = 48, rows = 40))
            session.attach()
        }
        await("connected") { onSession { session.phase } == TerminalSession.Phase.Connected }
        // 没点「适配本机」：绝不擅自改共享 PTY 的尺寸
        Thread.sleep(400)
        assertTrue(fake.received.isEmpty(), fake.received.toString())
        onSession {
            session.paneOverflowChanged(true)
            assertTrue(session.suggestsFitLocal)
            session.setFitsLocal(true)
            assertEquals(TerminalGeometry(cols = 48, rows = 40), session.ptyGeometry)
            assertFalse(session.suggestsFitLocal)
        }
        await("resize sent") { fake.received.isNotEmpty() }
        val frame = CoreJson.parseToJsonElement(fake.received.single()).jsonObject
        assertEquals("1", frame["version"].toString())
        java.util.UUID.fromString(frame.getValue("requestId").jsonPrimitive.content)
        assertEquals(CoreJson.parseToJsonElement("""{"type":"resize","cols":48,"rows":40}""").jsonObject, frame - "version" - "requestId")
        assertEquals("resize(48x40)", sink.log.last())

        // 回声（服务端把本端发出的尺寸随输出带回）不算收回
        val ws = checkNotNull(fake.socket)
        ws.send("""{"type":"output","data":"a","endSeq":1,"geometry":{"cols":48,"rows":40}}""")
        await("echo") { sink.log.last() == "write(a)" }
        assertTrue(onSession { session.fitsLocal })
        // 电脑端改回 200 列：自动关闭适配，本端跟着换网格
        ws.send("""{"type":"output","data":"b","endSeq":2,"geometry":{"cols":200,"rows":50}}""")
        await("taken back") { sink.log.last() == "write(b)" }
        assertFalse(onSession { session.fitsLocal })
        assertEquals("resize(200x50)", sink.log[sink.log.size - 2])
        onSession { session.detach() }
    }
}
