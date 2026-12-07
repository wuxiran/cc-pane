package com.ccpanes.core

import java.io.File
import java.nio.file.Files
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking
import mockwebserver3.MockResponse
import mockwebserver3.MockWebServer
import org.junit.After
import org.junit.Before
import org.junit.Test

/** 传输规则（纯函数）+ `/api/transfers*` 真 HTTP 往返（MockWebServer）。 */
class TransferTests {
    private val server = MockWebServer()

    @Before
    fun start() = server.start()

    @After
    fun stop() = server.close()

    private fun api() = APIClient(server.url("/"), token = "ccp_dev_t")

    private fun t(id: String, direction: String = Transfer.TO_PHONE, delivered: Boolean = false, createdAt: Long = 0, expiresAt: Long? = null) =
        Transfer(id = id, direction = direction, fileName = "$id.txt", createdAt = createdAt, expiresAt = expiresAt, delivered = delivered)

    // region 规则

    @Test
    fun testPendingFiltersDirectionDeliveredExpiredKnownAndDedupes() {
        val list = listOf(
            t("new2", createdAt = 20),
            t("new1", createdAt = 10),
            t("new1", createdAt = 10),
            t("up", direction = Transfer.TO_COMPUTER),
            t("acked", delivered = true),
            t("old", expiresAt = 50),
            t("local"),
        )
        val pending = TransferRules.pending(list, known = setOf("local"), nowMillis = 100)
        assertEquals(listOf("new1", "new2"), pending.map { it.id })
    }

    @Test
    fun testUniqueNameAddsSuffixBeforeExtension() {
        assertEquals("a.pdf", TransferRules.uniqueName("a.pdf", emptySet()))
        assertEquals("a (1).pdf", TransferRules.uniqueName("a.pdf", setOf("a.pdf")))
        assertEquals("a (2).pdf", TransferRules.uniqueName("a.pdf", setOf("a.pdf", "a (1).pdf")))
        assertEquals("README (1)", TransferRules.uniqueName("README", setOf("README")))
        assertEquals(".env (1)", TransferRules.uniqueName(".env", setOf(".env")), "点开头不算扩展名")
    }

    @Test
    fun testSafeNames() {
        assertEquals("report.pdf", TransferRules.safeFileName("../../etc/report.pdf"))
        assertEquals("a b.txt", TransferRules.safeFileName("C:\\x\\a b.txt"))
        assertEquals("file", TransferRules.safeFileName("..."))
        assertEquals("ab.txt", TransferRules.safeFileName("a\u0000b?.txt"))
        assertEquals("电脑", TransferRules.folderName("  "))
        assertEquals("mac-mini", TransferRules.folderName("mac-mini"))
    }

    @Test
    fun testHumanSize() {
        assertEquals("512 B", TransferRules.humanSize(512))
        assertEquals("1.5 KB", TransferRules.humanSize(1536))
        assertEquals("12.0 MB", TransferRules.humanSize(12L * 1024 * 1024))
        assertEquals("300 MB", TransferRules.humanSize(300L * 1024 * 1024))
    }

    @Test
    fun testResumeDecision() {
        assertNull(TransferRules.rangeHeader(0))
        assertEquals("bytes=10-", TransferRules.rangeHeader(10))
        assertEquals(TransferRules.Resume.Restart, TransferRules.resume(200, null, 10))
        assertEquals(TransferRules.Resume.Append, TransferRules.resume(206, "bytes 10-99/100", 10))
        assertEquals(TransferRules.Resume.Restart, TransferRules.resume(206, "bytes 0-99/100", 10))
        assertEquals(TransferRules.Resume.Complete, TransferRules.resume(416, "bytes */100", 100))
        assertNull(TransferRules.resume(416, null, 0))
        assertNull(TransferRules.resume(410, null, 0))
    }

    // endregion

    // region HTTP

    @Test
    fun testListDecodesAndSendsSinceAndToken() = runBlocking<Unit> {
        server.enqueue(MockResponse.Builder().body(
            """{"transfers":[{"id":"a","direction":"toPhone","fileName":"r.pdf","size":3,"mimeType":"application/pdf",
               "path":"/x/r.pdf","note":"hi","sender":"agent","senderLabel":"Claude Code · p","targetDeviceId":null,
               "createdAt":5,"expiresAt":9,"delivered":false,"future":1}]}""",
        ).build())
        val list = api().listTransfers(sinceMillis = 42)
        assertEquals("r.pdf", list.single().fileName)
        assertEquals("hi", list.single().note)
        val request = server.takeRequest()
        assertEquals("/api/transfers", request.url.encodedPath)
        assertEquals("42", request.url.queryParameter("since"))
        assertEquals("Bearer ccp_dev_t", request.headers["Authorization"])
    }

