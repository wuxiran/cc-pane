import XCTest
@testable import CCPanes

final class SessionQuotaTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000_000)
    private func ms(_ after: Double) -> Int64 { Int64(now.addingTimeInterval(after).timeIntervalSince1970 * 1000) }

    private func snapshot(_ used: Double, seen: Double, reset: Double = 600) -> QuotaSnapshot {
        QuotaSnapshot(windows: [QuotaWindow(slot: "primary", usedPercent: used, windowMinutes: 300, resetsAt: ms(reset))],
                      observedAt: ms(seen))
    }

    private func record(_ session: String, profile: String?, cli: String = "claude") -> LaunchRecord {
        LaunchRecord(ptySessionId: session, cliTool: cli, launchProfileId: profile)
    }

    func testEachProfileShowsItsNewestNumbers() {
        let profiles = [LaunchProfileOption(id: "p1", name: "甲"), LaunchProfileOption(id: "p2", name: "乙")]
        let items = ProfileQuota.collect(
            computerId: "c",
            records: [record("a", profile: "p1"), record("b", profile: "p1"), record("c", profile: "p2"),
                      record("d", profile: nil, cli: "codex"), record("none", profile: "p2")],
            profiles: profiles,
            snapshots: ["a": snapshot(20, seen: -500), "b": snapshot(78, seen: -10), "c": snapshot(5, seen: -10),
                        "d": snapshot(9, seen: -10)], now: now)
        let used = Dictionary(uniqueKeysWithValues: items.map { ($0.name, $0.snapshot.windows[0].usedPercent) })
        XCTAssertEqual(used, ["甲": 78, "乙": 5, "Codex": 9])
    }

    func testExpiredWindowsAreNotShown() {
        let old = snapshot(99, seen: -9_000, reset: -1)
        XCTAssertTrue(old.active(at: now).isEmpty)
        XCTAssertTrue(ProfileQuota.collect(computerId: "c", records: [record("a", profile: "p")], profiles: [],
                                           snapshots: ["a": old], now: now).isEmpty)
    }

    func testDecodesServerShapeAndMissingLimits() throws {
        let json = #"{"windows":[{"slot":"primary","usedPercent":77.5,"windowMinutes":300,"resetsAt":null}],"planType":null,"source":"x"}"#
        let decoded = try JSONDecoder().decode(QuotaSnapshot.self, from: Data(json.utf8))
        XCTAssertEqual(decoded.windows[0].name, "5 小时")
        XCTAssertEqual(decoded.worst(at: now)?.usedPercent, 77.5)
    }

    /// 演示电脑走完整条链路：切换 → 等到新的会话 id；续不上的说明原因。
    func testSwitchWaitsForTheNewSession() async throws {
        let server = DemoServer()
        let session = try XCTUnwrap(DemoCatalog.sessions.first { $0.cliTool == "claude" && $0.resumeId != nil })
        let body = try JSONSerialization.data(withJSONObject: ["launchProfileId": "p-work"])
        let reply = server.handle(method: "POST", path: "/api/sessions/\(session.id)/switch-profile", body: body)
        XCTAssertEqual(reply.status, 200)
        let live = server.handle(method: "GET", path: "/api/sessions/live-by-resume", query: ["resumeId": session.resumeId!])
        XCTAssertFalse(String(decoding: live.body, as: UTF8.self).contains(session.id))
        XCTAssertEqual(server.handle(method: "POST", path: "/api/sessions/nope/switch-profile", body: body).status, 409)
    }

    /// 假接口：状态按调用次序依次给出，用完停在最后一个。
    private final class Script: @unchecked Sendable {
        private let lock = NSLock()
        private var states: [String?]
        private(set) var statusCalls = 0
        init(_ states: [String?]) { self.states = states }
        func next() -> String? {
            lock.lock(); defer { lock.unlock() }
            statusCalls += 1
            return states.count > 1 ? states.removeFirst() : states.first ?? nil
        }
    }

    private func probe(_ accepted: ProfileSwitch.Accepted, script: Script, output: [String] = [],
                       live: String? = nil) -> ProfileSwitch.Probe {
        ProfileSwitch.Probe(switchProfile: { accepted }, status: { _ in script.next() },
                            output: { _ in output }, liveForResume: { _ in live })
    }

    /// 新会话一启动就退出（截图里的「账号暂时不可用」）：报错并带上输出，不再一直转圈。
    func testSwitchReportsANewSessionThatExitsRightAway() async {
        let script = Script(["initializing", "exited"])
        let accepted = ProfileSwitch.Accepted(tabId: "t", resumeId: "r", sessionId: "s-new")
        do {
            _ = try await ProfileSwitch.run(probe(accepted, script: script, output: ["", "rec: 账号暂时不可用。", "  下一步：稍后重试。"]),
                                            sessionId: "s-old", timeout: .seconds(5), interval: .zero)
            XCTFail("应当报错")
        } catch {
            XCTAssertEqual(error as? ProfileSwitch.Failure, .exited(["rec: 账号暂时不可用。", "下一步：稍后重试。"]))
            XCTAssertTrue(error.localizedDescription.contains("账号暂时不可用"))
        }
    }

    /// 「重启会话」：只用于措辞引导——账号类错误时提示换配置，其他错误不提示。
    func testAccountProblemHintOnlyForAccountErrors() {
        XCTAssertTrue(ProfileSwitch.looksLikeAccountProblem(
            "Please run /login · API Error: 403 the account bound to this session is unavailable"))
        XCTAssertFalse(ProfileSwitch.looksLikeAccountProblem("API Error: 529 overloaded"))
        XCTAssertEqual(ProfileSwitch.message(APIError.http(400, "launchProfileId is required")),
                       "电脑端版本太旧，不支持在手机上重启会话。可以先用「切换配置」换一份配置重开。")
    }

    func testSwitchReturnsTheNewSessionOnceItStaysUp() async throws {
        let script = Script([nil, "initializing", "idle", "idle"])
        let accepted = ProfileSwitch.Accepted(tabId: "t", resumeId: "r", sessionId: "s-new")
        let next = try await ProfileSwitch.run(probe(accepted, script: script), sessionId: "s-old",
                                               timeout: .seconds(5), interval: .zero)
        XCTAssertEqual(next, "s-new")
        XCTAssertEqual(script.statusCalls, 1 + ProfileSwitch.settlePolls)
    }

    func testSwitchReturnsEarlyWhenTheConversationIsBound() async throws {
        let script = Script(["initializing"])
        let accepted = ProfileSwitch.Accepted(tabId: "t", resumeId: "r", sessionId: "s-new")
        let next = try await ProfileSwitch.run(probe(accepted, script: script, live: "s-new"), sessionId: "s-old",
                                               timeout: .seconds(5), interval: .zero)
        XCTAssertEqual(next, "s-new")
        XCTAssertEqual(script.statusCalls, 1)
    }

    /// 旧版电脑端不给新 id、对话也一直没挂上：到时限就报错，转圈不会挂住。
    func testSwitchGivesUpAtTheDeadline() async {
        let accepted = ProfileSwitch.Accepted(tabId: "t", resumeId: "r", sessionId: nil)
        do {
            _ = try await ProfileSwitch.run(probe(accepted, script: Script([nil])), sessionId: "s-old",
                                            timeout: .milliseconds(50), interval: .milliseconds(10))
            XCTFail("应当报错")
        } catch {
            XCTAssertEqual(error as? ProfileSwitch.Failure, .notStarted)
        }
    }

    func testFailureMessages() {
        XCTAssertTrue(ProfileSwitch.message(APIError.http(404, "x")).contains("版本太旧"))
        XCTAssertTrue(ProfileSwitch.message(APIError.http(503, "x")).contains("没有打开"))
        XCTAssertTrue(ProfileSwitch.message(APIError.http(504, "x")).contains("可能还在切换"))
        XCTAssertEqual(ProfileSwitch.message(APIError.http(409, "先发一条消息")), "先发一条消息")
    }
}
