import XCTest
@testable import CCPanes

final class SessionAlertTrackerTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_000_000)
    private let on = SessionAlertPrefs(enabled: true)

    private func obs(_ id: String, _ phase: SessionPhase, exit: Int? = nil) -> SessionObservation {
        SessionObservation(sessionId: id, title: "cc-pane · claude", phase: phase, exitCode: exit)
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
        let alerts = feed(&tracker, 30, [obs("a", .idle)])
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
        XCTAssertEqual(SessionObservation.alertTitle(project: "cc-pane", title: "claude"), "cc-pane · claude")
        XCTAssertEqual(SessionObservation.alertTitle(project: "cc-pane", title: "cc-pane"), "cc-pane")
        XCTAssertEqual(SessionObservation.alertTitle(project: nil, title: ""), "CC-Panes 会话")
        XCTAssertEqual(RemotePushState.needsDeveloperSigning.label, "需要开发者账号签名后才能收推送")
        let noEntitlement = NSError(domain: NSCocoaErrorDomain, code: 3000,
                                    userInfo: [NSLocalizedDescriptionKey: "no valid “aps-environment” entitlement string found for application"])
        XCTAssertEqual(RemotePushState.classify(noEntitlement), .needsDeveloperSigning)
        XCTAssertEqual(RemotePushState.registered(computers: 2, configured: 0).label,
                       "已登记 2 台电脑，电脑端未配置 APNs 密钥")
    }
}
