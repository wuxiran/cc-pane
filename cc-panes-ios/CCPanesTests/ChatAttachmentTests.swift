import UIKit
import XCTest
@testable import CCPanes

/// 对话附图：请求体组装、压缩预算、引擎能力门禁、对话记录里的图片（含历史省略占位）。
final class ChatAttachmentTests: XCTestCase {
    // MARK: - 请求体

    private func jpeg(_ bytes: Int) -> PromptImage {
        PromptImage(mimeType: "image/jpeg", data: Data((0..<bytes).map { UInt8($0 % 251) }), pixelWidth: 10, pixelHeight: 10)
    }

    func testPromptBodyImagesThenText() throws {
        let a = jpeg(300), b = jpeg(500)
        let body = AcpClient.promptBody(text: "看下这个报错", images: [a, b], promptId: "ios-1")
        let blocks = try XCTUnwrap(body["blocks"]?.array)
        XCTAssertEqual(blocks.map { $0["type"]?.string }, ["image", "image", "text"], "图片块在前、文本块在后（同桌面）")
        XCTAssertEqual(blocks[0]["mimeType"]?.string, "image/jpeg")
        XCTAssertEqual(blocks[0]["data"]?.string.flatMap { Data(base64Encoded: $0) }, a.data)
        XCTAssertEqual(blocks[1]["data"]?.string.flatMap { Data(base64Encoded: $0) }, b.data)
        XCTAssertEqual(blocks[2]["text"]?.string, "看下这个报错")
        XCTAssertEqual(body["promptId"]?.string, "ios-1")
    }

    func testPromptBodyImageOnlyHasNoEmptyTextBlock() {
        let body = AcpClient.promptBody(text: "", images: [jpeg(10)], promptId: "p")
        XCTAssertEqual(body["blocks"]?.array?.map { $0["type"]?.string }, ["image"])
        // 纯文本保持旧形状
        XCTAssertEqual(AcpClient.promptBody(text: "hi", promptId: "p")["blocks"]?.array?.map { $0["type"]?.string }, ["text"])
    }

    func testBudgetEstimateCoversRealBody() throws {
        let images = [jpeg(120_000), jpeg(80_001)]
        let text = "带 \"引号\" 和换行\n的文字"
        let actual = try AcpClient.encode(AcpClient.promptBody(text: text, images: images,
                                                                   promptId: "ios-\(UUID().uuidString.lowercased())")).count
        let estimate = PromptBudget.estimate(textJSONBytes: PromptBudget.jsonBytes(text), imageBytes: images.map(\.data.count))
        XCTAssertGreaterThanOrEqual(estimate, actual, "估算必须不小于真实体积，否则可能越过 2MB 静默 413")
        XCTAssertLessThan(estimate - actual, 1_000)
    }

    // MARK: - 压缩

