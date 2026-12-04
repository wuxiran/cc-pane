import XCTest
@testable import CCPanes

/// 演示模式的数据源：DemoServer 的应答能被 App 自己的模型解码、拼出预期的画面（布局 / 继续 / 编排），
/// 终端录屏与本机回显、恢复快照增量、演示地址的识别。
final class DemoModeTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)

    private func get<T: Decodable>(_ path: String, _ type: T.Type, method: String = "GET",
                                   query: [String: String] = [:], body: [String: Any]? = nil,
                                   server: DemoServer) throws -> T {
        let data = try body.map { try JSONSerialization.data(withJSONObject: $0) }
        let response = server.handle(method: method, path: path, query: query, body: data, now: now)
        XCTAssertEqual(response.status, 200, "\(method) \(path)")
        return try JSONDecoder().decode(T.self, from: response.body)
    }

    private func makeServer() -> (DemoServer, DemoTerminalStore) {
        let store = DemoTerminalStore()
        return (DemoServer(terminals: store), store)
    }

    func testDemoAddressIsRecognizedAndInvalidTLD() {
        XCTAssertTrue(DemoMode.isDemo(URL(string: DemoMode.address)))
        XCTAssertTrue(DemoMode.isDemo(URL(string: "https://DEMO.cc-panes.invalid/api/health")))
        XCTAssertFalse(DemoMode.isDemo(URL(string: "http://192.168.1.10:18080")))
        XCTAssertTrue(DemoMode.host.hasSuffix(".invalid"))
        XCTAssertTrue(DemoMode.isDemo(DemoMode.makeComputer()))
        XCTAssertTrue(DemoMode.makeComputer().isEnabled)
    }

    func testDemoSessionConfigRoutesToURLProtocol() {
        let config = URLSessionConfiguration.ephemeral
        DirectRoute.configure(config, for: URL(string: DemoMode.address)!)
        XCTAssertTrue(config.protocolClasses?.first == DemoURLProtocol.self)
        let real = URLSessionConfiguration.ephemeral
        DirectRoute.configure(real, for: URL(string: "http://192.168.1.10:18080")!)
        XCTAssertFalse(real.protocolClasses?.contains { $0 == DemoURLProtocol.self } ?? false)
    }

    func testAPIClientTalksToDemoServerWithoutNetwork() async throws {
        let api = APIClient(baseURL: URL(string: DemoMode.address)!)
        let auth = try await api.authStatus()
        XCTAssertTrue(auth.authenticated)
        XCTAssertTrue(auth.canWrite)
        let info = try await api.deviceInfo()
        XCTAssertEqual(info.hostname, DemoMode.computerName)
        let sessions = try await api.sessions()
        XCTAssertEqual(Set(sessions.map(\.sessionId)), Set(DemoCatalog.sessions.map(\.id)))
        let path = try await api.uploadImage(Data([0x89, 0x50]))
        XCTAssertTrue(path.hasPrefix("/Users/demo/"))
        let ok = await AddressProbe.healthProbe(URL(string: DemoMode.address)!)
        XCTAssertTrue(ok)
    }

    func testCatalogDecodesIntoAppModels() throws {
        let (server, _) = makeServer()
        let workspaces = try get("/api/workspaces", [Workspace].self, server: server)
        XCTAssertEqual(workspaces.count, 3)
        XCTAssertTrue(workspaces.contains { $0.isPinned })
        let snapshot = try get("/api/layout-snapshot/ccpanes-layout", LayoutSnapshot.self, server: server)
        XCTAssertEqual(snapshot.layouts.map(\.id), ["L-dev", "L-agent", "L-ops"])
        let index = try get("/api/session-index", [SessionIndexEntry].self, query: ["limit": "200"], server: server)
        XCTAssertEqual(index.count, 6)
        XCTAssertTrue(index.allSatisfy { SessionShare.shareableResumeId($0.sessionId) != nil })
        let history = try get("/api/launch-history", [LaunchRecord].self, server: server)
        XCTAssertEqual(history.first { $0.ptySessionId == "d-api" }?.resumeSessionId,
                       DemoCatalog.session("d-api")?.resumeId)
        XCTAssertEqual(DemoMode.seededFavorites(now: now).count, 2)
    }

    func testMirrorStateAndOrchestrationResolveMasterWithWorkers() throws {
        let (server, _) = makeServer()
        let snapshot = try get("/api/layout-snapshot/x", LayoutSnapshot.self, server: server)
        let sessions = try get("/api/sessions", [SessionInfo].self, server: server)
        let state = buildMirrorState(snapshot: snapshot, running: sessions, localLaunches: [:], now: now)
        let cards = state.groups.flatMap(\.cards)
        XCTAssertEqual(Set(cards.filter { !$0.isAgentChat }.map(\.sessionId)), Set(DemoCatalog.sessions.map(\.id)))
        XCTAssertEqual(state.waitingCount, 1)

        let page = try get("/api/task-bindings/query", TaskBindingPage.self, method: "POST",
                           body: ["limit": 200], server: server)
        let resolved = OrchestrationResolver.resolve(bindings: page.items, cards: cards, computerId: "demo", now: now)
        XCTAssertEqual(resolved.groups.count, 1)
        let group = try XCTUnwrap(resolved.groups.first)
        XCTAssertEqual(group.kind, .live)
        XCTAssertEqual(group.master?.sessionId, "d-api")
        XCTAssertEqual(group.workers.map(\.state), [.waiting, .running, .done])
        XCTAssertEqual(resolved.masterOfWorker["d-web"]?.sessionId, "d-api")
    }

    func testRecordingsAreBundledAndGeneric() throws {
        for session in DemoCatalog.sessions {
            let text = DemoRecording.load(session.recording)
            XCTAssertFalse(text.contains("缺失"), session.recording)
            XCTAssertTrue(text.contains("\u{1B}["), "decoded ESC in \(session.recording)")
            XCTAssertFalse(text.contains("\\e"), session.recording)
            for forbidden in ["wuxiran", "@gmail", "ccp_dev_", "sk-ant", "192.168."] {
                XCTAssertFalse(text.contains(forbidden), "\(forbidden) in \(session.recording)")
            }
        }
        for name in ["claude-welcome", "codex-welcome", "shell-welcome"] {
            XCTAssertFalse(DemoRecording.load(name).contains("缺失"), name)
        }
    }

    func testRecoverySnapshotFullAndIncrement() throws {
        let (server, store) = makeServer()
        let full = try get("/api/sessions/d-shell/recovery-snapshot", RecoverySnapshot.self, server: server)
        XCTAssertEqual(full.endSeq, UInt64(full.delta.utf8.count))
        XCTAssertEqual(full.geometry, DemoCatalog.geometry)
        XCTAssertNil(full.sinceSeq)

        let echo = try XCTUnwrap(store.input("d-shell", "ls"))
        XCTAssertEqual(echo.text, "ls")
        XCTAssertEqual(echo.endSeq, full.endSeq + 2)
        let increment = try get("/api/sessions/d-shell/recovery-snapshot", RecoverySnapshot.self,
                                query: ["sinceSeq": String(full.endSeq), "epoch": DemoCatalog.epoch], server: server)
        XCTAssertEqual(increment.sinceSeq, full.endSeq)
        XCTAssertEqual(increment.delta, "ls")

        let output = try get("/api/sessions/d-shell/output", [String: [String]].self, query: ["lines": "1"],
                             server: server)
        XCTAssertEqual(output["lines"], ["$ ls"])
        XCTAssertEqual(server.handle(method: "GET", path: "/api/sessions/nope/recovery-snapshot").status, 404)
    }

    func testCreateReusesLiveSessionAndKillRemovesIt() throws {
        let (server, _) = makeServer()
        let resume = try XCTUnwrap(DemoCatalog.session("d-api")?.resumeId)
        let reused = try get("/api/sessions", CreatedSession.self, method: "POST",
                             body: ["projectPath": DemoCatalog.path("api-server"), "cliTool": "claude", "resumeId": resume],
                             server: server)
        XCTAssertEqual(reused, CreatedSession(sessionId: "d-api", reusedExisting: true))
        let created = try get("/api/sessions", CreatedSession.self, method: "POST",
                              body: ["projectPath": DemoCatalog.path("notes"), "cliTool": "codex"], server: server)
        XCTAssertFalse(created.reusedExisting)
        XCTAssertEqual(server.createdTool(created.sessionId), "codex")
        var sessions = try get("/api/sessions", [SessionInfo].self, server: server)
        XCTAssertTrue(sessions.contains { $0.sessionId == created.sessionId })
        _ = server.handle(method: "DELETE", path: "/api/sessions/\(created.sessionId)")
        sessions = try get("/api/sessions", [SessionInfo].self, server: server)
        XCTAssertFalse(sessions.contains { $0.sessionId == created.sessionId })
        XCTAssertEqual(server.handle(method: "GET", path: "/api/fs/raw").status, 404)
    }

    func testShellEchoEditsAndSubmits() {
        var echo = DemoTerminalEcho(style: .shell)
        XCTAssertEqual(echo.feed("lz"), "lz")
        XCTAssertEqual(echo.feed("\u{7F}s"), "\u{08} \u{08}s")
        XCTAssertEqual(echo.line, "ls")
        let submitted = echo.feed("\r")
        XCTAssertTrue(submitted.contains(DemoTerminalEcho.notice))
        XCTAssertTrue(submitted.hasSuffix(echo.prompt))
        XCTAssertEqual(echo.line, "")
        XCTAssertEqual(echo.feed("\u{1B}[A\u{1B}[Z\u{1B}"), "", "控制序列不回显")
        _ = echo.feed("abc")
        XCTAssertEqual(echo.feed("\u{03}"), "^C\r\n" + echo.prompt)
        XCTAssertEqual(echo.line, "")
    }

    func testAgentEchoRecordsTurnAndRedrawsPromptBox() {
        var echo = DemoTerminalEcho(style: .agent)
        XCTAssertEqual(echo.feed("\u{1B}[200~帮我看看\u{1B}[201~"), "帮我看看")
        let out = echo.feed("\r")
        XCTAssertTrue(out.hasPrefix("\r\u{1B}[1A\u{1B}[J"), "回到输入框上沿清掉旧框")
        XCTAssertTrue(out.contains("\u{1B}[1m帮我看看\u{1B}[0m"))
        XCTAssertTrue(out.contains(DemoTerminalEcho.notice))
        XCTAssertTrue(out.hasSuffix(echo.prompt))
        XCTAssertEqual(echo.feed("\r"), "", "空输入回车不动画面")
    }

    func testAgentRecordingsEndWithSamePromptBoxAsEcho() {
        let box = DemoTerminalEcho(style: .agent).prompt
        for name in ["claude-api", "claude-welcome", "codex-welcome"] {
            let rule = DemoTerminalEcho(style: .agent).rule
            XCTAssertTrue(DemoRecording.load(name).contains(rule + "\r\n> \r\n" + rule), name)
        }
        XCTAssertTrue(box.hasSuffix("\u{1B}[2A\u{1B}[3G"))
    }

    func testDemoChannelEchoesAsOutputFrames() async {
        let store = DemoTerminalStore(loader: { _ in "$ " })
        let channel = DemoTerminalChannel(sessionId: "d-shell", store: store)
        var iterator = channel.open().makeAsyncIterator()
        let opened = await iterator.next()
        XCTAssertEqual(opened, .opened)
        channel.sendInput("pwd")
        let frame = await iterator.next()
        XCTAssertEqual(frame, .output("pwd", endSeq: 5))
        channel.close()
        let end = await iterator.next()
        XCTAssertNil(end)
    }

    func testDemoAcpServiceSeedsChatsMatchingLayout() async throws {
        let service = MockAcpService(demo: true)
        let chats = try await service.chats()
        XCTAssertEqual(Set(chats.map(\.chatId)), [DemoCatalog.liveChatId, DemoCatalog.doneChatId])
        XCTAssertTrue(chats.allSatisfy { $0.cwd?.hasPrefix(DemoCatalog.root) == true })
        let api = APIClient(baseURL: URL(string: DemoMode.address)!)
        let live = await MainActor.run { AcpEnvironment.live(api: api) }
        XCTAssertTrue(live is MockAcpService)
    }
}

