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

    func testFailureMessages() {
        XCTAssertTrue(ProfileSwitch.message(APIError.http(404, "x")).contains("版本太旧"))
        XCTAssertTrue(ProfileSwitch.message(APIError.http(503, "x")).contains("没有打开"))
        XCTAssertTrue(ProfileSwitch.message(APIError.http(504, "x")).contains("可能还在切换"))
        XCTAssertEqual(ProfileSwitch.message(APIError.http(409, "先发一条消息")), "先发一条消息")
    }
}