    @Test
    fun testOldComputerReturns404AsUnsupported() = runBlocking<Unit> {
        server.enqueue(MockResponse.Builder().code(404).body("Not Found").build())
        assertFailsWith<TransferError.Unsupported> { api().listTransfers() }
    }

    @Test
    fun testAckAndDeletePaths() = runBlocking<Unit> {
        server.enqueue(MockResponse.Builder().code(204).build())
        server.enqueue(MockResponse.Builder().code(404).build())
        api().ackTransfer("a")
        api().deleteTransfer("b") // 404 = 已不存在，不报错
        val ack = server.takeRequest()
        assertEquals("POST", ack.method)
        assertEquals("/api/transfers/a/ack", ack.url.encodedPath)
        val delete = server.takeRequest()
        assertEquals("DELETE", delete.method)
        assertEquals("/api/transfers/b", delete.url.encodedPath)
    }

    @Test
    fun testDownloadResumesWithRange() = runBlocking<Unit> {
        val dir = Files.createTempDirectory("xfer").toFile()
        val part = File(dir, "a.part").apply { writeText("hello ") }
        server.enqueue(MockResponse.Builder().code(206).setHeader("Content-Range", "bytes 6-10/11").body("world").build())
        val total = api().downloadTransfer("a", part)
        assertEquals(11, total)
        assertEquals("hello world", part.readText())
        val request = server.takeRequest()
        assertEquals("/api/transfers/a/content", request.url.encodedPath)
        assertEquals("bytes=6-", request.headers["Range"])
    }

    @Test
    fun testDownloadRestartsWhenServerIgnoresRange() = runBlocking<Unit> {
        val part = File(Files.createTempDirectory("xfer").toFile(), "a.part").apply { writeText("stale-bytes") }
        server.enqueue(MockResponse.Builder().code(200).body("fresh").build())
        assertEquals(5, api().downloadTransfer("a", part))
        assertEquals("fresh", part.readText())
    }

    @Test
    fun testDownloadGoneMapsTo410() = runBlocking<Unit> {
        val part = File(Files.createTempDirectory("xfer").toFile(), "a.part")
        server.enqueue(MockResponse.Builder().code(410).body("gone").build())
        assertFailsWith<TransferError.Gone> { api().downloadTransfer("a", part) }
    }

    @Test
    fun testUploadStreamsRawBodyWithQuery() = runBlocking<Unit> {
        server.enqueue(MockResponse.Builder().body(
            """{"id":"u","direction":"toComputer","fileName":"photo 1.jpg","size":4,"path":"/Users/x/.cc-panes/uploads/photo_1.jpg","createdAt":1}""",
        ).build())
        var progress = 0L
        val saved = api().uploadTransfer(
            fileName = "photo 1.jpg", length = 4, mimeType = "image/jpeg",
            open = { "abcd".byteInputStream() }, sessionId = "s1", onProgress = { sent, _ -> progress = sent },
        )
        assertEquals("/Users/x/.cc-panes/uploads/photo_1.jpg", saved.path)
        assertEquals(4, progress)
        val request = server.takeRequest()
        assertEquals("PUT", request.method)
        assertEquals("/api/transfers/upload", request.url.encodedPath)
        assertEquals("photo 1.jpg", request.url.queryParameter("fileName"))
        assertEquals("s1", request.url.queryParameter("sessionId"))
        assertEquals("abcd", request.body?.utf8())
        assertEquals("4", request.headers["Content-Length"])
        assertTrue(request.headers["Content-Type"].orEmpty().startsWith("image/jpeg"))
    }

    @Test
    fun testUploadTooLarge() = runBlocking<Unit> {
        server.enqueue(MockResponse.Builder().code(413).build())
        assertFailsWith<TransferError.TooLarge> {
            api().uploadTransfer("big.bin", 1, null, open = { "x".byteInputStream() })
        }
    }

    // endregion
}
