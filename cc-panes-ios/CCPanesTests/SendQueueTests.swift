import XCTest
@testable import CCPanes

/// 终端页发送队列：忙时排队、空闲逐条补发、菜单前暂停、编辑 / 删除 / 立即发送、断网暂存；屏幕忙闲识别。
final class SendQueueTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_000_000)
    private let idle = CLIActivity(screen: .idle)
    private let busy = CLIActivity(screen: .busy)

    private func at(_ seconds: TimeInterval) -> Date { t0.addingTimeInterval(seconds) }

    // MARK: 排队

    func testBusySessionQueuesInsteadOfSending() {
        var queue = SendQueue()
        XCTAssertFalse(queue.shouldQueue(idle))
        XCTAssertTrue(queue.shouldQueue(busy))
        XCTAssertTrue(queue.enqueue(QueuedMessage(text: "第一条")))
        // 前面还有排着的：即使空闲了也排在后面，保持顺序
        XCTAssertTrue(queue.shouldQueue(idle))
        XCTAssertFalse(queue.enqueue(QueuedMessage(text: "   ")), "空消息不排")
        XCTAssertEqual(queue.count, 1)
    }

    func testStatusBusyCountsOnlyWhenScreenIsUnknown() {
        XCTAssertTrue(CLIActivity(screen: .unknown, status: "thinking").isBusy)
        XCTAssertTrue(CLIActivity(screen: .unknown, status: "toolRunning").isBusy)
        XCTAssertFalse(CLIActivity(screen: .unknown, status: "idle").isBusy)
        XCTAssertFalse(CLIActivity(screen: .unknown, status: "waitingInput").isBusy)
        XCTAssertFalse(CLIActivity(screen: .unknown, status: "error").isBusy)
        XCTAssertFalse(CLIActivity(screen: .unknown, status: nil).isBusy)
        // 屏幕上提示符回来了：比几秒前的状态更可信
        XCTAssertFalse(CLIActivity(screen: .idle, status: "thinking").isBusy)
        XCTAssertTrue(CLIActivity(screen: .busy, status: "idle").isBusy)
    }

    // MARK: 自动发送

    func testIdleFlushesOneAtATimeAfterBusyThenIdle() {
        var queue = SendQueue()
        queue.enqueue(QueuedMessage(text: "A"))
        queue.enqueue(QueuedMessage(text: "B"))
        XCTAssertNil(queue.tick(busy, now: at(0)))
        XCTAssertNil(queue.tick(idle, now: at(0.5)), "刚闲下来先稳一会")
        XCTAssertEqual(queue.hold(idle, now: at(0.5)), .settling)
        XCTAssertEqual(queue.tick(idle, now: at(2))?.text, "A")
        XCTAssertEqual(queue.count, 1)
        // 发完：还没变忙前不发下一条
        XCTAssertNil(queue.tick(idle, now: at(3)))
        XCTAssertEqual(queue.hold(idle, now: at(3)), .inFlight)
        XCTAssertNil(queue.tick(busy, now: at(4)))
        XCTAssertEqual(queue.stage, .awaitingIdle)
        XCTAssertNil(queue.tick(busy, now: at(20)))
        XCTAssertNil(queue.tick(idle, now: at(21)), "闲下来还要稳一会")
        XCTAssertEqual(queue.tick(idle, now: at(22.5))?.text, "B")
        XCTAssertTrue(queue.isEmpty)
    }

    func testSentMessageThatNeverTurnsBusyReleasesAfterGrace() {
        var queue = SendQueue()
        queue.enqueue(QueuedMessage(text: "/clear"))
        queue.enqueue(QueuedMessage(text: "next"))
        _ = queue.tick(idle, now: at(0))
        XCTAssertEqual(queue.tick(idle, now: at(1.5))?.text, "/clear")
        XCTAssertNil(queue.tick(idle, now: at(5)))
        XCTAssertNil(queue.tick(idle, now: at(1.5 + SendQueue.busyGrace - 0.1)))
        // 一直空闲（早已稳过 settle）：宽限期一过就发下一条
        XCTAssertEqual(queue.tick(idle, now: at(1.5 + SendQueue.busyGrace + 0.1))?.text, "next")
    }

    func testNeverFlushesIntoMenu() {
        var queue = SendQueue()
        queue.enqueue(QueuedMessage(text: "A"))
        var menu = idle
        menu.menuOpen = true
        for second in 0..<30 { XCTAssertNil(queue.tick(menu, now: at(Double(second)))) }
        XCTAssertEqual(queue.hold(menu, now: at(30)), .menu)
        XCTAssertEqual(SendQueueStripCaption.caption(.menu, 1), "等你先选完菜单 · 1 条待发送")
        // 菜单选完：重新稳一会再发
        XCTAssertNil(queue.tick(idle, now: at(31)))
        XCTAssertEqual(queue.tick(idle, now: at(32.5))?.text, "A")
    }

    // MARK: 编辑 / 删除 / 立即发送

    func testEditDeleteAndSendNow() {
        var queue = SendQueue()
        let a = QueuedMessage(text: "A", paths: ["/tmp/a.png"])
        let b = QueuedMessage(text: "B")
        let c = QueuedMessage(text: "C")
        [a, b, c].forEach { queue.enqueue($0) }

        XCTAssertEqual(queue.takeForEdit(a.id), a)
        XCTAssertEqual(queue.items.map(\.text), ["B", "C"])
        XCTAssertNil(queue.takeForEdit(a.id))

        queue.delete(c.id)
        XCTAssertEqual(queue.items.map(\.text), ["B"])

        queue.enqueue(c)
        XCTAssertEqual(queue.takeForSendNow(c.id, at: at(0))?.text, "C")
        // 插话发出后，同样等它跑完才自动发后面的
        XCTAssertEqual(queue.stage, .awaitingBusy(since: at(0)))
        XCTAssertEqual(queue.hold(idle, now: at(1)), .inFlight)
        XCTAssertEqual(queue.items.map(\.text), ["B"])
    }

    func testSummaryShowsAttachments() {
        XCTAssertEqual(QueuedMessage(text: "看图", paths: ["/x/shot.png"]).summary, "📎 shot.png · 看图")
        XCTAssertEqual(QueuedMessage(text: "", paths: ["/a", "/b"]).summary, "📎 2 个附件")
        XCTAssertEqual(QueuedMessage.key("\u{1b}", label: "esc").summary, "按键 esc")
    }

    // MARK: 断网暂存

    func testDisconnectedQueuesEverythingAndFlushesInOrderAfterReconnect() {
        var queue = SendQueue()
        let offline = CLIActivity(screen: .idle, connected: false)
        XCTAssertTrue(queue.shouldQueue(offline))
        XCTAssertTrue(queue.shouldQueueKey(offline))
        XCTAssertFalse(queue.shouldQueueKey(busy), "连着时 esc / ⌃C 照常直发")
        queue.enqueue(QueuedMessage(text: "one"))
        queue.enqueue(.key("\u{03}", label: "⌃C"))
        queue.enqueue(QueuedMessage(text: "two"))
        for second in 0..<5 { XCTAssertNil(queue.tick(offline, now: at(Double(second)))) }
        XCTAssertEqual(queue.hold(offline, now: at(5)), .disconnected)

        // 重新连上，但 CLI 在忙：消息不发
        XCTAssertNil(queue.tick(busy, now: at(10)))
        XCTAssertEqual(queue.hold(busy, now: at(10)), .busy)
        // 闲下来按顺序：one → 等它跑完 → ⌃C（按键不等空闲）→ two
        XCTAssertNil(queue.tick(idle, now: at(11)))
        XCTAssertEqual(queue.tick(idle, now: at(12.5))?.text, "one")
        XCTAssertNil(queue.tick(busy, now: at(13)), "前一条还在跑：按键也排在它后面")
        var keyMenu = idle
        keyMenu.menuOpen = true
        XCTAssertNil(queue.tick(keyMenu, now: at(14)), "按键也不往菜单里打")
        XCTAssertEqual(queue.tick(idle, now: at(15))?.keys, "\u{03}", "按键不等稳定")
        XCTAssertNil(queue.tick(idle, now: at(15.5)))
        XCTAssertEqual(queue.tick(idle, now: at(16.5))?.text, "two")
        XCTAssertTrue(queue.isEmpty)
    }

    // MARK: 持久化

    @MainActor
    func testStorePersistsAcrossInstances() throws {
        let suite = "SendQueueTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = SendQueueStore(defaults: defaults)
        store.update("s1") { $0.enqueue(QueuedMessage(text: "hello", paths: ["/p"])) }
        XCTAssertEqual(store.count("s1"), 1)
        XCTAssertEqual(store.count("s2"), 0)
        let reopened = SendQueueStore(defaults: defaults)
        XCTAssertEqual(reopened.queue("s1").items.map(\.text), ["hello"])
        XCTAssertEqual(reopened.queue("s1").items.first?.paths, ["/p"])
        reopened.update("s1") { queue in queue.items.map(\.id).forEach { queue.delete($0) } }
        XCTAssertEqual(SendQueueStore(defaults: defaults).count("s1"), 0)
    }
}

