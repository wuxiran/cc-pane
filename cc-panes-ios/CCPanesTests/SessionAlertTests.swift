import XCTest
@testable import CCPanes

final class SessionAlertTrackerTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_000_000)
    private let on = SessionAlertPrefs(enabled: true)

    /// 默认「一直有输出」（不触发陈旧守卫）；`output` 给定时用那个时间。
    private func obs(_ id: String, _ phase: SessionPhase, exit: Int? = nil, output: Date? = .distantFuture) -> SessionObservation {
        SessionObservation(sessionId: id, title: "cc-pane · claude", phase: phase, exitCode: exit, lastOutputAt: output)
    }

    private func at(_ s: TimeInterval) -> Date { t0.addingTimeInterval(s) }

    private func feed(_ tracker: inout SessionAlertTracker, _ s: TimeInterval, _ items: [SessionObservation],
                      computer: String = "mac", viewing: Set<String> = [], prefs: SessionAlertPrefs? = nil) -> [SessionAlert] {
        tracker.observe(computerId: computer, items, now: at(s), viewing: viewing, prefs: prefs ?? on)
    }

    func testFirstSightingIsBaselineOnly() {
        var tracker = SessionAlertTracker()
        XCTAssertTrue(feed(&tracker, 0, [obs("a", .waiting), obs("b", .exited, exit: 1)]).isEmpty)
    }

    func testLongTurnFinishingAlertsShortTurnDoesNot() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, [obs("a", .idle)])
        _ = feed(&tracker, 1, [obs("a", .running)])
        XCTAssertTrue(feed(&tracker, 5, [obs("a", .idle)]).isEmpty, "4 秒的轮次不提醒")
        _ = feed(&tracker, 6, [obs("a", .running)])
        let alerts = feed(&tracker, 40, [obs("a", .idle)])
        XCTAssertEqual(alerts.map(\.kind), [.finished])
        XCTAssertEqual(alerts.first?.body, "做完了")
        XCTAssertEqual(alerts.first?.computerId, "mac")
        XCTAssertEqual(alerts.first?.identifier, "a:finished")
    }

    func testWaitingAlertsAndIsThrottledWithinWindow() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, [obs("a", .running)])
        XCTAssertEqual(feed(&tracker, 5, [obs("a", .waiting)]).map(\.body), ["需要你输入"])
        _ = feed(&tracker, 10, [obs("a", .running)])
        XCTAssertTrue(feed(&tracker, 20, [obs("a", .waiting)]).isEmpty, "60 秒内同一会话不重复")
        _ = feed(&tracker, 30, [obs("a", .running)])
        XCTAssertEqual(feed(&tracker, 70, [obs("a", .waiting)]).count, 1)
    }

    func testWaitingToIdleIsNotAFinishedTurn() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, [obs("a", .waiting)])
        XCTAssertTrue(feed(&tracker, 100, [obs("a", .idle)]).isEmpty)
    }

    func testExitAlwaysAlertsWithCode() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, [obs("a", .running)])
        _ = feed(&tracker, 1, [obs("a", .waiting)])
        let alerts = feed(&tracker, 2, [obs("a", .exited, exit: 1)])
        XCTAssertEqual(alerts.map(\.body), ["已退出（1）"])
        XCTAssertTrue(feed(&tracker, 3, [obs("a", .exited, exit: 1)]).isEmpty)
    }

    func testViewedSessionAndDisabledKindsAreSilentButTracked() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, [obs("a", .running), obs("b", .running)])
        XCTAssertTrue(feed(&tracker, 1, [obs("a", .waiting), obs("b", .running)], viewing: ["a"]).isEmpty)
        var prefs = on
        prefs.kinds.remove(.finished)
        XCTAssertTrue(feed(&tracker, 30, [obs("a", .waiting), obs("b", .idle)], prefs: prefs).isEmpty)
        XCTAssertTrue(feed(&tracker, 40, [obs("a", .running), obs("b", .running)],
                           prefs: SessionAlertPrefs(enabled: false)).isEmpty)
        XCTAssertTrue(feed(&tracker, 60, [obs("a", .exited), obs("b", .idle)],
                           prefs: SessionAlertPrefs(enabled: false)).isEmpty, "总开关关着什么都不发")
    }

    func testComputersAreIndependentAndVanishedSessionsForgotten() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, [obs("a", .running)], computer: "mac")
        _ = feed(&tracker, 0, [obs("a", .running)], computer: "win")
        _ = feed(&tracker, 1, [], computer: "win")
        XCTAssertEqual(feed(&tracker, 2, [obs("a", .waiting)], computer: "mac").count, 1)
        XCTAssertTrue(feed(&tracker, 3, [obs("a", .waiting)], computer: "win").isEmpty, "消失后再出现只记基线")
    }

    /// 「很多旧会话也在弹」：很久没输出的会话的跃迁（daemon 回收、状态重置）不提醒。
    func testStaleSessionsNeverAlert() {
        var tracker = SessionAlertTracker()
        let old = at(-SessionAlertTracker.staleOutput - 60)
        _ = feed(&tracker, 0, [obs("a", .running, output: old), obs("b", .idle, output: old), obs("c", .idle, output: nil)])
        XCTAssertTrue(feed(&tracker, 40, [obs("a", .idle, output: old), obs("b", .exited, exit: 1, output: old),
                                          obs("c", .waiting, output: nil)]).isEmpty)
    }

    /// App 在后台待了很久 / 断线重连 / 镜像重同步：回来后的第一轮只记基线，不补发离开期间的变化。
    func testLongGapRebaselinesComputer() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, [obs("a", .running), obs("b", .running)])
        let back = SessionAlertTracker.maxGap + 3600
        XCTAssertTrue(feed(&tracker, back, [obs("a", .idle), obs("b", .waiting)]).isEmpty)
        _ = feed(&tracker, back + 3, [obs("a", .running), obs("b", .waiting)])
        XCTAssertEqual(feed(&tracker, back + 40, [obs("a", .idle), obs("b", .waiting)]).map(\.kind), [.finished])
    }

    /// 孤儿 / 隐藏标签重新出现在镜像里、离线副本回放：第一次看到（或消失后再出现）只记基线。
    func testReappearingCardsAreBaseline() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, [obs("a", .running)])
        _ = feed(&tracker, 3, [])
        XCTAssertTrue(feed(&tracker, 6, [obs("a", .exited, exit: 1), obs("orphan", .waiting)]).isEmpty)
    }

    func testIdleWaitingFlappingAlertsOnce() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, [obs("a", .running)])
        XCTAssertEqual(feed(&tracker, 1, [obs("a", .waiting)]).count, 1)
        for step in 0..<8 {
            let t = 30 + Double(step) * 30
            _ = feed(&tracker, t, [obs("a", .idle)])
            XCTAssertTrue(feed(&tracker, t + 15, [obs("a", .waiting)]).isEmpty, "空闲↔等输入抖动不重复提醒")
        }
    }

    func testPrefsLoadFromDefaults() {
        let defaults = UserDefaults(suiteName: "SessionAlertTests-\(UUID().uuidString)")!
        XCTAssertEqual(SessionAlertPrefs.load(defaults), SessionAlertPrefs())
        defaults.set(true, forKey: SessionAlertPrefs.enabledKey)
        defaults.set(false, forKey: SessionAlertPrefs.kindKey(.exited))
        let prefs = SessionAlertPrefs.load(defaults)
        XCTAssertTrue(prefs.allows(.finished))
        XCTAssertFalse(prefs.allows(.exited))
    }
}

