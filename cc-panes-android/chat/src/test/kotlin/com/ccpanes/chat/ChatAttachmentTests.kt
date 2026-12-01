package com.ccpanes.chat

import java.util.Base64
import java.util.UUID
import org.junit.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** 对话附图：请求体组装、压缩预算、引擎能力门禁、对话记录里的图片（含历史省略占位）。 */
class ChatAttachmentTests {
    // region 请求体

    private fun bytes(count: Int) = ByteArray(count) { (it % 251).toByte() }

    private fun jpeg(count: Int) = PromptImage("image/jpeg", bytes(count), pixelWidth = 10, pixelHeight = 10)

    private fun decode(base64: String?) = base64?.let { Base64.getDecoder().decode(it) }

    @Test
    fun promptBodyImagesThenText() {
        val a = jpeg(300)
        val b = jpeg(500)
        val body = AcpClient.promptBody("看下这个报错", listOf(a, b), promptId = "android-1")
        val blocks = body["blocks"].array!!
        assertEquals(listOf("image", "image", "text"), blocks.map { it["type"].string }, "图片块在前、文本块在后（同桌面）")
        assertEquals("image/jpeg", blocks[0]["mimeType"].string)
        assertContentEquals(a.data, decode(blocks[0]["data"].string))
        assertContentEquals(b.data, decode(blocks[1]["data"].string))
        assertEquals("看下这个报错", blocks[2]["text"].string)
        assertEquals("android-1", body["promptId"].string)
    }

    @Test
    fun promptBodyImageOnlyHasNoEmptyTextBlock() {
        val body = AcpClient.promptBody("", listOf(jpeg(10)), promptId = "p")
        assertEquals(listOf("image"), body["blocks"].array?.map { it["type"].string })
        // 纯文本保持旧形状
        assertEquals(listOf("text"), AcpClient.promptBody("hi", promptId = "p")["blocks"].array?.map { it["type"].string })
    }

    @Test
    fun budgetEstimateCoversRealBody() {
        val images = listOf(jpeg(120_000), jpeg(80_001))
        val text = "带 \"引号\" 和换行\n的文字，还有 a/b/c 路径"
        val actual = AcpClient.encode(AcpClient.promptBody(text, images, promptId = "android-${UUID.randomUUID()}")).toByteArray().size
        val estimate = PromptBudget.estimate(PromptBudget.jsonBytes(text), images.map { it.data.size })
        assertTrue(estimate >= actual, "估算必须不小于真实体积，否则可能越过 2MB 静默 413（$estimate < $actual）")
        assertTrue(estimate - actual < 1_000)
        assertFalse(AcpClient.encode(AcpClient.promptBody(text, images, promptId = "p")).contains("\\/"), "「/」不转义")
    }

    // endregion

    // region 压缩（尺寸 / 预算逻辑；Bitmap 的实际编码要在设备上验证）

    /** 假图片：编码体积 ≈ 像素数 × 画质 ÷ 4（噪声图的量级），用来逼出预算降级。 */
    private fun fakeEncode(source: PixelSize, step: ImageAttachmentEncoder.Step): PromptImage {
        val target = ImageAttachmentEncoder.targetPixels(source, step)
        val size = (target.width * target.height * step.quality / 4).toInt()
        return PromptImage("image/jpeg", ByteArray(size), target.width.toInt(), target.height.toInt())
    }

    private fun fit(images: List<PixelSize>, text: String, maxBodyBytes: Int = PromptBudget.MAX_BODY_BYTES) =
        ImageAttachmentEncoder.fit(images, text, maxBodyBytes, pixelSize = { it }, encode = ::fakeEncode)

