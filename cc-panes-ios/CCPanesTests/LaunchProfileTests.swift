import XCTest
@testable import CCPanes

/// 启动时选运行配置：筛选、记住、续接沿用。
final class LaunchProfileTests: XCTestCase {
    func testDecodesAndFiltersByCli() throws {
        let json = """
        [{"id":"a","name":"A","targetTools":["claude"],"isDefault":true,"launchCommands":{"claude":"/x"}},
         {"id":"b","name":"B","targetTools":["codex"]},{"id":"c","name":"C","targetTools":[]}]
        """
        let list = try JSONDecoder().decode([LaunchProfileOption].self, from: Data(json.utf8))
        XCTAssertEqual(list.filter { $0.matches("claude") }.map(\.id), ["a", "c"])
        XCTAssertEqual(list.filter { $0.matches("codex") }.map(\.id), ["b", "c"])
    }

    func testChoiceIsPerComputerCliAndSurface() {
        let defaults = UserDefaults(suiteName: "profiles-\(UUID().uuidString)")!
        LaunchProfileChoice.set("p", "mac", "claude", .terminal, defaults: defaults)
        XCTAssertEqual(LaunchProfileChoice.get("mac", "claude", .terminal, defaults: defaults), "p")
        XCTAssertNil(LaunchProfileChoice.get("mac", "claude", .chat, defaults: defaults))
        XCTAssertNil(LaunchProfileChoice.get("mac", "codex", .terminal, defaults: defaults))
        XCTAssertNil(LaunchProfileChoice.get("pc", "claude", .terminal, defaults: defaults))
        LaunchProfileChoice.set(nil, "mac", "claude", .terminal, defaults: defaults)
        XCTAssertNil(LaunchProfileChoice.get("mac", "claude", .terminal, defaults: defaults))
    }

    @MainActor
    func testResumeKeepsTheLatestOriginalProfile() {
        func record(_ resume: String, _ at: String, _ profile: String?) -> LaunchRecord {
            LaunchRecord(launchedAt: at, resumeSessionId: resume, launchProfileId: profile)
        }
        let history = [record("r", "2026-12-01T00:00:00Z", "old"), record("r", "2026-12-02T00:00:00Z", "new"),
                       record("r", "2026-12-04T00:00:00Z", nil), // 没续上的空记录不算
                       record("x", "2026-12-03T00:00:00Z", "other"), record("plain", "2026-12-03T00:00:00Z", nil)]
        XCTAssertEqual(ResumePlan.recordedProfile(of: "r", in: history), "new")
        XCTAssertNil(ResumePlan.recordedProfile(of: "plain", in: history))
    }

    func testOnlyClaudeAndCodexEnginesTakeProfiles() {
        XCTAssertEqual(LaunchProfileChoice.cli(forEngine: "claude"), "claude")
        XCTAssertEqual(LaunchProfileChoice.cli(forEngine: "codex-app-server"), "codex")
        XCTAssertNil(LaunchProfileChoice.cli(forEngine: "gemini"))
    }
}