final class SessionAlertTargetTests: XCTestCase {
    func testUserInfoRoundTripAndRemotePayload() {
        let target = SessionAlertTarget(sessionId: "s1", computerId: "c1")
        XCTAssertEqual(SessionAlertTarget(userInfo: target.userInfo), target)
        // 电脑端 APNs 负载：sessionId + computerInstanceId（aps 字段忽略）
        let remote: [AnyHashable: Any] = ["aps": ["alert": ["title": "t"]], "sessionId": "s2",
                                          "computerInstanceId": "inst-9", "kind": "waiting"]
        XCTAssertEqual(SessionAlertTarget(userInfo: remote, title: "cc-pane"),
                       SessionAlertTarget(sessionId: "s2", computerInstanceId: "inst-9", title: "cc-pane"))
        XCTAssertNil(SessionAlertTarget(userInfo: ["aps": [:]]))
    }

    func testResolvesComputerByIdThenInstanceThenMirror() {
        var mac = Computer(id: "mac", name: "Mac", addresses: ["http://10.0.0.2:18080"])
        mac.instanceId = "inst-mac"
        let win = Computer(id: "win", name: "Win", addresses: ["http://10.0.0.3:18080"])
        let computers = [mac, win]
        let sessions: [String: Set<String>] = ["win": ["s9"]]
        XCTAssertEqual(SessionAlertTarget(sessionId: "x", computerId: "win")
            .resolveComputer(computers: computers, sessionsByComputer: sessions), "win")
        XCTAssertEqual(SessionAlertTarget(sessionId: "x", computerInstanceId: "inst-mac")
            .resolveComputer(computers: computers, sessionsByComputer: sessions), "mac")
        XCTAssertEqual(SessionAlertTarget(sessionId: "s9", computerInstanceId: "unknown")
            .resolveComputer(computers: computers, sessionsByComputer: sessions), "win")
        XCTAssertNil(SessionAlertTarget(sessionId: "nope")
            .resolveComputer(computers: computers, sessionsByComputer: sessions))
    }