    @Test
    fun singleLargeImageScaledTo2048AndUnderBudget() {
        val out = fit(listOf(PixelSize(2600, 1300)), "hi")
        assertEquals(1, out.size)
        assertTrue(maxOf(out[0].pixelWidth, out[0].pixelHeight) <= 2048)
        assertEquals("image/jpeg", out[0].mimeType)
        val body = AcpClient.encode(AcpClient.promptBody("hi", out, promptId = "android-x")).toByteArray().size
        assertTrue(body <= PromptBudget.MAX_BODY_BYTES)
    }

    @Test
    fun multipleImagesShareOneBudget() {
        val images = List(4) { PixelSize(1400, 1000) }
        val text = "长文本".repeat(2_000)
        val out = fit(images, text)
        assertEquals(4, out.size)
        val body = AcpClient.encode(AcpClient.promptBody(text, out, promptId = "android-x")).toByteArray().size
        assertTrue(body <= PromptBudget.MAX_BODY_BYTES, "整批 base64 + 文本不超过 1.8MB")
    }

    @Test
    fun smallImageIsNotUpscaled() {
        val out = fakeEncode(PixelSize(300, 200), ImageAttachmentEncoder.ladder[0])
        assertEquals(300, out.pixelWidth)
        assertEquals(200, out.pixelHeight)
    }

    @Test
    fun overBudgetThrowsClearError() {
        val error = assertFailsWith<ImageAttachmentError.OverBudget> {
            fit(List(3) { PixelSize(1200, 900) }, "", maxBodyBytes = 30_000)
        }
        assertEquals(3, error.count)
        assertTrue(error.message!!.contains("1.8 MB"))
    }

    @Test
    fun emptyBatchAndEmptyImage() {
        assertTrue(fit(emptyList(), "hi").isEmpty())
        assertEquals(PixelSize.Zero, ImageAttachmentEncoder.targetPixels(PixelSize(0, 10), ImageAttachmentEncoder.ladder[0]))
    }

    // endregion

    // region 能力门禁

    private fun snapshot(capabilities: Any?, phase: String = "ready"): AcpChatSnapshot {
        val raw = mutableMapOf<String, Any?>("chatId" to "c", "engineId" to "claude", "phase" to phase)
        if (capabilities != null) raw["agentCapabilities"] = capabilities
        return AcpChatSnapshot(jsonOf(raw))
    }

    private fun imageCapability(value: Boolean?) =
        mapOf("promptCapabilities" to if (value == null) emptyMap() else mapOf("image" to value))

    @Test
    fun attachDisabledWhenImageCapabilityFalse() {
        val off = ChatAttachmentAvailability.evaluate(snapshot(imageCapability(false)), readOnly = false, engineLabel = "Codex")
        assertFalse(off.isAvailable)
        assertTrue(off.reason?.contains("Codex 不支持图片") == true)
        // 缺省 = false（ACP 规定）
        assertFalse(ChatAttachmentAvailability.evaluate(snapshot(imageCapability(null)), readOnly = false, engineLabel = "X").isAvailable)
        assertEquals(
            ChatAttachmentAvailability.Available,
            ChatAttachmentAvailability.evaluate(snapshot(imageCapability(true)), readOnly = false, engineLabel = "Claude"),
        )
    }

    @Test
    fun attachDisabledBeforeHandshakeReadOnlyOrEnded() {
        assertFalse(
            ChatAttachmentAvailability.evaluate(snapshot(null), readOnly = false, engineLabel = "C").isAvailable,
            "initialize 前不知道能力",
        )
        assertFalse(ChatAttachmentAvailability.evaluate(null, readOnly = false, engineLabel = "C").isAvailable)
        val on = imageCapability(true)
        assertFalse(ChatAttachmentAvailability.evaluate(snapshot(on), readOnly = true, engineLabel = "C").isAvailable)
        assertFalse(ChatAttachmentAvailability.evaluate(snapshot(on, phase = "exited"), readOnly = false, engineLabel = "C").isAvailable)
    }