/// 推送环境：开发签名 = sandbox，App Store / TestFlight（无描述文件）= production。
final class APNsEnvironmentTests: XCTestCase {
    private func provision(aps: String?) -> Data {
        let entitlements = aps.map { "<key>aps-environment</key><string>\($0)</string>" } ?? ""
        let plist = """
        <?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0"><dict><key>Name</key><string>iOS Team Provisioning Profile</string>
        <key>Entitlements</key><dict>\(entitlements)<key>get-task-allow</key><true/></dict></dict></plist>
        """
        // 模拟 CMS 外壳：前后都有二进制垃圾
        var data = Data([0x30, 0x82, 0x2B, 0x1F, 0x06, 0x09, 0x00, 0xFF])
        data.append(Data(plist.utf8))
        data.append(Data([0xA0, 0x82, 0x0E, 0x00, 0xFE]))
        return data
    }

    func testParsesApsEntitlementFromProvision() {
        XCTAssertEqual(APNsEnvironment.apsEntitlement(inProvision: provision(aps: "development")), "development")
        XCTAssertEqual(APNsEnvironment.apsEntitlement(inProvision: provision(aps: "production")), "production")
        XCTAssertNil(APNsEnvironment.apsEntitlement(inProvision: provision(aps: nil)))
        XCTAssertNil(APNsEnvironment.apsEntitlement(inProvision: Data([0x00, 0x01, 0x02])))
    }

    func testResolvesEnvironmentPerBuildType() {
        XCTAssertEqual(APNsEnvironment.resolve(provision: provision(aps: "development")), "sandbox")
        XCTAssertEqual(APNsEnvironment.resolve(provision: provision(aps: "production")), "production")
        XCTAssertEqual(APNsEnvironment.resolve(provision: nil), "production", "App Store / TestFlight 没有描述文件")
        XCTAssertEqual(APNsEnvironment.resolve(provision: provision(aps: nil)), "sandbox")
    }

    func testSimulatorReportsSandbox() {
        #if targetEnvironment(simulator)
        XCTAssertEqual(APNsEnvironment.current, "sandbox")
        #endif
    }
}