    /// 随机噪声图：JPEG 几乎压不动，最能逼出预算降级。
    private func noise(_ width: Int, _ height: Int, seed: UInt64) -> UIImage {
        var rng = seed
        var pixels = [UInt8](repeating: 255, count: width * height * 4)
        for i in stride(from: 0, to: pixels.count, by: 4) {
            rng = rng &* 6364136223846793005 &+ 1442695040888963407
            pixels[i] = UInt8(truncatingIfNeeded: rng >> 24)
            pixels[i + 1] = UInt8(truncatingIfNeeded: rng >> 32)
            pixels[i + 2] = UInt8(truncatingIfNeeded: rng >> 40)
        }
        let provider = CGDataProvider(data: Data(pixels) as CFData)!
        let cg = CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4,
                         space: CGColorSpaceCreateDeviceRGB(),
                         bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                         provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)!
        return UIImage(cgImage: cg)
    }

    func testSingleLargeImageScaledTo2048AndUnderBudget() throws {
        let out = try ImageAttachmentEncoder.fit([noise(2600, 1300, seed: 1)], text: "hi")
        XCTAssertEqual(out.count, 1)
        XCTAssertLessThanOrEqual(max(out[0].pixelWidth, out[0].pixelHeight), 2048)
        XCTAssertEqual(out[0].mimeType, "image/jpeg")
        let body = try AcpClient.encode(AcpClient.promptBody(text: "hi", images: out, promptId: "ios-x")).count
        XCTAssertLessThanOrEqual(body, PromptBudget.maxBodyBytes)
    }

    func testMultipleImagesShareOneBudget() throws {
        let images = (1...4).map { noise(1400, 1000, seed: UInt64($0)) }
        let text = String(repeating: "长文本", count: 2_000)
        let out = try ImageAttachmentEncoder.fit(images, text: text)
        XCTAssertEqual(out.count, 4)
        let body = try AcpClient.encode(AcpClient.promptBody(text: text, images: out, promptId: "ios-x")).count
        XCTAssertLessThanOrEqual(body, PromptBudget.maxBodyBytes, "整批 base64 + 文本不超过 1.8MB")
    }

    func testSmallImageIsNotUpscaled() throws {
        let out = try ImageAttachmentEncoder.encode(noise(300, 200, seed: 9), step: ImageAttachmentEncoder.ladder[0])
        XCTAssertEqual(out.pixelWidth, 300)
        XCTAssertEqual(out.pixelHeight, 200)
    }

    func testOverBudgetThrowsClearError() {
        let images = (1...3).map { noise(1200, 900, seed: UInt64($0 + 10)) }
        XCTAssertThrowsError(try ImageAttachmentEncoder.fit(images, text: "", maxBodyBytes: 30_000)) { error in
            guard case ImageAttachmentError.overBudget(_, let count) = error else { return XCTFail("\(error)") }
            XCTAssertEqual(count, 3)
            XCTAssertTrue(error.localizedDescription.contains("1.8 MB"))
        }
    }

    // MARK: - 能力门禁

    private func snapshot(_ capabilities: Any?, phase: String = "ready") -> AcpChatSnapshot {
        var raw: [String: Any] = ["chatId": "c", "engineId": "claude", "phase": phase]
        if let capabilities { raw["agentCapabilities"] = capabilities }
        return AcpChatSnapshot(.from(raw))
    }

    func testAttachDisabledWhenImageCapabilityFalse() {
        let off = ChatAttachmentAvailability.evaluate(
            snapshot: snapshot(["promptCapabilities": ["image": false]]), readOnly: false, engineLabel: "Codex")
        XCTAssertFalse(off.isAvailable)
        XCTAssertTrue(off.reason?.contains("Codex 不支持图片") == true)
        // 缺省 = false（ACP 规定）
        XCTAssertFalse(ChatAttachmentAvailability.evaluate(snapshot: snapshot(["promptCapabilities": [:]]), readOnly: false,
                                                           engineLabel: "X").isAvailable)
        XCTAssertEqual(ChatAttachmentAvailability.evaluate(snapshot: snapshot(["promptCapabilities": ["image": true]]),
                                                           readOnly: false, engineLabel: "Claude"), .available)
    }

    func testAttachDisabledBeforeHandshakeReadOnlyOrEnded() {
        XCTAssertFalse(ChatAttachmentAvailability.evaluate(snapshot: snapshot(nil), readOnly: false, engineLabel: "C").isAvailable,
                       "initialize 前不知道能力")
        XCTAssertFalse(ChatAttachmentAvailability.evaluate(snapshot: nil, readOnly: false, engineLabel: "C").isAvailable)
        let on: [String: Any] = ["promptCapabilities": ["image": true]]
        XCTAssertFalse(ChatAttachmentAvailability.evaluate(snapshot: snapshot(on), readOnly: true, engineLabel: "C").isAvailable)
        XCTAssertFalse(ChatAttachmentAvailability.evaluate(snapshot: snapshot(on, phase: "exited"), readOnly: false,
                                                           engineLabel: "C").isAvailable)
    }

    @MainActor
    func testSessionReflectsSnapshotCapability() async {
        let session = AcpChatSession(chatId: "mock-done", service: MockAcpService(), canWrite: true)
        XCTAssertFalse(session.attachmentAvailability(engineLabel: "Codex").isAvailable, "快照未到")
    }

    // MARK: - 对话记录

    func testUserPromptWithImageShowsThumbnailData() {
        var f = EventFactory(), s = AcpChatState()
        let data = Data([1, 2, 3, 4])
        s.apply(f.event("user_prompt", ["promptId": "desk-1", "origin": "desktop", "blocks": [
            ["type": "image", "mimeType": "image/png", "data": data.base64EncodedString()],
            ["type": "text", "text": "这是截图"],
        ]]))
        XCTAssertEqual(s.items.count, 1)
        XCTAssertEqual(s.items[0].kind, .user("这是截图"), "图片不再降级成「[image]」文字")
        XCTAssertEqual(s.items[0].images, [ChatImage(mimeType: "image/png", data: data)])
    }

    func testHistoryOmittedImageBecomesPlaceholder() {
        var f = EventFactory(), s = AcpChatState()
        s.apply(f.event("user_prompt", ["promptId": "p1", "blocks": [
            ["type": "image", "mimeType": "image/jpeg", "historyImageDataOmitted": true, "historyImageDataBytes": 812_345],
        ]]))
        XCTAssertEqual(s.items.count, 1, "只有图片的消息也要上屏")
        XCTAssertEqual(s.items[0].kind, .user(""))
        XCTAssertTrue(s.items[0].images.first?.isOmitted == true)
        XCTAssertEqual(s.items[0].images.first?.omittedBytes, 812_345)
        // 坏 base64 也不崩：当作无字节
        s.apply(f.event("user_prompt", ["promptId": "p2", "blocks": [["type": "image", "data": "%%%"]]]))
        XCTAssertEqual(s.items.last?.images.first?.mimeType, "image/png")
    }

    func testLocalSendWithImagesIsNotDuplicatedByEcho() {
        var f = EventFactory(), s = AcpChatState()
        let image = jpeg(16)
        s.addLocalUser("看图", promptId: "ios-1", images: [image.chatImage])
        s.apply(f.event("user_prompt", ["promptId": "ios-1", "origin": "mobile", "blocks": [
            ["type": "image", "mimeType": "image/jpeg", "data": image.data.base64EncodedString()],
            ["type": "text", "text": "看图"],
        ]]))
        // 适配器再经 user_message_chunk 回显图片 + 文字
        s.apply(f.update(["sessionUpdate": "user_message_chunk",
                          "content": ["type": "image", "mimeType": "image/jpeg", "data": image.data.base64EncodedString()]]))
        s.apply(f.update(["sessionUpdate": "user_message_chunk", "content": ["type": "text", "text": "看图"]]))
        XCTAssertEqual(s.items.count, 1)
        XCTAssertEqual(s.items[0].images.count, 1)
        XCTAssertFalse(s.items[0].promptPending)
    }

    func testReplayedUserImageChunkJoinsBubble() {
        var f = EventFactory(), s = AcpChatState()
        s.apply(f.update(["sessionUpdate": "user_message_chunk", "content": ["type": "text", "text": "旧消息"]]))
        s.apply(f.update(["sessionUpdate": "user_message_chunk",
                          "content": ["type": "image", "mimeType": "image/png", "historyImageDataOmitted": true]]))
        XCTAssertEqual(s.items.count, 1)
        XCTAssertEqual(s.items[0].kind, .user("旧消息"))
        XCTAssertTrue(s.items[0].images.first?.isOmitted == true)
    }

    // MARK: - 长截图短边下限

    func testLongScreenshotKeepsReadableShortEdge() {
        let step = ImageAttachmentEncoder.ladder[0]
        let target = ImageAttachmentEncoder.targetPixels(for: CGSize(width: 1179, height: 10_000), step: step)
        XCTAssertEqual(target.width, 1000, "只按长边 2048 缩会把宽度压到 241px，文字不可读")
        XCTAssertEqual(target.height, (10_000 * 1000 / 1179.0).rounded())
        // 常规照片 / 截图：仍按长边 2048
        XCTAssertEqual(ImageAttachmentEncoder.targetPixels(for: CGSize(width: 4032, height: 3024), step: step),
                       CGSize(width: 2048, height: 1536))
        // 原图短边本就小于下限：不放大
        XCTAssertEqual(ImageAttachmentEncoder.targetPixels(for: CGSize(width: 600, height: 5000), step: step),
                       CGSize(width: 600, height: 5000))
        // 超长：像素面积兜底
        let huge = ImageAttachmentEncoder.targetPixels(for: CGSize(width: 1290, height: 60_000), step: step)
        XCTAssertLessThanOrEqual(huge.width * huge.height, ImageAttachmentEncoder.maxPixelArea * 1.001)
    }

    func testLadderFloorsNeverIncreaseAndStayReadable() {
        let floors = ImageAttachmentEncoder.ladder.map(\.minShortEdge)
        XCTAssertEqual(floors, floors.sorted(by: >), "阶梯越往后越宽松")
        XCTAssertGreaterThanOrEqual(floors.min() ?? 0, 720)
        XCTAssertEqual(ImageAttachmentEncoder.ladder[0].minShortEdge, 1000)
    }

    func testComposerAttachmentKeepsLongScreenshotWidth() throws {
        let long = UIGraphicsImageRenderer(size: CGSize(width: 1179, height: 9000),
                                           format: { let f = UIGraphicsImageRendererFormat(); f.scale = 1; return f }())
            .image { ctx in UIColor.white.setFill(); ctx.fill(CGRect(x: 0, y: 0, width: 1179, height: 9000)) }
        let attachment = try XCTUnwrap(ComposerAttachment.make(image: long))
        let pixels = ImageAttachmentEncoder.pixelSize(attachment.image)
        XCTAssertGreaterThanOrEqual(pixels.width, 999, "进托盘时就不能先被压窄")
    }

    func testLongImageOverBudgetSuggestsSplitting() {
        XCTAssertThrowsError(try ImageAttachmentEncoder.fit([noise(400, 1600, seed: 21)], text: "", maxBodyBytes: 20_000)) { error in
            guard case ImageAttachmentError.longImageOverBudget = error else { return XCTFail("\(error)") }
            XCTAssertTrue(error.localizedDescription.contains("裁成几段"))
        }
    }

    // MARK: - 缩略图稳定 id

    func testContentKeyDistinguishesSameSizeImages() {
        let a = ChatImage(mimeType: "image/png", data: Data([1, 2, 3, 4]))
        let b = ChatImage(mimeType: "image/png", data: Data([4, 3, 2, 1]))
        XCTAssertNotEqual(a.contentKey, b.contentKey, "同样大小的两张图不能共用缩略图任务")
        XCTAssertEqual(a.contentKey, ChatImage(mimeType: "image/jpeg", data: Data([1, 2, 3, 4])).contentKey)
        XCTAssertEqual(ChatImage(mimeType: "image/png", data: nil).contentKey, "")
        var c = a
        c.data = Data([9])
        XCTAssertEqual(c.contentKey, ChatImage.contentKey(of: Data([9])), "改字节后 key 跟着变")
    }

    // MARK: - 发送失败 / 清理口径

    func testPostFailureMarksLocalBubble() {
        var s = AcpChatState()
        s.addLocalUser("看图", promptId: "ios-1", images: [jpeg(8).chatImage])
        XCTAssertTrue(s.items[0].promptPending)
        s.markPromptFailed(promptId: "ios-1", error: "HTTP 413")
        XCTAssertFalse(s.items[0].promptPending)
        XCTAssertEqual(s.items[0].promptError, "HTTP 413")
        // 已确认的不会被误标
        var f = EventFactory()
        s.addLocalUser("ok", promptId: "ios-2")
        s.apply(f.event("user_prompt", ["promptId": "ios-2", "origin": "mobile", "blocks": [["type": "text", "text": "ok"]]]))
        s.markPromptFailed(promptId: "ios-2", error: "late")
        XCTAssertNil(s.items.last?.promptError)
    }

    private struct Tagged: Identifiable { let id: Int }

    func testComposerClearsOnlyWhatWasSent() {
        XCTAssertEqual(ComposerClearing.draft(current: "hi", sent: "hi"), "")
        XCTAssertEqual(ComposerClearing.draft(current: "hi 又改了", sent: "hi"), "hi 又改了", "发送期间的编辑保留")
        let left = ComposerClearing.remaining([Tagged(id: 1), Tagged(id: 2), Tagged(id: 3)], sentIds: [1, 2])
        XCTAssertEqual(left.map(\.id), [3], "发送期间新加的图保留")
    }
}
