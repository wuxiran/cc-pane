import XCTest
@testable import CCPanes

/// 缓存续接 / 先尾后全 / 预加载。
@MainActor
final class ReflowCacheTests: XCTestCase {
    private func plan(_ text: String, cols: Int = 40) -> TerminalReplayPlan.Input {
        TerminalReplayPlan.Input(delta: text, deltaGeometry: TerminalGeometry(cols: cols, rows: 10))
    }

    func testRebaseKeepsShowingOldScreenAndReplaysWritesThatArriveMeanwhile() async {
        let b = ReflowBuffer()
        b.reset(geometry: TerminalGeometry(cols: 40, rows: 10))
        b.write("tail-only\r\n")
        b.rebuildNow()
        let done = expectation(description: "rebased")
        b.onRebasingChanged = { busy in if !busy { done.fulfill() } }
        b.rebase(plan("old-1\r\nold-2\r\ntail-only\r\n"), then: "after-snapshot\r\n")
        XCTAssertTrue(b.isRebasing)
        // 重建期间照常显示旧画面、照常接收实时输出
        b.write("live\r\n")
        b.rebuildNow()
        XCTAssertEqual(b.lines.map(\.text.string), ["tail-only", "live"])
        await fulfillment(of: [done], timeout: 5)
        XCTAssertEqual(b.lines.map(\.text.string), ["old-1", "old-2", "tail-only", "after-snapshot", "live"])
        XCTAssertFalse(b.isRebasing)
    }

    func testResetCancelsPendingRebase() async throws {
        let b = ReflowBuffer()
        b.rebase(plan(String(repeating: "x\r\n", count: 2000)), then: "")
        b.reset(geometry: TerminalGeometry(cols: 40, rows: 10))
        b.write("fresh")
        try await Task.sleep(for: .milliseconds(500))
        b.rebuildNow()
        XCTAssertEqual(b.lines.map(\.text.string), ["fresh"])
    }

    func testPreloadRecordsResumePoint() async {
        let b = ReflowBuffer()
        await b.preload(plan("hello\r\n"), at: TerminalResumePoint(seq: 42, epoch: "7"))
        XCTAssertEqual(b.resumePoint, TerminalResumePoint(seq: 42, epoch: "7"))
        XCTAssertEqual(b.lines.map(\.text.string), ["hello"])
    }

    /// 离线同步换基准时在后台重建一个已缓存、已有同步位置的画面，用户恰好此时点开：
    /// 重建期间不能报旧位置（会按旧位置要增量），更不能把按旧位置来的增量重放到新画面上。
    func testPreloadInFlightHidesResumePointAndLiveWritesAbandonIt() async {
        let b = ReflowBuffer()
        let old = TerminalResumePoint(seq: 10, epoch: "7")
        await b.preload(plan("frame-1\r\n"), at: old)
        XCTAssertEqual(b.resumePoint, old)

        // 后台换基准：新快照已含 frame-2（位置 20）
        let rebased = Task { await b.preload(plan("frame-1\r\nframe-2\r\n"),
                                             at: TerminalResumePoint(seq: 20, epoch: "7")) }
        while !b.isRebasing { await Task.yield() }
        XCTAssertTrue(b.isRebasing)
        XCTAssertNil(b.resumePoint, "重建中的画面位置不可信，打开时应走完整快照")

        // 会话已经按旧位置拿到增量并写入（旧版本会在重建完成后把它重放到新画面上：frame-2 出现两次）
        b.write("frame-2\r\n")
        b.noteSynced(TerminalResumePoint(seq: 20, epoch: "7"))
        await rebased.value
        b.rebuildNow()
        XCTAssertEqual(b.lines.map(\.text.string), ["frame-1", "frame-2"])
        XCTAssertEqual(b.resumePoint, TerminalResumePoint(seq: 20, epoch: "7"))
        XCTAssertFalse(b.isRebasing)
    }

    /// 预加载被会话自己的快照重建接管：迟到的预加载完成不能把同步位置改回预加载的旧位置。
    func testSupersededPreloadDoesNotOverwriteResumePoint() async {
        let b = ReflowBuffer()
        let preloaded = Task { await b.preload(plan("preloaded\r\n"),
                                               at: TerminalResumePoint(seq: 5, epoch: "7")) }
        while !b.isRebasing { await Task.yield() }
        let done = expectation(description: "session rebase")
        b.onRebasingChanged = { busy in if !busy { done.fulfill() } }
        b.rebase(plan("snapshot\r\n"), then: "")
        b.noteSynced(TerminalResumePoint(seq: 50, epoch: "7"))
        await preloaded.value
        await fulfillment(of: [done], timeout: 5)
        XCTAssertEqual(b.resumePoint, TerminalResumePoint(seq: 50, epoch: "7"))
        XCTAssertEqual(b.lines.map(\.text.string), ["snapshot"])
    }

    func testCacheKeepsMostRecentlyUsed() {
        let cache = ReflowCache.shared
        let first = cache.buffer(for: "lru-0")
        for i in 1...ReflowCache.capacity { _ = cache.buffer(for: "lru-\(i)") }
        XCTAssertNil(cache.cached("lru-0"), "最久没用的被淘汰")
        XCTAssertFalse(cache.buffer(for: "lru-0") === first)
        XCTAssertNotNil(cache.cached("lru-\(ReflowCache.capacity)"))
    }

    func testEarlierHistoryOnlyWhenTailFilledTheBudget() {
        var restored = TerminalSession.Restored(plan: plan(String(repeating: "a", count: 950)), endSeq: 1)
        XCTAssertTrue(restored.mayHaveEarlierHistory(budget: 1000))
        restored.plan.delta = "short"
        XCTAssertFalse(restored.mayHaveEarlierHistory(budget: 1000))
        restored.plan = TerminalReplayPlan.Input(photo: "photo", delta: String(repeating: "a", count: 950))
        XCTAssertFalse(restored.mayHaveEarlierHistory(budget: 1000), "有照片 = 已经是完整快照")
        restored.plan = plan(String(repeating: "a", count: 950))
        restored.isIncrement = true
        XCTAssertFalse(restored.mayHaveEarlierHistory(budget: 1000))
    }

    func testPreloadCandidatesNewestFirstSkippingChatsAndExited() {
        func card(_ id: String, at: Int64, status: String = "idle") -> MirrorCard {
            MirrorCard(sessionId: id, title: id, info: SessionInfo(sessionId: id, status: status, lastOutputAt: at))
        }
        let cards = [card("old", at: 1), card("new", at: 9), card("dead", at: 99, status: "exited"),
                     card("mid", at: 5), card("new", at: 9)]
        XCTAssertEqual(TerminalPreloader.candidates(cards, limit: 2).map(\.sessionId), ["new", "mid"])
    }

    func testExpandedScrollbackKeepsMoreThanDefaultHistory() async {
        let text = (0..<5000).map { "line \($0)" }.joined(separator: "\r\n") + "\r\n"
        let small = ReflowBuffer()
        await small.preload(plan(text), at: nil)
        XCTAssertLessThanOrEqual(small.lines.count, ReflowBuffer.scrollback + 10)
        let big = ReflowBuffer()
        big.scrollbackLimit = ReflowBuffer.expandedScrollback
        await big.preload(plan(text), at: nil)
        XCTAssertEqual(big.lines.first?.text.string, "line 0")
        XCTAssertEqual(big.lines.last?.text.string, "line 4999")
    }
}
