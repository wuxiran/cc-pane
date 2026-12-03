import XCTest
@testable import CCPanes

/// 离线同步：选会话、跳过没变的、增量 / 整份判断、压缩、LRU 淘汰、磁盘读写往返、从磁盘建画面。
@MainActor
final class OfflineSyncTests: XCTestCase {
    private var tempDir: URL!

    override func setUp() async throws {
        tempDir = FileManager.default.temporaryDirectory.appending(path: "offline-sync-\(UUID().uuidString)")
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: tempDir)
    }

    private let now = Date(timeIntervalSince1970: 1_800_000_000)
    private func ms(hoursAgo: Double) -> Int64 { Int64((now.timeIntervalSince1970 - hoursAgo * 3600) * 1000) }

    private func card(_ id: String, hoursAgo: Double?, status: String = "idle", chat: Bool = false) -> MirrorCard {
        MirrorCard(sessionId: id, title: id,
                   info: SessionInfo(sessionId: id, status: status, lastOutputAt: hoursAgo.map { ms(hoursAgo: $0) }),
                   chat: chat ? MirrorChat(chatId: id, liveness: .live) : nil)
    }

    private func meta(_ id: String, endSeq: UInt64 = 10, lastOutputAt: Int64? = nil, syncedAt: Date? = nil,
                      viewedAt: Date? = nil, bytes: Int = 0, incrementBytes: Int = 0) -> OfflineSessionMeta {
        OfflineSessionMeta(computerId: "mac", sessionId: id, epoch: "1", endSeq: endSeq, lastOutputAt: lastOutputAt,
                           syncedAt: syncedAt ?? now, viewedAt: viewedAt, incrementBytes: incrementBytes, bytes: bytes)
    }

    private func candidate(_ id: String, lastOutputAt: Int64?) -> OfflineSyncCandidate {
        OfflineSyncCandidate(key: OfflineSessionKey(computerId: "mac", sessionId: id), title: id, lastOutputAt: lastOutputAt)
    }

    // MARK: 选会话

    func testSelectsRecentTerminalSessionsAndHonoursOverrides() {
        let cards: [(computerId: String, card: MirrorCard)] = [
            ("mac", card("old", hoursAgo: 30)),
            ("mac", card("recent", hoursAgo: 1)),
            ("mac", card("newest", hoursAgo: 0.1)),
            ("mac", card("chat", hoursAgo: 0.1, chat: true)),
            ("mac", card("dead", hoursAgo: 0.1, status: "exited")),
            ("mac", card("muted", hoursAgo: 0.2)),
            ("mac", card("pinned", hoursAgo: 72)),
            ("win", card("recent", hoursAgo: 1)), // 重复 id 只留一个
        ]
        let picked = OfflineSyncPolicy.select(cards, overrides: ["muted": .never, "pinned": .keep], now: now)
        XCTAssertEqual(picked.map(\.sessionId), ["newest", "recent", "pinned"])
        XCTAssertEqual(picked.first?.key.computerId, "mac")
    }

    func testAutoScopeIsCappedButKeepIsNot() {
        var cards: [(computerId: String, card: MirrorCard)] = (0..<40).map { ("mac", card("s\($0)", hoursAgo: Double($0) / 10)) }
        cards.append(("mac", card("pinned", hoursAgo: 100)))
        let picked = OfflineSyncPolicy.select(cards, overrides: ["pinned": .keep], now: now)
        XCTAssertEqual(picked.count, OfflineSyncPolicy.maxAutoSessions + 1)
        XCTAssertTrue(picked.contains { $0.sessionId == "pinned" })
    }

    func testIsSelectedWindow() {
        XCTAssertTrue(OfflineSyncPolicy.isSelected(lastOutputAt: ms(hoursAgo: 23.9), override: nil, now: now))
        XCTAssertFalse(OfflineSyncPolicy.isSelected(lastOutputAt: ms(hoursAgo: 24.1), override: nil, now: now))
        XCTAssertFalse(OfflineSyncPolicy.isSelected(lastOutputAt: nil, override: nil, now: now))
        XCTAssertTrue(OfflineSyncPolicy.isSelected(lastOutputAt: nil, override: .keep, now: now))
        XCTAssertFalse(OfflineSyncPolicy.isSelected(lastOutputAt: ms(hoursAgo: 0), override: .never, now: now))
    }

    // MARK: 跳过没变的

    func testSkipsUnchangedLastOutput() {
        let stamp = ms(hoursAgo: 1)
        let stored = meta("a", lastOutputAt: stamp, syncedAt: now.addingTimeInterval(-3600))
        XCTAssertFalse(OfflineSyncPolicy.isDue(candidate("a", lastOutputAt: stamp), meta: stored, now: now))
        XCTAssertFalse(OfflineSyncPolicy.isDue(candidate("a", lastOutputAt: stamp), meta: stored, now: now, forced: true))
        XCTAssertTrue(OfflineSyncPolicy.isDue(candidate("a", lastOutputAt: stamp + 1), meta: stored, now: now))
        XCTAssertTrue(OfflineSyncPolicy.isDue(candidate("a", lastOutputAt: stamp), meta: nil, now: now))
    }

    func testOpenAndLegacyThrottles() {
        let stored = meta("a", lastOutputAt: 1, syncedAt: now.addingTimeInterval(-30))
        let changed = candidate("a", lastOutputAt: 2)
        XCTAssertTrue(OfflineSyncPolicy.isDue(changed, meta: stored, now: now))
        XCTAssertFalse(OfflineSyncPolicy.isDue(changed, meta: stored, now: now, isOpen: true))
        XCTAssertTrue(OfflineSyncPolicy.isDue(changed, meta: stored, now: now, isOpen: true, forced: true))
        XCTAssertFalse(OfflineSyncPolicy.isDue(changed, meta: stored, now: now, legacyServer: true))
        let older = meta("a", lastOutputAt: 1, syncedAt: now.addingTimeInterval(-400))
        XCTAssertTrue(OfflineSyncPolicy.isDue(changed, meta: older, now: now, legacyServer: true))
        // 卡片不带 lastOutputAt：5 分钟一次
        XCTAssertFalse(OfflineSyncPolicy.isDue(candidate("a", lastOutputAt: nil), meta: stored, now: now))
        XCTAssertTrue(OfflineSyncPolicy.isDue(candidate("a", lastOutputAt: nil), meta: older, now: now))
    }

    // MARK: 增量 / 整份 / 压缩

    func testClassifyResponses() {
        let point = TerminalResumePoint(seq: 100, epoch: "7")
        // 新版电脑端：回显 sinceSeq
        XCTAssertEqual(OfflineSyncPolicy.classify(requested: point, sinceSeq: 100, epoch: "7", endSeq: 150), .append)
        XCTAssertEqual(OfflineSyncPolicy.classify(requested: point, sinceSeq: 100, epoch: "7", endSeq: 100), .unchanged)
        // 旧版电脑端：不回显，回整份
        XCTAssertEqual(OfflineSyncPolicy.classify(requested: point, sinceSeq: nil, epoch: "7", endSeq: 150), .replaceBase)
        XCTAssertEqual(OfflineSyncPolicy.classify(requested: point, sinceSeq: nil, epoch: "7", endSeq: 100), .unchanged)
        // epoch 变了（会话 / daemon 重启）
        XCTAssertEqual(OfflineSyncPolicy.classify(requested: point, sinceSeq: nil, epoch: "8", endSeq: 100), .replaceBase)
        // 本来就要整份
        XCTAssertEqual(OfflineSyncPolicy.classify(requested: nil, sinceSeq: nil, epoch: "7", endSeq: 150), .replaceBase)
    }

    func testCompactionDecision() {
        XCTAssertTrue(OfflineSyncPolicy.shouldCompact(nil))
        XCTAssertFalse(OfflineSyncPolicy.shouldCompact(meta("a", incrementBytes: 1024)))
        XCTAssertTrue(OfflineSyncPolicy.shouldCompact(meta("a", incrementBytes: OfflineSyncPolicy.compactThreshold + 1)))
    }

    func testCombineShiftsResizesAndInsertsSeamResize() {
        let base = TerminalReplayPlan.Input(photo: "P", photoGeometry: TerminalGeometry(cols: 80, rows: 24),
                                            delta: "abc", deltaGeometry: TerminalGeometry(cols: 80, rows: 24),
                                            deltaResizes: [TerminalDeltaResize(offset: 1, cols: 100, rows: 30)])
        let chunks = [
            OfflineChunk(from: 3, to: 5, delta: "de", geometry: TerminalGeometry(cols: 100, rows: 30), resizes: []),
            OfflineChunk(from: 5, to: 9, delta: "fghi", geometry: TerminalGeometry(cols: 60, rows: 20),
                         resizes: [TerminalDeltaResize(offset: 2, cols: 70, rows: 20)]),
        ]
        let combined = OfflineSyncPolicy.combine(base, chunks)
        XCTAssertEqual(combined.photo, "P")
        XCTAssertEqual(combined.delta, "abcdefghi")
        XCTAssertEqual(combined.deltaResizes, [
            TerminalDeltaResize(offset: 1, cols: 100, rows: 30),
            TerminalDeltaResize(offset: 5, cols: 60, rows: 20), // 接缝处网格不同
            TerminalDeltaResize(offset: 7, cols: 70, rows: 20),
        ])
        XCTAssertEqual(TerminalReplayPlan.finalGeometry(combined), TerminalGeometry(cols: 70, rows: 20))
    }

    // MARK: LRU

    func testEvictsLeastRecentlyUsedUntilUnderCap() {
        let metas = [
            meta("viewed-recently", syncedAt: now.addingTimeInterval(-9000), viewedAt: now, bytes: 100),
            meta("oldest", syncedAt: now.addingTimeInterval(-8000), bytes: 100),
            meta("middle", syncedAt: now.addingTimeInterval(-5000), bytes: 100),
            meta("open", syncedAt: now.addingTimeInterval(-99999), bytes: 100),
        ]
        XCTAssertEqual(OfflineSyncPolicy.evictions(metas, cap: 400), [])
        let evicted = OfflineSyncPolicy.evictions(metas, extraBytes: 50, cap: 250, protected: ["open"])
        XCTAssertEqual(evicted.map(\.sessionId), ["oldest", "middle"])
    }

    // MARK: 磁盘

    func testDiskRoundTripAppendAndReplace() throws {
        let disk = OfflineSyncDisk(root: tempDir)
        let base = OfflineBase(epoch: "1", endSeq: 10,
                               input: .init(photo: "\u{1b}[1mP\u{1b}[0m", photoGeometry: TerminalGeometry(cols: 40, rows: 10),
                                            delta: "line\r\n", deltaGeometry: TerminalGeometry(cols: 40, rows: 10)))
        var stored = try disk.writeBase(base, meta: meta("s1", endSeq: 10))
        XCTAssertGreaterThan(stored.bytes, 0)
        stored = try disk.append(OfflineChunk(from: 10, to: 20, delta: "more\r\n", geometry: nil, resizes: []), meta: stored)
        stored = try disk.append(OfflineChunk(from: 20, to: 25, delta: "x\n", geometry: nil, resizes: []), meta: stored)
        XCTAssertGreaterThan(stored.incrementBytes, 0)

        var record = try XCTUnwrap(disk.load(stored.key))
        XCTAssertEqual(record.base, base)
        XCTAssertEqual(record.chunks.map(\.to), [20, 25])
        XCTAssertEqual(record.resumePoint, TerminalResumePoint(seq: 25, epoch: "1"))
        XCTAssertEqual(disk.allMetas().map(\.sessionId), ["s1"])

        // 断链的增量（from 接不上）与写坏的尾行被忽略
        stored = try disk.append(OfflineChunk(from: 99, to: 120, delta: "gap", geometry: nil, resizes: []), meta: stored)
        let url = disk.dir(stored.key).appending(path: "chunks.jsonl")
        let handle = try FileHandle(forWritingTo: url)
        try handle.seekToEnd()
        try handle.write(contentsOf: Data("{\"from\":12".utf8))
        try handle.close()
        record = try XCTUnwrap(disk.load(stored.key))
        XCTAssertEqual(record.chunks.map(\.to), [20, 25])

        // 换基准：旧增量清掉
        let fresh = OfflineBase(epoch: "2", endSeq: 5, input: .init(delta: "new"))
        stored = try disk.writeBase(fresh, meta: stored)
        record = try XCTUnwrap(disk.load(stored.key))
        XCTAssertEqual(record.base.epoch, "2")
        XCTAssertTrue(record.chunks.isEmpty)
        XCTAssertEqual(stored.incrementBytes, 0)

        disk.remove(stored.key)
        XCTAssertNil(disk.load(stored.key))
        XCTAssertTrue(disk.allMetas().isEmpty)
    }

    func testMirrorSnapshotRoundTripDropsChatsAndRestoresCards() throws {
        let disk = OfflineSyncDisk(root: tempDir)
        var state = MirrorState()
        state.groups = [
            MirrorGroup(kind: .layout, title: "主布局", cards: [card("t1", hoursAgo: 1), card("c1", hoursAgo: 1, chat: true)],
                        layoutId: "L1", isCurrentLayout: true),
            MirrorGroup(kind: .orphan, title: "未归入布局", cards: [card("t2", hoursAgo: 2)]),
            MirrorGroup(kind: .layout, title: "只有对话", cards: [card("c2", hoursAgo: 1, chat: true)], layoutId: "L2"),
        ]
        let snapshot = OfflineMirrorSnapshot(state: state, savedAt: now)
        try disk.saveMirror(snapshot, computerId: "mac/1")
        let loaded = try XCTUnwrap(disk.loadMirror("mac/1"))
        XCTAssertEqual(loaded, snapshot)
        let groups = loaded.mirrorGroups
        XCTAssertEqual(groups.map(\.title), ["主布局", "未归入布局"])
        XCTAssertEqual(groups[0].cards.map(\.sessionId), ["t1"])
        XCTAssertEqual(groups[0].cards[0].info.lastOutputAt, ms(hoursAgo: 1))
        XCTAssertEqual(groups[1].kind, .orphan)
        XCTAssertTrue(groups[0].isCurrentLayout)
    }

    /// 磁盘记录（基准 + 增量）拼成的回放输入建出的画面，与把同样的输出一口气喂给终端一致。
    func testHydratedBufferMatchesStoredOutput() async throws {
        let disk = OfflineSyncDisk(root: tempDir)
        let g = TerminalGeometry(cols: 40, rows: 10)
        let stored = try disk.writeBase(OfflineBase(epoch: "1", endSeq: 12, input: .init(delta: "first\r\nsecond\r\n", deltaGeometry: g)),
                                        meta: meta("h1", endSeq: 12))
        try disk.append(OfflineChunk(from: 12, to: 20, delta: "third\r\n", geometry: g, resizes: []), meta: stored)
        let record = try XCTUnwrap(disk.load(stored.key))
        let buffer = ReflowBuffer()
        await buffer.preload(record.replayInput(), at: record.resumePoint)
        XCTAssertEqual(buffer.lines.map(\.text.string), ["first", "second", "third"])
        XCTAssertEqual(buffer.resumePoint, TerminalResumePoint(seq: 20, epoch: "1"))
    }

    // MARK: 引擎状态

    func testOverrideNeverDropsStoredCopyAndCapEvicts() async throws {
        let suite = "offline-sync-tests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let disk = OfflineSyncDisk(root: tempDir)
        let big = String(repeating: "y", count: 700_000)
        for (i, id) in ["a", "b", "c"].enumerated() {
            try disk.writeBase(OfflineBase(epoch: "1", endSeq: 1, input: .init(delta: big)),
                               meta: meta(id, syncedAt: now.addingTimeInterval(Double(i) * 10)))
        }
        let sync = OfflineSync(disk: disk, defaults: defaults)
        XCTAssertTrue(sync.enabled)
        XCTAssertEqual(Set(sync.metas.keys), ["a", "b", "c"])

        sync.setOverride("b", .never)
        XCTAssertEqual(sync.override("b"), .never)
        XCTAssertFalse(sync.hasRecord("b"))
        sync.setOverride("b", .never) // 再点一次 = 回到自动
        XCTAssertNil(sync.override("b"))

        // 上限 1MB：两份 ~700KB 放不下，最久没用的 a 先走
        sync.capMB = 1
        await sync.enforceCap()
        XCTAssertEqual(Set(sync.metas.keys), ["c"])
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(disk.allMetas().map(\.sessionId), ["c"])

        await sync.clearAll()
        XCTAssertEqual(sync.usedBytes, 0)
        XCTAssertTrue(disk.allMetas().isEmpty)
    }
}
