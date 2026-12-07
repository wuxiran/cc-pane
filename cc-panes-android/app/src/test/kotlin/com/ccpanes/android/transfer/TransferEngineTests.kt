package com.ccpanes.android.transfer

import com.ccpanes.core.APIClient
import com.ccpanes.core.MemoryKeyValueStore
import java.io.File
import java.nio.file.Files
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking
import mockwebserver3.Dispatcher
import mockwebserver3.MockResponse
import mockwebserver3.MockWebServer
import mockwebserver3.RecordedRequest
import org.junit.After
import org.junit.Before
import org.junit.Test

/** 传输流程：拉列表 → 下载 → 存盘 → ack → 通知；410 / 404 / 重复 / 上传（MockWebServer + 内存落盘）。 */
class TransferEngineTests {
    private val server = MockWebServer()
    private val requests = mutableListOf<String>()
    private var list = """{"transfers":[]}"""
    private val contents = mutableMapOf<String, MockResponse>()
    private var listStatus = 200

    private class MemorySink : TransferSink {
        val saved = mutableMapOf<String, String>()
        override fun save(part: File, folder: String, name: String, mimeType: String?): String {
            val uri = "mem://$folder/$name"
            saved[uri] = part.readText()
            return uri
        }
        override fun delete(uri: String) {
            saved.remove(uri)
        }
    }

    private val sink = MemorySink()
    private val alerts = mutableListOf<String>()
    private val prefs = MemoryKeyValueStore()
    private lateinit var engine: TransferEngine
    private lateinit var target: TransferTarget

    @Before
    fun start() {
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val line = "${request.method} ${request.url.encodedPath}"
                synchronized(requests) { requests += line }
                val path = request.url.encodedPath
                return when {
                    path == "/api/transfers" && request.method == "GET" -> MockResponse.Builder().code(listStatus).body(list).build()
                    path.endsWith("/content") -> contents[path.split("/")[3]] ?: MockResponse.Builder().code(404).build()
                    path.endsWith("/ack") -> MockResponse.Builder().code(204).build()
                    path == "/api/transfers/upload" -> MockResponse.Builder().body(
                        """{"id":"srv-1","direction":"toComputer","fileName":"${request.url.queryParameter("fileName")}","size":${request.body?.size ?: 0},"path":"/u/x","createdAt":1}""",
                    ).build()
                    else -> MockResponse.Builder().code(404).build()
                }
            }
        }
        server.start()
        val cache = Files.createTempDirectory("xfer").toFile()
        engine = TransferEngine(prefs, cache, sink, { alerts += it.fileName }, now = { 1_000 })
        target = TransferTarget("pc1", "mac-mini", APIClient(server.url("/"), token = "t"))
    }

    @After
    fun stop() = server.close()

    private fun item(id: String, name: String = "$id.txt", delivered: Boolean = false, expiresAt: Long = 9_999) =
        """{"id":"$id","direction":"toPhone","fileName":"$name","size":5,"createdAt":10,"expiresAt":$expiresAt,"delivered":$delivered,"note":"n"}"""

    @Test
    fun testPollDownloadsSavesAcksAndAlertsOnce() = runBlocking<Unit> {
        list = """{"transfers":[${item("a", "../r.pdf")},${item("b", delivered = true)},${item("c", expiresAt = 1)}]}"""
        contents["a"] = MockResponse.Builder().body("hello").build()
        assertEquals(1, engine.poll(listOf(target)))
        assertEquals(mapOf("mem://mac-mini/r.pdf" to "hello"), sink.saved)
        assertEquals(listOf("r.pdf"), alerts)
        assertTrue("POST /api/transfers/a/ack" in requests)
        val record = engine.records.single()
        assertEquals(TransferRecord.State.Done, record.state)
        assertEquals(1, engine.unseen)

        // 服务端还没把 delivered 标上（ack 丢了）：本地记过 done 就不再下
        assertEquals(0, engine.poll(listOf(target)))
        assertEquals(1, requests.count { it == "GET /api/transfers/a/content" })

        engine.markSeen()
        assertEquals(0, engine.unseen)
        // 记录跨重启保留
        assertEquals(1, TransferEngine(prefs, File("x"), sink, {}).records.size)
    }

    @Test
    fun testGoneMarksExpiredAndStopsRetrying() = runBlocking<Unit> {
        list = """{"transfers":[${item("g")}]}"""
        contents["g"] = MockResponse.Builder().code(410).build()
        assertEquals(0, engine.poll(listOf(target)))
        assertEquals(TransferRecord.State.Expired, engine.records.single().state)
        engine.poll(listOf(target))
        assertEquals(1, requests.count { it == "GET /api/transfers/g/content" })
        assertTrue(alerts.isEmpty())
    }

    @Test
    fun testFailedDownloadRetriesNextPoll() = runBlocking<Unit> {
        list = """{"transfers":[${item("f")}]}"""
        contents["f"] = MockResponse.Builder().code(500).build()
        engine.poll(listOf(target))
        assertEquals(TransferRecord.State.Failed, engine.records.single().state)
        contents["f"] = MockResponse.Builder().body("ok!!!").build()
        assertEquals(1, engine.poll(listOf(target)))
        assertEquals(TransferRecord.State.Done, engine.records.single().state)
    }

    @Test
    fun testOldComputerMarkedUnsupported() = runBlocking<Unit> {
        listStatus = 404
        assertEquals(0, engine.poll(listOf(target)))
        assertEquals(setOf("pc1"), engine.unsupported)
        listStatus = 200
        engine.poll(listOf(target))
        assertTrue(engine.unsupported.isEmpty(), "升级后恢复")
    }

    @Test
    fun testSendRecordsServerIdAndPath() = runBlocking<Unit> {
        val failed = engine.send(target, listOf(OutgoingFile("a b.txt", 3, "text/plain", "content://x") { "abc".byteInputStream() }))
        assertEquals(0, failed)
        val record = engine.records.single()
        assertEquals("srv-1", record.id)
        assertEquals("/u/x", record.remotePath)
        assertEquals(TransferRecord.State.Done, record.state)
        assertTrue("PUT /api/transfers/upload" in requests)
    }

    @Test
    fun testRemoveReceivedDeletesLocalFile() = runBlocking<Unit> {
        list = """{"transfers":[${item("a")}]}"""
        contents["a"] = MockResponse.Builder().body("hello").build()
        engine.poll(listOf(target))
        engine.remove(engine.records.single(), target.api)
        assertTrue(sink.saved.isEmpty())
        assertTrue(engine.records.isEmpty())
    }
}
