import XCTest
@testable import CCPanes

/// 手机本地会话标记：做完未读的状态转移、已读、稍后提醒到点、归档收起、置顶排序、剪枝、持久化。
final class SessionMarksTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    private func card(_ id: String, _ status: String) -> MirrorCard {
        MirrorCard(sessionId: id, title: id, info: SessionInfo(sessionId: id, status: status))
    }

    private func chatCard(_ id: String, _ status: String) -> MirrorCard {
        var c = card(id, status)
        c.chat = MirrorChat(chatId: id, liveness: .live, status: "generating")
        return c
    }

    private func key(_ id: String, _ computer: String = "c") -> String {
        SessionMarkBook.key(computerId: computer, sessionId: id)
    }

    // MARK: 做完未读

    func testRunningToIdleOrWaitingOrExitedMarksUnread() {
        var book = SessionMarkBook()
        book.observe(computerId: "c", cards: [card("a", "active"), card("b", "thinking"), card("x", "toolRunning")],
                     viewing: [], now: t0)
        XCTAssertFalse(book.isUnread(key("a")))
        book.observe(computerId: "c", cards: [card("a", "idle"), card("b", "waitingInput"), card("x", "exited")],
                     viewing: [], now: t0 + 5)
        XCTAssertTrue(book.isUnread(key("a")))
        XCTAssertTrue(book.isUnread(key("b")))
        XCTAssertTrue(book.isUnread(key("x")))
    }

    func testFirstObservationAndIdleStaysReadDoNotMarkUnread() {
        var book = SessionMarkBook()
        // 第一次见到就已空闲：不知道之前在不在跑，不算未读（启动时不会把 55 个会话全标未读）
        book.observe(computerId: "c", cards: [card("a", "idle"), card("b", "waitingInput")], viewing: [], now: t0)
        book.observe(computerId: "c", cards: [card("a", "idle"), card("b", "waitingInput")], viewing: [], now: t0 + 5)
        XCTAssertFalse(book.isUnread(key("a")))
        XCTAssertFalse(book.isUnread(key("b")))
        // idle → running 不是「做完」
        book.observe(computerId: "c", cards: [card("a", "active")], viewing: [], now: t0 + 10)
        XCTAssertFalse(book.isUnread(key("a")))
    }

    func testFinishingWhileViewingStaysRead() {
        var book = SessionMarkBook()
        book.observe(computerId: "c", cards: [card("a", "active")], viewing: [], now: t0)
        book.observe(computerId: "c", cards: [card("a", "idle")], viewing: ["a"], now: t0 + 5)
        XCTAssertFalse(book.isUnread(key("a")))
    }

    func testOpeningMarksReadOnEveryComputerWithThatSession() {
        var book = SessionMarkBook()
        book.setUnread(key("a"), true, now: t0)
        book.setUnread(key("a", "other"), true, now: t0)
        book.setUnread(key("b"), true, now: t0)
        book.markRead(sessionId: "a")
        XCTAssertFalse(book.isUnread(key("a")))
        XCTAssertFalse(book.isUnread(key("a", "other")))
        XCTAssertTrue(book.isUnread(key("b")))
    }

    func testViewingClearsExistingUnreadOnObserve() {
        var book = SessionMarkBook()
        book.setUnread(key("a"), true, now: t0)
        book.observe(computerId: "c", cards: [card("a", "idle")], viewing: ["a"], now: t0 + 1)
        XCTAssertFalse(book.isUnread(key("a")))
    }

    private func chat(_ id: String, _ status: String, pending: Int = 0) -> AcpChatSummary {
        AcpChatSummary(chatId: id, engineId: "claude", status: status, pendingPermissions: pending)
    }

    @MainActor
    func testFinishedAgentChatIsUnreadUntilOpened() {
        let defaults = UserDefaults(suiteName: "marks-chat-\(UUID().uuidString)")!
        let marks = SessionMarks(defaults: defaults)
        // 有桌面标签的和手机上新建的都算；Bot 归通讯录
        let cards = [chatCard("tab", "active")]
        let ids = ["tab", "phone", "bot-1"]
        marks.observe(computerId: "c", cards: cards, chats: ids.map { chat($0, "generating") }, now: t0)
        XCTAssertFalse(marks.isUnread("c", "tab"))
        let done = ids.map { chat($0, "ready") }
        marks.observe(computerId: "c", cards: cards, chats: done, now: t0 + 5)
        XCTAssertTrue(marks.isUnread("c", "tab"))
        XCTAssertTrue(marks.isUnread("c", "phone"))
        XCTAssertFalse(marks.isUnread("c", "bot-1"))
        XCTAssertEqual(marks.book.unreadChats(computerId: "c", chats: done, now: t0 + 5), 2)
        marks.beginViewing("phone")
        XCTAssertFalse(marks.isUnread("c", "phone"), "打开就算看过")
        // 看着的时候做完不算未读
        marks.observe(computerId: "c", cards: cards, chats: [chat("phone", "generating")], now: t0 + 10)
        marks.observe(computerId: "c", cards: cards, chats: [chat("phone", "ready")], now: t0 + 15)
        XCTAssertFalse(marks.isUnread("c", "phone"))
    }

    /// 对话活列表没拉到时，桌面标签卡不判断（卡上的状态不可靠），标记留着。
    func testAgentChatCardWithoutLiveListIsNotJudged() {
        var book = SessionMarkBook()
        book.observe(computerId: "c", cards: [chatCard("chat", "active")], viewing: [], now: t0)
        book.observe(computerId: "c", cards: [chatCard("chat", "idle")], viewing: [], now: t0 + 5)
        XCTAssertFalse(book.isUnread(key("chat")))
    }

    func testManualMarkUnreadAndRead() {
        var book = SessionMarkBook()
        book.setUnread(key("a"), true, now: t0)
        XCTAssertTrue(book.isUnread(key("a")))
        book.setUnread(key("a"), false, now: t0)
        XCTAssertFalse(book.isUnread(key("a")))
        // 标已读不为没见过的会话建空条目
        book.setUnread(key("ghost"), false, now: t0)
        XCTAssertNil(book.mark(key("ghost")))
    }

    // MARK: 稍后提醒

    func testSnoozeHidesUntilExpiryThenReappearsUnread() {
        var book = SessionMarkBook()
        let cards = [card("a", "idle"), card("b", "idle")]
        book.observe(computerId: "c", cards: cards, viewing: [], now: t0)
        book.snooze(key("a"), until: t0 + 3600, now: t0)
        XCTAssertEqual(book.arrange(cards, computerId: "c", now: t0 + 10).map(\.sessionId), ["b"])
        XCTAssertEqual(book.hidden(in: [group(cards)], now: t0 + 10).snoozed.map(\.card.sessionId), ["a"])

        book.observe(computerId: "c", cards: cards, viewing: [], now: t0 + 3601)
        XCTAssertNil(book.mark(key("a"))?.snoozedUntil)
        XCTAssertTrue(book.isUnread(key("a")), "到点重新出现并标未看")
        XCTAssertEqual(book.arrange(cards, computerId: "c", now: t0 + 3601).map(\.sessionId), ["a", "b"])
    }

    func testSnoozeOptions() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Shanghai")!
        let now = calendar.date(from: DateComponents(year: 2026, month: 12, day: 1, hour: 23, minute: 30))!
        XCTAssertEqual(SnoozeOption.oneHour.date(from: now, calendar: calendar), now + 3600)
        XCTAssertEqual(SnoozeOption.threeHours.date(from: now, calendar: calendar), now + 3 * 3600)
        let morning = SnoozeOption.tomorrowMorning.date(from: now, calendar: calendar)
        XCTAssertEqual(calendar.dateComponents([.month, .day, .hour, .minute], from: morning),
                       DateComponents(month: 12, day: 2, hour: 9, minute: 0))
    }

    // MARK: 归档 / 置顶

    private func group(_ cards: [MirrorCard], computer: String = "c") -> MirrorGroup {
        MirrorGroup(kind: .layout, title: "L", cards: cards, layoutId: "l", computerId: computer)
    }

    func testArchiveHidesWithoutTouchingTheSessionAndCanBeUndone() {
        var book = SessionMarkBook()
        let cards = [card("a", "active"), card("b", "idle")]
        book.observe(computerId: "c", cards: cards, viewing: [], now: t0)
        book.setArchived(key("a"), true, now: t0)
        XCTAssertEqual(book.arrange(group(cards), now: t0).cards.map(\.sessionId), ["b"])
        XCTAssertEqual(book.hidden(in: [group(cards)], now: t0).archived.map(\.card.sessionId), ["a"])
        // 归档的会话还在跑：照样跟踪相位
        book.observe(computerId: "c", cards: [card("a", "idle"), card("b", "idle")], viewing: [], now: t0 + 5)
        XCTAssertTrue(book.isUnread(key("a")))
        XCTAssertEqual(book.unread(in: [group(cards)], now: t0 + 5).count, 0, "收起的不进未读列表")
        book.setArchived(key("a"), false, now: t0)
        XCTAssertEqual(book.arrange(group(cards), now: t0).cards.map(\.sessionId), ["a", "b"])
    }

    func testArchivingClearsSnooze() {
        var book = SessionMarkBook()
        book.snooze(key("a"), until: t0 + 60, now: t0)
        book.setArchived(key("a"), true, now: t0)
        XCTAssertNil(book.mark(key("a"))?.snoozedUntil)
        XCTAssertEqual(book.hidden(in: [group([card("a", "idle")])], now: t0).snoozed.count, 0)
    }

    func testPinnedFloatsToTopKeepingOrder() {
        var book = SessionMarkBook()
        let cards = ["a", "b", "c", "d"].map { card($0, "idle") }
        book.setPinned(key("c"), true, now: t0)
        book.setPinned(key("d"), true, now: t0)
        XCTAssertEqual(book.arrange(cards, computerId: "c", now: t0).map(\.sessionId), ["c", "d", "a", "b"])
        // 别的电脑上的同名会话不受影响
        XCTAssertEqual(book.arrange(cards, computerId: "other", now: t0).map(\.sessionId), ["a", "b", "c", "d"])
    }

    // MARK: 计数

    func testBadgeCountsWaitingOrUnreadOnceAndSkipsHidden() {
        var book = SessionMarkBook()
        let cards = [card("w", "waitingInput"), card("u", "idle"), card("wu", "waitingInput"),
                     card("hidden", "waitingInput"), card("r", "active"), chatCard("chat", "waitingInput")]
        book.setUnread(key("u"), true, now: t0)
        book.setUnread(key("wu"), true, now: t0)
        book.setArchived(key("hidden"), true, now: t0)
        XCTAssertEqual(book.badgeCount(computerId: "c", cards: cards, now: t0), 3)
        XCTAssertEqual(book.unread(in: [group(cards)], now: t0).map(\.card.sessionId), ["u", "wu"])
    }

    // MARK: 剪枝

    func testPruneDropsSessionsGoneLongerThanGraceOnSameComputerOnly() {
        var book = SessionMarkBook()
        book.observe(computerId: "c", cards: [card("a", "idle"), card("b", "idle")], viewing: [], now: t0)
        book.observe(computerId: "o", cards: [card("z", "idle")], viewing: [], now: t0)
        book.setPinned(key("b"), true, now: t0)
        // 一次拉取里 b 不见了（比如会话列表拉失败）：宽限期内保留置顶
        book.observe(computerId: "c", cards: [card("a", "idle")], viewing: [], now: t0 + 60)
        XCTAssertTrue(book.isPinned(key("b")))
        // 超过宽限期还不见：删掉；a 一直在、另一台电脑的 z 不受影响
        book.observe(computerId: "c", cards: [card("a", "idle")],
                     viewing: [], now: t0 + SessionMarkBook.pruneGrace + 120)
        XCTAssertNil(book.mark(key("b")))
        XCTAssertNotNil(book.mark(key("a")))
        XCTAssertNotNil(book.mark(key("z", "o")))
    }

    // MARK: 存储

    @MainActor
    func testStorePersistsAndViewingMarksRead() {
        let defaults = UserDefaults(suiteName: "marks-\(UUID().uuidString)")!
        let store = SessionMarks(defaults: defaults)
        store.observe(computerId: "c", cards: [card("a", "active")])
        store.observe(computerId: "c", cards: [card("a", "idle")])
        XCTAssertTrue(store.isUnread("c", "a"))
        store.setPinned("c", "a", true)

        let reloaded = SessionMarks(defaults: defaults)
        XCTAssertTrue(reloaded.isUnread("c", "a"))
        XCTAssertTrue(reloaded.isPinned("c", "a"))

        reloaded.beginViewing("a")
        XCTAssertFalse(reloaded.isUnread("c", "a"))
        reloaded.observe(computerId: "c", cards: [card("a", "active")])
        reloaded.observe(computerId: "c", cards: [card("a", "idle")])
        XCTAssertFalse(reloaded.isUnread("c", "a"), "在看的会话做完不算未读")
        reloaded.endViewing("a")
        reloaded.observe(computerId: "c", cards: [card("a", "active")])
        reloaded.observe(computerId: "c", cards: [card("a", "idle")])
        XCTAssertTrue(reloaded.isUnread("c", "a"))
    }
}