    func testAlertTitleAndRemoteStateLabels() {
        XCTAssertEqual(SessionObservation.place(workspace: "速客OMS", project: "backend"), "速客OMS · backend")
        XCTAssertEqual(SessionObservation.place(workspace: "cc-pane", project: "cc-pane"), "cc-pane")
        XCTAssertEqual(SessionObservation.place(workspace: nil, project: ""), "CC-Panes 会话")
        XCTAssertNil(SessionObservation.alertTask("backend", folder: "backend"), "只有目录名等于没说是什么任务")
        var done = SessionAlert(computerId: "mac", sessionId: "s", title: "速客OMS · backend", task: "运费试算", kind: .finished)
        XCTAssertEqual(done.displayTitle, "速客OMS · backend")
        XCTAssertEqual(done.displayBody, "「运费试算」做完了")
        done.summaryCount = 3
        XCTAssertEqual(done.displayBody, "速客OMS · backend：「运费试算」做完了")
        XCTAssertEqual(RemotePushState.needsDeveloperSigning.label, "需要开发者账号签名后才能收推送")
        let noEntitlement = NSError(domain: NSCocoaErrorDomain, code: 3000,
                                    userInfo: [NSLocalizedDescriptionKey: "no valid “aps-environment” entitlement string found for application"])
        XCTAssertEqual(RemotePushState.classify(noEntitlement), .needsDeveloperSigning)
        XCTAssertEqual(RemotePushState.registered(computers: 2, configured: 0).label,
                       "已登记 2 台电脑，电脑端未配置 APNs 密钥")
    }
}

/// 点开通知后的跳转时机（App 从后台 / 冷启动回来，连接与镜像还没就绪）。
final class NotificationOpenGateTests: XCTestCase {
    private typealias Link = NotificationOpenGate.Link
    private let target = SessionAlertTarget(sessionId: "s1", computerInstanceId: "inst-a")

    private func step(_ links: [Link], resolved: String? = nil, elapsed: TimeInterval = 0) -> NotificationOpenGate.Step {
        NotificationOpenGate.step(target: target, resolvedComputer: resolved, links: links, elapsed: elapsed)
    }

    func testColdStartWaitsForLinkThenOpens() {
        // 冷启动：电脑还在连、镜像没拉到 → 等
        XCTAssertEqual(step([Link(id: "a", online: false, sessions: nil)], resolved: "a"), .wait)
        // 连上了但镜像还没到 → 继续等
        XCTAssertEqual(step([Link(id: "a", online: true, sessions: nil)], resolved: "a"), .wait)
        // 镜像到了 → 打开（会话在不在都打开）
        XCTAssertEqual(step([Link(id: "a", online: true, sessions: ["s1"])], resolved: "a"), .open)
        XCTAssertEqual(step([Link(id: "a", online: true, sessions: [])], resolved: "a"), .open)
    }

    func testWarmResumeWithStaleOnlineLinkOpensWhenSessionVisible() {
        // 热启动：哪台在线电脑的镜像里有这个会话就立刻打开（不管认没认出电脑）
        let links = [Link(id: "a", online: false, sessions: nil), Link(id: "b", online: true, sessions: ["s1"])]
        XCTAssertEqual(step(links), .open)
    }

    func testUnresolvedComputerWaitsUntilAllMirrorsLoaded() {
        let loading = [Link(id: "a", online: true, sessions: ["x"]), Link(id: "b", online: false, sessions: nil)]
        XCTAssertEqual(step(loading), .wait)
        let loaded = [Link(id: "a", online: true, sessions: ["x"]), Link(id: "b", online: true, sessions: ["y"])]
        XCTAssertEqual(step(loaded), .open)
    }

