import XCTest
@testable import CCPanes

/// 桩：/api/sessions（GET 列表 / POST 新建）、/api/sessions/live-by-resume、/api/launch-history、布局快照。
final class ResumeStubProtocol: URLProtocol, @unchecked Sendable {
    /// live-by-resume 的回包（nil = 404，旧版电脑端）。
    nonisolated(unsafe) static var liveByResume: String?
    nonisolated(unsafe) static var sessions = "[]"
    nonisolated(unsafe) static var history = "[]"
    nonisolated(unsafe) static var created = #"{"sessionId":"pty-new"}"#
    nonisolated(unsafe) static var creates = 0

    static func reset() {
        liveByResume = nil
        sessions = "[]"
        history = "[]"
        created = #"{"sessionId":"pty-new"}"#
        creates = 0
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        let path = request.url?.path ?? ""
        let method = request.httpMethod ?? "GET"
        var status = 200
        var body = "null"
        switch (method, path) {
        case (_, "/api/sessions/live-by-resume"):
            if let found = Self.liveByResume { body = found } else { status = 404; body = "not found" }
        case ("POST", "/api/sessions"):
            Self.creates += 1
            status = 201
            body = Self.created
        case ("GET", "/api/sessions"):
            body = Self.sessions
        case ("GET", "/api/launch-history"):
            body = Self.history
        case ("POST", "/api/launch-history"):
            body = "{}"
        default:
            body = "null"
        }
        let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1",
                                       headerFields: ["Content-Type": "application/json"])!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

/// 同一个 CLI 对话只跑一份：手机续接前必须认出「没有桌面标签、安静了一阵」的在跑终端。
@MainActor
final class ResumeDedupeTests: XCTestCase {
    /// 真实事故：手机 20:49 续接出 PTY 62d58db2（无桌面标签），22:17 后一直空闲；
    /// 23:12 再点「继续」时它已安静 55 分钟，镜像按 `orphanStale`（5 分钟）把它藏了，
    /// 续接前的复核只看镜像卡 → 认成已结束 → 又续接出 d327055d。
    private let now = Date(timeIntervalSince1970: 1_796_339_565)
    private var quietSince: Int64 { Int64((now.timeIntervalSince1970 - 55 * 60) * 1000) }

    override func setUp() { ResumeStubProtocol.reset() }

    private func idlePhonePty() -> SessionInfo {
        SessionInfo(sessionId: "62d58db2", status: "idle", lastOutputAt: quietSince, updatedAt: quietSince)
    }

    private let phoneRecord = LaunchRecord(projectPath: "/ws/sub2api-product", ptySessionId: "62d58db2",
                                           cliTool: "claude", launchedAt: "2026-12-03T20:49:38Z",
                                           resumeSessionId: "a1c658c7")

    func testQuietTablessPtyIsHiddenFromMirrorButStillCountsAsLive() {
        let state = buildMirrorState(snapshot: nil, running: [idlePhonePty()], localLaunches: [:], now: now)
        XCTAssertTrue(state.groups.isEmpty, "镜像照旧不展示安静的孤儿")
        // 旧口径：只看镜像卡 → 找不到 → 会再续接一份（事故路径）
        let mirrorOnly = state.groups.flatMap(\.cards)
        XCTAssertNil(WorkspaceHome.liveCardsByResume(history: [phoneRecord], cards: mirrorOnly)["a1c658c7"])
        // 新口径：全部活会话卡
        let cards = allLiveCards(state: state, running: [idlePhonePty()], names: [:])
        XCTAssertEqual(WorkspaceHome.liveCardsByResume(history: [phoneRecord], cards: cards)["a1c658c7"]?.sessionId,
                       "62d58db2")
        let exited = SessionInfo(sessionId: "62d58db2", status: "exited")
        XCTAssertTrue(allLiveCards(state: state, running: [exited], names: [:]).isEmpty)
    }

    private func model() -> MirrorModel {
        let api = APIClient(baseURL: URL(string: "http://127.0.0.1:1")!, protocolClasses: [ResumeStubProtocol.self])
        return MirrorModel(api: api, chatService: nil, mock: false)
    }

    private let request = LaunchRequest(cwd: "/ws/sub2api-product", workspaceName: "sub2api-product",
                                        workspacePath: "/ws/sub2api-product", title: "wxr分组优先级调整")

    func testResumeOpensTheRunningTerminalInsteadOfSpawning() async throws {
        ResumeStubProtocol.liveByResume = #"{"sessionId":"62d58db2"}"#
        let mirror = model()
        let id = try await mirror.launch(request, tool: .claude, resumeId: "a1c658c7")
        XCTAssertEqual(id, "62d58db2")
        XCTAssertTrue(mirror.lastLaunchReusedExisting)
        XCTAssertEqual(ResumeStubProtocol.creates, 0)
    }

    func testOldDesktopFallsBackToAllLiveSessionsAndLaunchHistory() async throws {
        ResumeStubProtocol.liveByResume = nil // 旧版电脑端：接口 404
        ResumeStubProtocol.sessions = #"[{"sessionId":"62d58db2","status":"idle","lastOutputAt":1,"updatedAt":1}]"#
        ResumeStubProtocol.history = #"[{"ptySessionId":"62d58db2","resumeSessionId":"a1c658c7","cliTool":"claude"}]"#
        let mirror = model()
        let id = try await mirror.launch(request, tool: .claude, resumeId: "a1c658c7")
        XCTAssertEqual(id, "62d58db2")
        XCTAssertEqual(ResumeStubProtocol.creates, 0)
    }

    func testServerSideReuseIsHonoured() async throws {
        ResumeStubProtocol.liveByResume = #"{"sessionId":null}"#
        ResumeStubProtocol.created = #"{"sessionId":"62d58db2","reusedExisting":true}"#
        let mirror = model()
        let id = try await mirror.launch(request, tool: .claude, resumeId: "a1c658c7")
        XCTAssertEqual(id, "62d58db2")
        XCTAssertTrue(mirror.lastLaunchReusedExisting)
        XCTAssertEqual(ResumeStubProtocol.creates, 1)
    }

    func testNewLaunchesAndUnknownConversationsStillSpawn() async throws {
        ResumeStubProtocol.liveByResume = #"{"sessionId":null}"#
        let mirror = model()
        let resumed = try await mirror.launch(request, tool: .claude, resumeId: "never-ran")
        XCTAssertEqual(resumed, "pty-new")
        XCTAssertFalse(mirror.lastLaunchReusedExisting)
        let fresh = try await mirror.launch(request, tool: .claude)
        XCTAssertEqual(fresh, "pty-new")
        XCTAssertEqual(ResumeStubProtocol.creates, 2)
    }

    func testCreatedSessionDecodesOldAndNewServers() throws {
        let old = try JSONDecoder().decode(CreatedSession.self, from: Data(#"{"sessionId":"a"}"#.utf8))
        XCTAssertEqual(old, CreatedSession(sessionId: "a"))
        let new = try JSONDecoder().decode(CreatedSession.self,
                                           from: Data(#"{"sessionId":"a","reusedExisting":true}"#.utf8))
        XCTAssertTrue(new.reusedExisting)
    }
}