/// 屏幕忙闲识别（Claude Code / Codex / Gemini 样例画面）。
final class CLIBusyDetectorTests: XCTestCase {
    func testClaudeCodeThinkingIsBusy() {
        let screen = [
            "⏺ I'll look at the build script first.",
            "",
            "⏺ Read(scripts/build.sh)",
            "  ⎿  Read 42 lines",
            "",
            "✻ Cogitating… (12s · ↓ 1.2k tokens · esc to interrupt)",
            "",
            "╭──────────────────────────────────────────────────────────╮",
            "│ >                                                        │",
            "╰──────────────────────────────────────────────────────────╯",
            "  ⏵⏵ accept edits on (shift+tab to cycle)",
        ]
        XCTAssertEqual(CLIBusyDetector.verdict(screen: screen), .busy)
    }

    func testClaudeCodeWithTodoListBetweenSpinnerAndPromptIsBusy() {
        var screen = ["✶ Germinating… (esc to interrupt · ctrl+t to hide todos)"]
        screen += (1...8).map { "  ⎿  ☐ step \($0)" }
        screen += ["", "────────────────────────", "> ", "────────────────────────", "  ? for shortcuts", "", ""]
        XCTAssertEqual(CLIBusyDetector.verdict(screen: screen), .busy)
    }

