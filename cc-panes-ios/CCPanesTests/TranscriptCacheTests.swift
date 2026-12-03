import XCTest
@testable import CCPanes

/// 对话记录本地缓存的合并规则 + 行内文件路径识别（下载用）。
@MainActor
final class TranscriptCacheTests: XCTestCase {
    private func m(_ id: String, _ text: String = "") -> TranscriptMessage {
        TranscriptMessage(id: id, role: "assistant", text: text.isEmpty ? id : text, toolName: nil, timestampMs: nil)
    }

    func testMergeLatestAppendsOnlyNewMessages() {
        var cache = TranscriptCache(messages: [m("a"), m("b"), m("c")], before: "a", hasEarlier: true)
        XCTAssertTrue(cache.mergeLatest([m("b"), m("c"), m("d"), m("e")], pageHasEarlier: true, pageBefore: "b"))
        XCTAssertEqual(cache.messages.map(\.id), ["a", "b", "c", "d", "e"])
        XCTAssertEqual(cache.before, "a", "往前翻的游标保持缓存里最早一条")
        XCTAssertFalse(cache.mergeLatest([m("d"), m("e")], pageHasEarlier: true, pageBefore: "d"), "没新消息不算变化")
    }

    func testMergeLatestUpdatesRewrittenMessagesAndResetsOnGap() {
        var cache = TranscriptCache(messages: [m("a"), m("b", "写到一半")], before: nil, hasEarlier: false)
        XCTAssertTrue(cache.mergeLatest([m("b", "写完了")], pageHasEarlier: true, pageBefore: "b"))
        XCTAssertEqual(cache.messages.last?.text, "写完了")
        // 离开太久，最新一页与缓存没有重叠：以最新一页重来
        XCTAssertTrue(cache.mergeLatest([m("x"), m("y")], pageHasEarlier: true, pageBefore: "x"))
        XCTAssertEqual(cache.messages.map(\.id), ["x", "y"])
        XCTAssertEqual(cache.before, "x")
    }

    func testPrependSkipsDuplicates() {
        var cache = TranscriptCache(messages: [m("c"), m("d")], before: "c", hasEarlier: true)
        let older = cache.prependEarlier([m("a"), m("b"), m("c")], hasEarlier: false, before: nil)
        XCTAssertEqual(older.map(\.id), ["a", "b"])
        XCTAssertEqual(cache.messages.map(\.id), ["a", "b", "c", "d"])
        XCTAssertFalse(cache.hasEarlier)
    }

    func testStoreRoundTripsThroughDisk() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "tr-\(UUID().uuidString)")
        let first = TranscriptStore(directory: dir)
        let cache = TranscriptCache(messages: [m("a"), m("b")], before: "a", hasEarlier: true)
        first.save("claude-x", cache)
        let deadline = Date().addingTimeInterval(3)
        var loaded: TranscriptCache?
        while loaded == nil, Date() < deadline {
            loaded = TranscriptStore(directory: dir).load("claude-x")
            if loaded == nil { RunLoop.current.run(until: Date().addingTimeInterval(0.05)) }
        }
        XCTAssertEqual(loaded, cache, "换一个实例（相当于 App 重启）也读得回来")
    }

    func testDetectsFilePaths() {
        let cwd = "/Users/me/proj"
        XCTAssertEqual(FilePathDetector.paths(in: "已生成 /Users/me/proj/out/report.pdf。", cwd: cwd),
                       ["/Users/me/proj/out/report.pdf"])
        XCTAssertEqual(FilePathDetector.paths(in: "写到了 docs/设计说明.md 和 ./build/app.zip", cwd: cwd),
                       ["/Users/me/proj/docs/设计说明.md", "/Users/me/proj/build/app.zip"])
        XCTAssertEqual(FilePathDetector.paths(in: "见 ~/Downloads/a.png", cwd: cwd), ["/Users/me/Downloads/a.png"])
        XCTAssertEqual(FilePathDetector.paths(in: "打开 https://example.com/x/a.js 看看", cwd: cwd), [])
        XCTAssertEqual(FilePathDetector.paths(in: "目录 /Users/me/proj/src/ 下面", cwd: cwd), [], "目录不能下载")
        XCTAssertEqual(FilePathDetector.paths(in: "相对路径 src/a.ts 但不知道目录", cwd: nil), [])
    }
}