    @Test
    fun sessionReflectsSnapshotCapability() = sessionTest { scope ->
        val session = AcpChatSession("mock-done", MockAcpService(), canWrite = true, scope = scope)
        assertFalse(session.attachmentAvailability("Codex").isAvailable, "快照未到")
    }

    // endregion

    // region 对话记录

    private val f = EventFactory()
    private val s = AcpChatState()

    private fun base64(data: ByteArray) = Base64.getEncoder().encodeToString(data)

    @Test
    fun userPromptWithImageShowsThumbnailData() {
        val data = byteArrayOf(1, 2, 3, 4)
        s.apply(
            f.event(
                "user_prompt",
                mapOf(
                    "promptId" to "desk-1", "origin" to "desktop",
                    "blocks" to listOf(
                        mapOf("type" to "image", "mimeType" to "image/png", "data" to base64(data)),
                        mapOf("type" to "text", "text" to "这是截图"),
                    ),
                ),
            ),
        )
        assertEquals(1, s.items.size)
        assertEquals(ChatItemKind.User("这是截图"), s.items[0].kind, "图片不再降级成「[image]」文字")
        assertEquals(listOf(ChatImage("image/png", data)), s.items[0].images)
    }

    @Test
    fun historyOmittedImageBecomesPlaceholder() {
        s.apply(
            f.event(
                "user_prompt",
                mapOf(
                    "promptId" to "p1",
                    "blocks" to listOf(
                        mapOf("type" to "image", "mimeType" to "image/jpeg", "historyImageDataOmitted" to true, "historyImageDataBytes" to 812_345),
                    ),
                ),
            ),
        )
        assertEquals(1, s.items.size, "只有图片的消息也要上屏")
        assertEquals(ChatItemKind.User(""), s.items[0].kind)
        assertTrue(s.items[0].images.first().isOmitted)
        assertEquals(812_345, s.items[0].images.first().omittedBytes)
        // 坏 base64 也不崩：当作无字节
        s.apply(f.event("user_prompt", mapOf("promptId" to "p2", "blocks" to listOf(mapOf("type" to "image", "data" to "%%%")))))
        assertEquals("image/png", s.items.last().images.first().mimeType)
        assertTrue(s.items.last().images.first().isOmitted)
    }

    @Test
    fun localSendWithImagesIsNotDuplicatedByEcho() {
        val image = jpeg(16)
        s.addLocalUser("看图", promptId = "android-1", images = listOf(image.chatImage))
        val imageBlock = mapOf("type" to "image", "mimeType" to "image/jpeg", "data" to image.base64)
        s.apply(
            f.event(
                "user_prompt",
                mapOf("promptId" to "android-1", "origin" to "mobile", "blocks" to listOf(imageBlock, mapOf("type" to "text", "text" to "看图"))),
            ),
        )
        // 适配器再经 user_message_chunk 回显图片 + 文字
        s.apply(f.update(mapOf("sessionUpdate" to "user_message_chunk", "content" to imageBlock)))
        s.apply(f.update(userChunk("看图")))
        assertEquals(1, s.items.size)
        assertEquals(1, s.items[0].images.size)
        assertFalse(s.items[0].promptPending)
    }

    @Test
    fun replayedUserImageChunkJoinsBubble() {
        s.apply(f.update(userChunk("旧消息")))
        s.apply(
            f.update(
                mapOf(
                    "sessionUpdate" to "user_message_chunk",
                    "content" to mapOf("type" to "image", "mimeType" to "image/png", "historyImageDataOmitted" to true),
                ),
            ),
        )
        assertEquals(1, s.items.size)
        assertEquals(ChatItemKind.User("旧消息"), s.items[0].kind)
        assertTrue(s.items[0].images.first().isOmitted)
    }

    // endregion

    // region 长截图短边下限