    func testTimeoutOpensAnyway() {
        let links = [Link(id: "a", online: false, sessions: nil)]
        XCTAssertEqual(step(links, resolved: "a", elapsed: NotificationOpenGate.timeout - 0.1), .wait)
        XCTAssertEqual(step(links, resolved: "a", elapsed: NotificationOpenGate.timeout), .open)
        // 没有任何电脑（只用本机）：不等
        XCTAssertEqual(step([]), .open)
    }

}

/// 关注范围 + 限流合并（「app 一直在瞎弹通知」）。
final class LocalAlertPolicyTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 2_000_000)

    private func alert(_ session: String, _ kind: SessionAlertKind, exit: Int? = nil) -> SessionAlert {
        SessionAlert(computerId: "mac", sessionId: session, title: "t-\(session)", kind: kind, exitCode: exit)
    }

    private var context: [String: SessionAlertContext] {
        var ctx = SessionAlertContext()
        ctx.workers = ["w1", "w2", "w3"]
        ctx.masterOfWorker = ["w1": "m", "w2": "m"]
        ctx.titles = ["m": "编排主"]
        ctx.tasks = ["m": "重构推送"]
        ctx.resumeOf = ["fav": "resume-fav"]
        return ["mac": ctx]
    }

    private func book(opened: [String] = [], scope: SessionAlertScope = .watched) -> SessionWatchBook {
        var book = SessionWatchBook(scope: scope)
        for id in opened { book.recordOpened(computerId: "mac", sessionId: id, now: t0) }
        return book
    }

    func testOnlyWatchedSessionsAlert() {
        var policy = LocalAlertPolicy()
        let out = policy.process([alert("random", .waiting), alert("opened", .finished)], context: context,
                                 book: book(opened: ["opened"]), favorites: [], viewing: [], now: t0)
        XCTAssertEqual(out.map(\.sessionId), ["opened"])
        XCTAssertNil(out.first?.summaryCount)
        // 收藏的对话、编排 master 也算关注
        var p2 = LocalAlertPolicy()
        let fav = p2.process([alert("fav", .finished)], context: context, book: book(), favorites: ["resume-fav"],
                             viewing: [], now: t0)
        XCTAssertEqual(fav.map(\.sessionId), ["fav"])
        var p3 = LocalAlertPolicy()
        XCTAssertEqual(p3.process([alert("m", .finished)], context: context, book: book(), favorites: [], viewing: [],
                                  now: t0).count, 1)
        // 全部会话
        var p4 = LocalAlertPolicy()
        XCTAssertEqual(p4.process([alert("random", .finished)], context: context, book: book(scope: .all),
                                  favorites: [], viewing: [], now: t0).count, 1)
    }

    func testWorkersBubbleToMasterAndNeverAlertThemselves() {
        var policy = LocalAlertPolicy()
        let out = policy.process([alert("w1", .waiting), alert("w2", .waiting), alert("w1", .finished),
                                  alert("w2", .exited, exit: 0)],
                                 context: context, book: book(), favorites: [], viewing: [], now: t0)
        XCTAssertEqual(out.count, 1)
        XCTAssertEqual(out[0].sessionId, "m")
        XCTAssertEqual(out[0].workerCount, 2)
        XCTAssertEqual(out[0].displayTitle, "编排 · 编排主")
        XCTAssertEqual(out[0].displayBody, "「重构推送」有 2 个 worker 等你处理")
    }

    func testCooldownCoalescesIntoSummary() {
        var policy = LocalAlertPolicy()
        let watched = book(opened: ["a", "b", "c"])
        XCTAssertEqual(policy.process([alert("a", .finished)], context: context, book: watched, favorites: [],
                                      viewing: [], now: t0).count, 1)
        XCTAssertTrue(policy.process([alert("b", .finished), alert("c", .waiting)], context: context, book: watched,
                                     favorites: [], viewing: [], now: t0.addingTimeInterval(30)).isEmpty)
        let later = policy.process([], context: context, book: watched, favorites: [], viewing: [],
                                   now: t0.addingTimeInterval(LocalAlertPolicy.cooldown))
        XCTAssertEqual(later.count, 1)
        XCTAssertEqual(later[0].summaryCount, 2)
        XCTAssertEqual(later[0].sessionId, "c", "点开去最急的（等输入）")
        XCTAssertEqual(later[0].displayTitle, "2 个会话有更新")
    }

    private func approval(_ chat: String) -> SessionAlert {
        SessionAlert(computerId: "mac", sessionId: chat, title: chat, kind: .waiting, exitCode: nil,
                     chat: SessionAlertChat(engineId: "claude"))
    }

    func testBlockedChatOnlyWaitsForTheShortCooldown() {
        var policy = LocalAlertPolicy()
        let watched = book(opened: ["a", "b"])
        func step(_ alerts: [SessionAlert], _ seconds: TimeInterval) -> [SessionAlert] {
            policy.process(alerts, context: context, book: watched, favorites: [], viewing: [],
                           now: t0.addingTimeInterval(seconds))
        }
        XCTAssertEqual(step([alert("a", .finished)], 0).count, 1)
        XCTAssertTrue(step([alert("b", .finished), approval("c1")], 5).isEmpty)
        let first = step([], LocalAlertPolicy.blockedCooldown)
        XCTAssertEqual(first.map(\.sessionId), ["c1"])
        XCTAssertNil(first.first?.summaryCount, "终端的继续攒着，不混进来")
        XCTAssertTrue(step([approval("c2")], LocalAlertPolicy.blockedCooldown + 5).isEmpty)
        XCTAssertEqual(step([], LocalAlertPolicy.blockedCooldown * 2).map(\.sessionId), ["c2"])
        XCTAssertEqual(step([], LocalAlertPolicy.cooldown).map(\.sessionId), ["b"], "整体冷却不被对话推后")
    }

    func testQueuedAlertsAreRecheckedAndExpire() {
        let watched = book(opened: ["a", "b", "c"])
        func run(waiting: [String: Set<String>], after: TimeInterval) -> [String] {
            var policy = LocalAlertPolicy()
            _ = policy.process([alert("a", .finished)], context: context, book: watched, favorites: [], viewing: [], now: t0)
            _ = policy.process([alert("b", .waiting), approval("chat")], context: context, book: watched, favorites: [],
                               viewing: [], waitingChats: ["mac": ["chat"]], now: t0.addingTimeInterval(1))
            return policy.process([], context: context, book: watched, favorites: [], viewing: [], waitingChats: waiting,
                                  now: t0.addingTimeInterval(after)).map { "\($0.sessionId) \($0.summaryCount ?? 1)" }
        }
        XCTAssertEqual(run(waiting: ["mac": []], after: 120), ["b 1"], "对话已经处理掉就不发；终端的不复核")
        XCTAssertEqual(run(waiting: ["mac": ["chat"]], after: 120), ["b 2"])
        XCTAssertEqual(run(waiting: [:], after: 120), ["b 2"], "对话列表没拉到时照发")
        XCTAssertEqual(run(waiting: ["mac": ["chat"]], after: 3600), [], "后台挂起几小时后不补报旧的")
    }

    func testMutedAndViewedSessionsAreSilent() {
        var policy = LocalAlertPolicy()
        var muted = book(opened: ["a"], scope: .all)
        muted.setReminder(computerId: "mac", sessionId: "a", false)
        XCTAssertTrue(policy.process([alert("a", .waiting), alert("b", .waiting)], context: context, book: muted,
                                     favorites: [], viewing: ["b"], now: t0).isEmpty)
    }

    func testWatchBookPayloadAndExpiry() {
        var book = SessionWatchBook()
        book.recordOpened(computerId: "mac", sessionId: "old", now: t0)
        book.recordOpened(computerId: "mac", sessionId: "new", now: t0.addingTimeInterval(SessionWatchBook.openedWindow))
        book.recordOpened(computerId: "win", sessionId: "other", now: t0)
        book.setReminder(computerId: "mac", sessionId: "pinned", true)
        book.setReminder(computerId: "mac", sessionId: "quiet", false)
        let payload = book.payload(for: "mac", favorites: ["r1"], now: t0.addingTimeInterval(SessionWatchBook.openedWindow + 1))
        XCTAssertEqual(payload, PushWatchPayload(scope: "watched", sessionIds: ["new", "pinned"], resumeIds: ["r1"],
                                                 mutedSessionIds: ["quiet"]))
        let decoded = try? JSONDecoder().decode(SessionWatchBook.self, from: JSONEncoder().encode(book))
        XCTAssertEqual(decoded, book)
    }
}
