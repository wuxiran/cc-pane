import XCTest
@testable import CCPanes

/// 「下拉加载更早的对话」端到端：桩掉 /api/agent-transcript（与 /api/launch-history/by-pty），走 pager + 表格。
final class TranscriptStubProtocol: URLProtocol, @unchecked Sendable {
    /// (beforeMessageId?) → (状态码, 响应体)
    nonisolated(unsafe) static var handler: (@Sendable (String?) -> (Int, Data))?
    nonisolated(unsafe) static var requests: [String?] = []
    /// /api/launch-history/by-pty 的响应（nil = 404）。
    nonisolated(unsafe) static var launchRecord: Data?
    nonisolated(unsafe) static var recordLookups = 0
    /// 最近一次请求的 JSON 体。
    nonisolated(unsafe) static var lastBody: Data?

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        if request.url?.path.contains("launch-history") == true {
            Self.recordLookups += 1
            let data = Self.launchRecord
            let response = HTTPURLResponse(url: request.url!, statusCode: data == nil ? 404 : 200,
                                           httpVersion: "HTTP/1.1", headerFields: nil)!
            client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: data ?? Data())
            client?.urlProtocolDidFinishLoading(self)
            return
        }
        var body = request.httpBody
        if body == nil, let stream = request.httpBodyStream {
            stream.open()
            var data = Data()
            var buffer = [UInt8](repeating: 0, count: 4096)
            while stream.hasBytesAvailable {
                let n = stream.read(&buffer, maxLength: buffer.count)
                if n <= 0 { break }
                data.append(buffer, count: n)
            }
            stream.close()
            body = data
        }
        Self.lastBody = body
        let json = body.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
        let before = json?["beforeMessageId"] as? String
        Self.requests.append(before)
        let (status, data) = Self.handler?(before) ?? (500, Data())
        let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1", headerFields: nil)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: data)
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

@MainActor
final class TranscriptPagerFlowTests: XCTestCase {
    private var dir: URL!

