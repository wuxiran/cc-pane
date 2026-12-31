import XCTest
@testable import CCPanes

final class ResumePlanTests: XCTestCase {
    private func record(_ pty: String, _ resume: String?, _ at: String, profile: String? = nil, cli: String = "claude",
                        cwd: String = "/work/app") -> LaunchRecord {
        LaunchRecord(projectPath: cwd, ptySessionId: pty, cliTool: cli, launchedAt: at, resumeSessionId: resume,
                     launchProfileId: profile)
    }

    private func entry(_ id: String, root: String, mtime: String = "2026-12-05T00:00:00Z") -> SessionIndexEntry {
        SessionIndexEntry(sessionId: id, cliTool: "claude", cwd: "/work/app",
                          mtimeMs: Int64(ResumePlan.date(mtime)!.timeIntervalSince1970 * 1000),
                          filePath: "\(root)/projects/-work-app/\(id).jsonl")
    }

    func testIndexDecodesTheTranscriptPath() throws {
        let json = #"{"sessionId":"a","cliTool":"claude","filePath":"/home/me/.one/projects/-p/a.jsonl"}"#
        let entry = try JSONDecoder().decode(SessionIndexEntry.self, from: Data(json.utf8))
        XCTAssertEqual(ResumePlan.clientRoot(entry.filePath), "/home/me/.one")
        XCTAssertEqual(ResumePlan.clientRoot(#"C:\Users\me\.one\projects\p\a.jsonl"#), "C:/Users/me/.one")
        XCTAssertNil(ResumePlan.clientRoot("/home/me/.other/sessions/a.jsonl"))
        XCTAssertNil(ResumePlan.clientRoot(nil))
    }

    func testProfileIsInferredFromTheSameDataDirectory() {
        let index = [entry("lost", root: "/one"), entry("a", root: "/one"), entry("b", root: "/one"),
                     entry("c", root: "/two"), entry("d", root: "/one")]
        let history = [record("1", "a", "2026-12-01T00:00:00Z", profile: "old"),
                       record("2", "b", "2026-12-02T00:00:00Z", profile: "right"),
                       record("3", "c", "2026-12-03T00:00:00Z", profile: "other-client"),
                       record("4", "d", "2026-12-04T00:00:00Z", profile: "deleted"),
                       record("5", "lost", "2026-12-05T00:00:00Z")]
        func infer(_ id: String) -> String? {
            ResumePlan.inferredProfile(of: id, cli: "claude", history: history, index: index,
                                       profiles: ["old", "right", "other-client"])
        }
        XCTAssertEqual(infer("lost"), "right")
        XCTAssertNil(infer("not-indexed"))
    }

    func testOnlyUnidentifiedLiveTerminalsOfThePlaceAreAskedAbout() {
        let index = [entry("conv", root: "/one", mtime: "2026-12-05T10:00:00Z")]
        let history = [record("maybe", nil, "2026-12-05T09:59:00.457212+00:00"),
                       record("dead", nil, "2026-12-05T09:00:00Z"),
                       record("known", "other", "2026-12-05T09:00:00Z"),
                       record("later", nil, "2026-12-05T10:01:00Z"),
                       record("elsewhere", nil, "2026-12-05T09:00:00Z", cwd: "/work/other"),
                       record("codex", nil, "2026-12-05T09:00:00Z", cli: "codex")]
        let alive: Set = ["maybe", "known", "later", "elsewhere", "codex"]
        let found = ResumePlan.possiblyRunning("conv", cli: "claude", cwd: "/work/app/", history: history,
                                               index: index, alive: alive)
        XCTAssertEqual(found.map(\.sessionId), ["maybe"])
        XCTAssertNotNil(found.first?.startedAt)
        // 不知道对话什么时候更新过：宁可多问
        let unsure = ResumePlan.possiblyRunning("unknown", cli: "claude", cwd: "/work/app", history: history,
                                                index: index, alive: alive)
        XCTAssertEqual(unsure.map(\.sessionId), ["later", "maybe"])
    }

    func testReadsTheMissingConversationMessage() {
        let id = "11111111-2222-3333-4444-555555555555"
        XCTAssertEqual(ResumePlan.missingConversation(in: ["", "No conversation found with session ID:", id]), id)
        XCTAssertEqual(ResumePlan.missingConversation(in: ["No conversation found"]), "")
        XCTAssertNil(ResumePlan.missingConversation(in: ["done", "$ "]))
    }
}

/// 整条续接：旧版电脑端没认出活终端时先问，续接时带上推断出的配置。
@MainActor
final class ResumeLaunchTests: XCTestCase {
    private func model() -> MirrorModel {
        ResumePlanStubProtocol.created = []
        return MirrorModel(api: APIClient(baseURL: URL(string: "http://192.168.1.2:18080")!,
                                          protocolClasses: [ResumePlanStubProtocol.self]), mock: false)
    }

    func testOpensTheRunningTerminalWhenTheUserSaysSo() async throws {
        let model = model()
        var asked: [String] = []
        model.askRunning = { asked = $0.map(\.sessionId); return asked.first }
        let id = try await model.launch(LaunchRequest(cwd: "/work/app", workspaceName: nil), tool: .claude, resumeId: "conv")
        XCTAssertEqual(asked, ["live"])
        XCTAssertEqual(id, "live")
        XCTAssertTrue(ResumePlanStubProtocol.created.isEmpty, "没有再续接一份")
    }

    func testResumesAnywayWithTheInferredProfile() async throws {
        let model = model()
        model.askRunning = { _ in nil }
        let id = try await model.launch(LaunchRequest(cwd: "/work/app", workspaceName: nil), tool: .claude, resumeId: "conv")
        XCTAssertEqual(id, "new")
        XCTAssertEqual(ResumePlanStubProtocol.created.map { $0["launchProfileId"] as? String }, ["right"])
    }
}

final class ResumePlanStubProtocol: URLProtocol, @unchecked Sendable {
    nonisolated(unsafe) static var created: [[String: Any]] = []

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func stopLoading() {}

    override func startLoading() {
        let body: String? = switch (request.httpMethod ?? "GET", request.url?.path ?? "") {
        case ("GET", "/api/sessions/live-by-resume"): #"{"sessionId":null}"#
        case ("GET", "/api/sessions"): #"[{"sessionId":"live","status":"idle"}]"#
        case ("GET", "/api/launch-profiles"): #"[{"id":"right","name":"R"}]"#
        case ("GET", "/api/launch-history"):
            #"""
            [{"ptySessionId":"live","cliTool":"claude","projectPath":"/work/app","launchedAt":"2026-12-05T09:00:00+00:00"},
             {"ptySessionId":"gone","cliTool":"claude","projectPath":"/x","launchedAt":"2026-12-04T09:00:00+00:00",
              "resumeSessionId":"other","launchProfileId":"right"}]
            """#
        case ("GET", "/api/session-index"):
            #"""
            [{"sessionId":"conv","cliTool":"claude","mtimeMs":1796465000000,"filePath":"/one/projects/a/conv.jsonl"},
             {"sessionId":"other","cliTool":"claude","mtimeMs":1,"filePath":"/one/projects/x/other.jsonl"}]
            """#
        case ("POST", "/api/sessions"): #"{"sessionId":"new"}"#
        default: nil
        }
        if request.httpMethod == "POST", request.url?.path == "/api/sessions" { Self.created.append(Self.json(request)) }
        let response = HTTPURLResponse(url: request.url!, statusCode: body == nil ? 404 : 200,
                                       httpVersion: "HTTP/1.1", headerFields: nil)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data((body ?? "").utf8))
        client?.urlProtocolDidFinishLoading(self)
    }

    private static func json(_ request: URLRequest) -> [String: Any] {
        guard let stream = request.httpBodyStream else {
            return request.httpBody.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
        }
        stream.open()
        defer { stream.close() }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        while true {
            let n = stream.read(&buffer, maxLength: buffer.count)
            if n <= 0 { break }
            data.append(buffer, count: n)
        }
        return (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
    }
}