    @Test
    fun longScreenshotKeepsReadableShortEdge() {
        val step = ImageAttachmentEncoder.ladder[0]
        val target = ImageAttachmentEncoder.targetPixels(PixelSize(1179, 10_000), step)
        assertEquals(1000.0, target.width, "只按长边 2048 缩会把宽度压到 241px，文字不可读")
        assertEquals(Math.floor(10_000 * 1000 / 1179.0 + 0.5), target.height)
        // 常规照片 / 截图：仍按长边 2048
        assertEquals(PixelSize(2048, 1536), ImageAttachmentEncoder.targetPixels(PixelSize(4032, 3024), step))
        // 原图短边本就小于下限：不放大
        assertEquals(PixelSize(600, 5000), ImageAttachmentEncoder.targetPixels(PixelSize(600, 5000), step))
        // 超长：像素面积兜底
        val huge = ImageAttachmentEncoder.targetPixels(PixelSize(1290, 60_000), step)
        assertTrue(huge.width * huge.height <= ImageAttachmentEncoder.MAX_PIXEL_AREA * 1.001)
    }

    @Test
    fun ladderFloorsNeverIncreaseAndStayReadable() {
        val floors = ImageAttachmentEncoder.ladder.map { it.minShortEdge }
        assertEquals(floors.sortedDescending(), floors, "阶梯越往后越宽松")
        assertTrue(floors.min() >= 720)
        assertEquals(1000.0, ImageAttachmentEncoder.ladder[0].minShortEdge)
    }

    @Test
    fun longImageOverBudgetSuggestsSplitting() {
        val error = assertFailsWith<ImageAttachmentError.LongImageOverBudget> {
            fit(listOf(PixelSize(400, 1600)), "", maxBodyBytes = 20_000)
        }
        assertTrue(error.message!!.contains("裁成几段"))
    }

    // endregion

    // region 缩略图稳定 id

    @Test
    fun contentKeyDistinguishesSameSizeImages() {
        val a = ChatImage("image/png", byteArrayOf(1, 2, 3, 4))
        val b = ChatImage("image/png", byteArrayOf(4, 3, 2, 1))
        assertNotEquals(a.contentKey, b.contentKey, "同样大小的两张图不能共用缩略图任务")
        assertNotEquals(a, b)
        assertEquals(a.contentKey, ChatImage("image/jpeg", byteArrayOf(1, 2, 3, 4)).contentKey)
        assertEquals(16, a.contentKey.length)
        assertEquals("", ChatImage("image/png", null).contentKey)
        val c = a.withData(byteArrayOf(9))
        assertEquals(ChatImage.contentKey(byteArrayOf(9)), c.contentKey, "改字节后 key 跟着变")
    }

    // endregion

    // region 发送失败 / 清理口径

    @Test
    fun postFailureMarksLocalBubble() {
        s.addLocalUser("看图", promptId = "android-1", images = listOf(jpeg(8).chatImage))
        assertTrue(s.items[0].promptPending)
        s.markPromptFailed("android-1", "HTTP 413")
        assertFalse(s.items[0].promptPending)
        assertEquals("HTTP 413", s.items[0].promptError)
        // 已确认的不会被误标
        s.addLocalUser("ok", promptId = "android-2")
        s.apply(
            f.event(
                "user_prompt",
                mapOf("promptId" to "android-2", "origin" to "mobile", "blocks" to listOf(mapOf("type" to "text", "text" to "ok"))),
            ),
        )
        s.markPromptFailed("android-2", "late")
        assertNull(s.items.last().promptError)
    }

    @Test
    fun composerClearsOnlyWhatWasSent() {
        assertEquals("", ComposerClearing.draft(current = "hi", sent = "hi"))
        assertEquals("hi 又改了", ComposerClearing.draft(current = "hi 又改了", sent = "hi"), "发送期间的编辑保留")
        val left = ComposerClearing.remaining(listOf(1, 2, 3), sentIds = setOf(1, 2)) { it }
        assertEquals(listOf(3), left, "发送期间新加的图保留")
    }

    // endregion
}