    override func setUp() {
        dir = FileManager.default.temporaryDirectory.appending(path: "pager-\(UUID().uuidString)")
        TranscriptStubProtocol.requests = []
        TranscriptStubProtocol.handler = nil
        TranscriptStubProtocol.launchRecord = nil
        TranscriptStubProtocol.recordLookups = 0
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: dir)
        TranscriptStubProtocol.handler = nil
    }

    nonisolated private static func page(_ ids: ClosedRange<Int>, hasEarlier: Bool) -> Data {
        let messages = ids.map { ["id": "m\($0)", "role": $0 % 2 == 0 ? "user" : "assistant", "text": "第 \($0) 条"] }
        var obj: [String: Any] = ["messages": messages, "truncated": hasEarlier, "hasEarlier": hasEarlier]
        if hasEarlier { obj["nextBeforeMessageId"] = "m\(ids.lowerBound)" }
        return try! JSONSerialization.data(withJSONObject: obj)
    }

    private func makePager(meta: SessionShareMeta = SessionShareMeta(resumeId: "abc", cliTool: "claude", cwd: "/p"),
                           pty: String? = nil) -> TranscriptPager {
        let api = APIClient(baseURL: URL(string: "http://127.0.0.1:1")!, protocolClasses: [TranscriptStubProtocol.self])
        let pager = TranscriptPager(api: api, store: TranscriptStore(directory: dir), ptySessionId: pty)
        pager.update(meta: meta)
        return pager
    }

    nonisolated private static func error(_ code: String) -> Data {
        try! JSONSerialization.data(withJSONObject: ["messages": [], "truncated": false, "errorCode": code,
                                                     "errorMessage": "x"])
    }

    func testNetworkFailureIsVisibleAndRetryable() async {
        TranscriptStubProtocol.handler = { _ in (502, Data("bad gateway".utf8)) }
        let pager = makePager()
        await pager.start()
        guard case .failed = pager.status else { return XCTFail("网络 / 电脑出错要显示出来，实际 \(pager.status)") }
        // 自动加载不再反复请求；点胶囊重试
        await pager.start()
        XCTAssertEqual(TranscriptStubProtocol.requests.count, 1)
        TranscriptStubProtocol.handler = { _ in (200, Self.page(1...3, hasEarlier: false)) }
        await pager.requestEarlier()
        XCTAssertEqual(TranscriptStubProtocol.requests.count, 2)
        XCTAssertEqual(pager.status, .end)
    }

    func testLoadEarlierFailureShowsReasonThenRetries() async {
        TranscriptStubProtocol.handler = { before in
            before == nil ? (200, Self.page(101...200, hasEarlier: true)) : (500, Data("boom".utf8))
        }
        let pager = makePager()
        await pager.start()
        await pager.requestEarlier()
        XCTAssertEqual(pager.status, .failed("boom"))
        TranscriptStubProtocol.handler = { _ in (200, Self.page(1...100, hasEarlier: false)) }
        await pager.requestEarlier()
        XCTAssertEqual(TranscriptStubProtocol.requests, [nil, "m101", "m101"])
        XCTAssertEqual(pager.status, .end)
    }

    func testTapLooksUpLaunchRecordWhenResumeIdMissing() async {
        TranscriptStubProtocol.launchRecord = try! JSONSerialization.data(withJSONObject: [
            "ptySessionId": "pty-1", "cliTool": "claude", "resumeSessionId": "abc", "launchCwd": "/p",
        ])
        TranscriptStubProtocol.handler = { _ in (200, Self.page(1...5, hasEarlier: false)) }
        let pager = makePager(meta: SessionShareMeta(), pty: "pty-1")
        await pager.start()
        XCTAssertEqual(pager.status, .idle, "自动加载缺信息时不发请求")
        XCTAssertEqual(TranscriptStubProtocol.recordLookups, 0)
        await pager.requestEarlier()
        XCTAssertEqual(TranscriptStubProtocol.recordLookups, 1)
        XCTAssertEqual(TranscriptStubProtocol.requests, [nil])
        XCTAssertEqual(pager.status, .end)
    }

    func testScrollingBackFillsMessagesThatArrivedWhilePageWasOpen() async {
        TranscriptStubProtocol.handler = { _ in (200, Self.page(1...5, hasEarlier: false)) }
        let pager = makePager()
        var rows: [ReflowLine] = []
        pager.onReplace = { rows = $0 }
        await pager.start()
        TranscriptStubProtocol.handler = { _ in (200, Self.page(1...8, hasEarlier: false)) }
        let now = Date.now
        await pager.refreshLatest(now: now)
        let text = rows.map(\.text.string)
        XCTAssertTrue(text.contains("第 7 条"), "页面开着期间新出的对话要补上")
        XCTAssertTrue(text.last?.contains("以下是终端当前画面") == true)
        XCTAssertEqual(TranscriptStubProtocol.requests.count, 2)
        // 连续滚动只取一次；没有新内容不重排
        await pager.refreshLatest(now: now.addingTimeInterval(1))
        XCTAssertEqual(TranscriptStubProtocol.requests.count, 2)
        rows = []
        await pager.refreshLatest(now: now.addingTimeInterval(10))
        XCTAssertEqual(TranscriptStubProtocol.requests.count, 3)
        XCTAssertTrue(rows.isEmpty)
    }

    /// 桩：一共 `total` 条，按 before 分页给。
    nonisolated private static func serve(_ total: Int) -> @Sendable (String?) -> (Int, Data) {
        { before in
            let last = before.map { Int($0.dropFirst())! - 1 } ?? total
            let first = max(1, last - 99)
            return (200, page(first...last, hasEarlier: first > 1))
        }
    }

    func testMoreThanOnePageOfNewMessagesJoinsTheCache() async {
        TranscriptStubProtocol.handler = Self.serve(150)
        let pager = makePager()
        var rows: [ReflowLine] = []
        pager.onReplace = { rows = $0 }
        await pager.start()
        await pager.requestEarlier() // 缓存 1...150
        TranscriptStubProtocol.requests = []
        TranscriptStubProtocol.handler = Self.serve(400)
        await pager.refreshLatest()
        XCTAssertEqual(TranscriptStubProtocol.requests, [nil, "m301", "m201"], "接上就停")
        let text = rows.map(\.text.string)
        for i in [1, 149, 151, 249, 399] { XCTAssertEqual(text.filter { $0 == "第 \(i) 条" }.count, 1, "第 \(i) 条") }
        XCTAssertEqual(pager.status, .end)
    }

    func testCatchUpFailureKeepsTheOldCache() async {
        TranscriptStubProtocol.handler = Self.serve(50)
        let pager = makePager()
        var rows: [ReflowLine] = []
        pager.onReplace = { rows = $0 }
        await pager.start()
        let serve = Self.serve(300)
        TranscriptStubProtocol.handler = { $0 == nil ? serve(nil) : (500, Data("boom".utf8)) }
        let now = Date.now
        await pager.refreshLatest(now: now)
        XCTAssertTrue(rows.contains { $0.text.string == "第 1 条" }, "补到一半失败不能丢旧的")
        XCTAssertFalse(rows.contains { $0.text.string == "第 299 条" })
        TranscriptStubProtocol.handler = serve
        await pager.refreshLatest(now: now.addingTimeInterval(10))
        for i in [1, 51, 299] { XCTAssertTrue(rows.contains { $0.text.string == "第 \(i) 条" }) }
    }

    func testCatchUpIsBounded() async {
        TranscriptStubProtocol.handler = Self.serve(50)
        let pager = makePager()
        await pager.start()
        TranscriptStubProtocol.requests = []
        TranscriptStubProtocol.handler = Self.serve(5_000)
        await pager.refreshLatest()
        XCTAssertEqual(TranscriptStubProtocol.requests.count, TranscriptPager.maxCatchUpPages)
        XCTAssertEqual(pager.status, .more, "接不上就从最新的重来，更早的仍可往前翻")
    }

    func testSwitchedConversationReloads() async {
        TranscriptStubProtocol.handler = { _ in (200, Self.page(1...5, hasEarlier: false)) }
        let pager = makePager()
        await pager.start()
        var rows: [ReflowLine] = []
        pager.onReplace = { rows = $0 }
        TranscriptStubProtocol.handler = { _ in (200, Self.page(21...22, hasEarlier: false)) }
        pager.update(meta: SessionShareMeta(resumeId: "next", cliTool: "claude", cwd: "/p"))
        await pager.refreshLatest()
        XCTAssertTrue(rows.contains { $0.text.string == "第 21 条" })
        XCTAssertFalse(rows.contains { $0.text.string == "第 1 条" })
    }

    func testFillingInKeepsReadingPosition() throws {
        func rows(_ count: Int, tail: String) -> [ReflowLine] {
            (0..<count).map { i in
                ReflowLine(id: -i - 1, text: NSAttributedString(string: "\(i) " + String(repeating: "长文字", count: i % 7 * 6)),
                           isRule: false)
            } + [ReflowLine(id: -9999, text: NSAttributedString(string: tail), isRule: false)]
        }
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 700))
        let view = ReflowTableView(frame: window.bounds)
        window.addSubview(view)
        window.isHidden = false
        view.layoutIfNeeded()
        view.setTranscript(rows(200, tail: "分隔"))
        view.apply((0..<50).map { ReflowLine(id: $0, text: NSAttributedString(string: "终端 \($0)"), isRule: false) })
        for row in [60, 150] {
            view.scrollTranscript(to: row)
            let before = try XCTUnwrap(view.topVisible)
            view.setTranscript(rows(200 + row, tail: "分隔"))
            let after = try XCTUnwrap(view.topVisible)
            XCTAssertEqual(after.text, before.text)
            XCTAssertEqual(after.offset, before.offset, accuracy: 1)
        }
    }

    func testCursorExpiredRefetchesLatest() async {
        TranscriptStubProtocol.handler = { before in
            before == nil ? (200, Self.page(101...200, hasEarlier: true)) : (200, Self.error("cursorExpired"))
        }
        let pager = makePager()
        var replaced = 0
        pager.onReplace = { _ in replaced += 1 }
        await pager.start()
        await pager.requestEarlier()
        XCTAssertEqual(TranscriptStubProtocol.requests, [nil, "m101", nil], "游标失效：丢缓存重取最新一页")
        XCTAssertEqual(pager.status, .more)
        XCTAssertGreaterThanOrEqual(replaced, 2)
    }

    func testStartThenLoadEarlierPrependsOlderPage() async {
        TranscriptStubProtocol.handler = { before in
            before == nil ? (200, Self.page(101...200, hasEarlier: true)) : (200, Self.page(1...100, hasEarlier: false))
        }
        let pager = makePager()
        var prepended: [ReflowLine] = []
        pager.onPrepend = { prepended = $0 }
        await pager.start()
        XCTAssertEqual(pager.status, .more)
        await pager.loadEarlier()
        XCTAssertEqual(TranscriptStubProtocol.requests, [nil, "m101"])
        XCTAssertFalse(prepended.isEmpty)
        XCTAssertEqual(pager.status, .end)
    }

    private func buttons(in view: UIView) -> [UIButton] {
        view.subviews.flatMap { ($0 as? UIButton).map { [$0] } ?? buttons(in: $0) }
    }

    /// 表格层面：点顶部胶囊 → 取最新一页之后往前翻。
    func testTapPillInTableLoadsEarlier() async throws {
        TranscriptStubProtocol.handler = { before in
            before == nil ? (200, Self.page(101...200, hasEarlier: true)) : (200, Self.page(1...100, hasEarlier: false))
        }
        let pager = makePager()
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 800))
        let view = ReflowTableView(frame: window.bounds)
        window.addSubview(view)
        window.makeKeyAndVisible()
        view.onReachTop = { [weak pager] in
            guard let pager else { return }
            Task { await pager.requestEarlier() }
        }
        pager.onPrepend = { [weak view] rows in view?.prependTranscript(rows) }
        pager.onReplace = { [weak view] rows in view?.setTranscript(rows) }
        pager.onStatus = { [weak view] status in view?.setTranscriptStatus(status) }
        view.setTranscriptStatus(pager.status)
        view.apply((0..<50).map { ReflowLine(id: $0, text: NSAttributedString(string: "line \($0)"), isRule: false) })
        await pager.start()
        view.layoutIfNeeded()
        let pill = try XCTUnwrap(buttons(in: view).first { $0.configuration?.title?.contains("更早的对话") == true })
        pill.sendActions(for: .touchUpInside)
        for _ in 0..<50 where TranscriptStubProtocol.requests.count < 2 { try await Task.sleep(for: .milliseconds(20)) }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(TranscriptStubProtocol.requests, [nil, "m101"])
    }
}