    func testClaudeCodeIdlePrompt() {
        let screen = [
            "⏺ Done. The build passes now.",
            "",
            "> run the tests again",
            "",
            "⏺ All 362 tests passed. If you want to stop me mid-run, press esc to interrupt.",
            "",
            "╭──────────────────────────────────────────────────────────╮",
            "│ >                                                        │",
            "╰──────────────────────────────────────────────────────────╯",
            "  ? for shortcuts",
        ]
        XCTAssertEqual(CLIBusyDetector.verdict(screen: screen), .idle, "正文里不在括号里的 esc to interrupt 不算")
    }

    func testCodexWorkingIsBusy() {
        let screen = [
            "• Ran cargo test",
            "  └ test result: ok. 12 passed",
            "",
            "• Working (8s • Esc to interrupt)",
            "",
            "› Implement {feature}",
            "",
            "  ⏎ send   ⌃J newline   ⌃T transcript   ⌃C quit",
        ]
        XCTAssertEqual(CLIBusyDetector.verdict(screen: screen), .busy)
    }

    func testCodexIdlePrompt() {
        let screen = [
            "• Updated README.md (+3 -1)",
            "",
            "› ",
            "",
            "  ⏎ send   ⌃J newline   ⌃T transcript   ⌃C quit   92% context left",
        ]
        XCTAssertEqual(CLIBusyDetector.verdict(screen: screen), .idle)
    }

    func testGeminiThinkingIsBusy() {
        XCTAssertEqual(CLIBusyDetector.verdict(screen: ["⠏ Thinking about it (esc to cancel, 3s)", "> "]), .busy)
    }

    func testPlainShellIsUnknown() {
        let screen = ["$ ls", "README.md  src", "user@mac ~/proj $ "]
        XCTAssertEqual(CLIBusyDetector.verdict(screen: screen), .unknown)
        XCTAssertEqual(CLIBusyDetector.verdict(screen: Array(repeating: "", count: 40)), .unknown)
    }

    func testOldBusyLineScrolledFarAboveIsIgnored() {
        var screen = ["✻ Thinking… (3s · esc to interrupt)"]
        screen += (1...20).map { "line \($0)" }
        XCTAssertEqual(CLIBusyDetector.verdict(screen: screen), .unknown)
    }
}

/// 测试里引用队列条文案（视图是 private，文案函数是 static）。
private enum SendQueueStripCaption {
    static func caption(_ hold: SendQueue.Hold?, _ count: Int) -> String {
        SendQueueCaption.text(hold: hold, count: count)
    }
}
