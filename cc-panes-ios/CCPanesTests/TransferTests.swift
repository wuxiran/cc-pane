import XCTest
@testable import CCPanes

/// 桩：/api/transfers（列表 / ack）。`listStatus = 404` 模拟旧版电脑端。
final class TransferStubProtocol: URLProtocol, @unchecked Sendable {
    nonisolated(unsafe) static var list = #"{"transfers":[]}"#
    nonisolated(unsafe) static var listStatus = 200
    nonisolated(unsafe) static var requests: [String] = []

    static func reset() {
        list = #"{"transfers":[]}"#
        listStatus = 200
        requests = []
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        let path = request.url?.path ?? ""
        let method = request.httpMethod ?? "GET"
        Self.requests.append("\(method) \(path)")
        var status = 200
        var body = "null"
        if method == "GET", path == "/api/transfers" {
            status = Self.listStatus
            body = status == 200 ? Self.list : "Not Found"
        } else if method == "POST", path.hasSuffix("/ack") {
            body = #"{"ok":true}"#
        }
        let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1",
                                       headerFields: ["Content-Type": "application/json"])!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

@MainActor
final class RecordingTransport: TransferTransport {
    var downloads: [(URLRequest, TransferTaskTag)] = []
    var uploads: [(URLRequest, URL, TransferTaskTag)] = []
    var active: Set<String> = []

    func download(_ request: URLRequest, tag: TransferTaskTag, expectedBytes: Int64) { downloads.append((request, tag)) }
    func upload(_ request: URLRequest, fromFile: URL, tag: TransferTaskTag) { uploads.append((request, fromFile, tag)) }
    func activeTaskIds() async -> Set<String> { active }
}

private func makeRecord(_ id: String, direction: TransferRecord.Direction = .toPhone, delivered: Bool? = false,
                    createdAt: Int64 = 1_000, expiresAt: Int64? = nil, name: String = "report.pdf") -> TransferRecord {
    TransferRecord(id: id, direction: direction, fileName: name, size: 10, mimeType: nil, path: "/Users/x/\(name)",
                   note: nil, sender: "agent", senderLabel: "Claude Code · proj", targetDeviceId: nil, sourceDeviceId: nil,
                   createdAt: createdAt, expiresAt: expiresAt, delivered: delivered, sessionId: nil)
}

final class TransferNamingTests: XCTestCase {
    func testSanitizeStripsSeparatorsAndLeadingDots() {
        XCTAssertEqual(TransferNaming.sanitize("../a/b:c.pdf"), "_a_b_c.pdf")
        XCTAssertEqual(TransferNaming.sanitize("  .hidden.txt "), "hidden.txt")
        XCTAssertEqual(TransferNaming.sanitize(""), "文件")
        XCTAssertEqual(TransferNaming.sanitize("..."), "文件")
    }

    func testUniqueAppendsCounterBeforeExtension() {
        let taken: Set<String> = ["a.pdf", "a (2).pdf", "README"]
        XCTAssertEqual(TransferNaming.unique("a.pdf") { taken.contains($0) }, "a (3).pdf")
        XCTAssertEqual(TransferNaming.unique("README") { taken.contains($0) }, "README (2)")
        XCTAssertEqual(TransferNaming.unique("新文件.md") { taken.contains($0) }, "新文件.md")
    }

    func testPlaceMovesIntoComputerFolderWithDedupe() throws {
        let docs = FileManager.default.temporaryDirectory.appending(path: "transfer-docs-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: docs) }
        for i in 0..<2 {
            let tmp = FileManager.default.temporaryDirectory.appending(path: "dl-\(UUID().uuidString)")
            try Data("x\(i)".utf8).write(to: tmp)
            let path = try TransferCenter.place(tmp, documents: docs, folder: "Mac mini", fileName: "out.png")
            XCTAssertEqual(path, i == 0 ? "CC-Panes 收件箱/Mac mini/out.png" : "CC-Panes 收件箱/Mac mini/out (2).png")
            XCTAssertTrue(FileManager.default.fileExists(atPath: docs.appending(path: path).path))
        }
    }

    func testTaskTagRoundTripAndExtensionFormat() {
        let tag = TransferTaskTag(kind: .download, id: "t1", computerId: "c1", folder: "Mac", fileName: "a.pdf")
        XCTAssertEqual(TransferTaskTag(tag.encoded), tag)
        // 分享扩展手写的 taskDescription 必须能被 App 认出
        let ext = TransferTaskTag(#"{"kind":"upload","id":"abc","computerId":"","fileName":""}"#)
        XCTAssertEqual(ext?.kind, .upload)
        XCTAssertEqual(ext?.id, "abc")
        XCTAssertNil(TransferTaskTag("garbage"))
    }
}

final class TransferContractTests: XCTestCase {
    func testDecodesContractJSON() throws {
        let json = #"""
        {"transfers":[{"id":"u1","direction":"toPhone","fileName":"report.pdf","size":12345,
          "mimeType":"application/pdf","path":"/Users/x/proj/report.pdf","note":"给你",
          "sender":"agent","senderLabel":"Claude Code · proj","targetDeviceId":null,"sourceDeviceId":null,
          "createdAt":1733500000000,"expiresAt":1734100000000,"delivered":false}]}
        """#
        let list = try JSONDecoder().decode(TransferListResponse.self, from: Data(json.utf8))
        XCTAssertEqual(list.transfers.count, 1)
        XCTAssertEqual(list.transfers[0].direction, .toPhone)
        XCTAssertEqual(list.transfers[0].note, "给你")
        XCTAssertFalse(list.transfers[0].isExpired(nowMs: 1_733_500_000_001))
        XCTAssertTrue(list.transfers[0].isExpired(nowMs: 1_734_100_000_000))
    }

    func testPlannerFiltersDeliveredExpiredKnownAndUploads() {
        let remote = [
            makeRecord("new2", createdAt: 3),
            makeRecord("new1", createdAt: 2),
            makeRecord("done", delivered: true),
            makeRecord("old", expiresAt: 500),
            makeRecord("known"),
            makeRecord("up", direction: .toComputer),
        ]
        let plan = InboxPlanner.toDownload(remote, known: ["known"], nowMs: 1_000)
        XCTAssertEqual(plan.map(\.id), ["new1", "new2"], "按时间先后下载")
    }

    func testUploadRequestShape() {
        let request = TransferUpload.request(baseURL: URL(string: "http://192.168.1.10:18080")!, token: "ccp_dev_x",
                                             fileName: "照片 1.heic", sessionId: "pty-1")
        XCTAssertEqual(request.httpMethod, "PUT")
        let components = URLComponents(url: request.url!, resolvingAgainstBaseURL: false)!
        XCTAssertEqual(components.path, "/api/transfers/upload")
        XCTAssertEqual(components.queryItems, [URLQueryItem(name: "fileName", value: "照片 1.heic"),
                                               URLQueryItem(name: "sessionId", value: "pty-1")])
        XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer ccp_dev_x")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Content-Type"), "application/octet-stream")
        XCTAssertNil(request.httpBody, "请求体由 uploadTask(fromFile:) 流式提供")

        let api = APIClient(baseURL: URL(string: "http://10.0.0.2:18080")!, token: "ccp_dev_y")
        XCTAssertEqual(api.transferUploadRequest(fileName: "a.txt").value(forHTTPHeaderField: "Authorization"), "Bearer ccp_dev_y")
        XCTAssertEqual(api.transferContentRequest("t9").url?.path, "/api/transfers/t9/content")
    }

    func testUploadResponseMapping() {
        let ok = TransferUpload.parse(status: 200, data: Data(#"{"id":"s1","direction":"toComputer","fileName":"a.txt","size":3,"path":"/Users/x/.cc-panes/uploads/a.txt","createdAt":1}"#.utf8))
        XCTAssertEqual(try ok.get().path, "/Users/x/.cc-panes/uploads/a.txt")
        XCTAssertEqual(TransferUpload.parse(status: 404, data: Data()), .failure(.unsupported))
        XCTAssertEqual(TransferUpload.parse(status: 413, data: Data()), .failure(.tooLarge))
        XCTAssertEqual(TransferUpload.parse(status: 401, data: Data()), .failure(.unauthorized))
        XCTAssertEqual(TransferUpload.parse(status: 500, data: Data("boom".utf8)), .failure(.server(500, "boom")))
    }
}

@MainActor
final class TransferCenterTests: XCTestCase {
    private var dir: URL!

    override func setUp() async throws {
        TransferStubProtocol.reset()
        dir = FileManager.default.temporaryDirectory.appending(path: "transfer-center-\(UUID().uuidString)")
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private func makeCenter(_ transport: RecordingTransport) -> TransferCenter {
        TransferCenter(storeURL: dir.appending(path: "state.json"), documents: dir.appending(path: "Documents"),
                       transport: transport)
    }

    private func target() -> TransferTarget {
        TransferTarget(computerId: "c1", name: "Mac mini",
                       api: APIClient(baseURL: URL(string: "http://192.168.1.10:18080")!, token: "ccp_dev_t",
                                      protocolClasses: [TransferStubProtocol.self]))
    }

    func testPollDownloadsNewItemsThenAcksAfterSave() async throws {
        TransferStubProtocol.list = #"""
        {"transfers":[
          {"id":"a","direction":"toPhone","fileName":"a.pdf","size":3,"createdAt":1,"delivered":false},
          {"id":"b","direction":"toPhone","fileName":"b.pdf","size":3,"createdAt":2,"delivered":true}
        ]}
        """#
        let transport = RecordingTransport()
        let center = makeCenter(transport)
        await center.poll([target()])
        XCTAssertEqual(transport.downloads.map(\.1.id), ["a"])
        XCTAssertEqual(transport.downloads.first?.1.folder, "Mac mini")
        XCTAssertEqual(transport.downloads.first?.0.value(forHTTPHeaderField: "Authorization"), "Bearer ccp_dev_t")
        XCTAssertEqual(center.received.first?.state, .running)

        // 第二轮：已在下载的不重复
        await center.poll([target()])
        XCTAssertEqual(transport.downloads.count, 1)

        center.downloadFinished("a", .saved(relativePath: "CC-Panes 收件箱/Mac mini/a.pdf"))
        XCTAssertEqual(center.received.first?.state, .done)
        XCTAssertEqual(center.unseenCount, 1)
        for _ in 0..<50 where center.received.first?.acked != true { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(center.received.first?.acked == true)
        XCTAssertTrue(TransferStubProtocol.requests.contains("POST /api/transfers/a/ack"))

        center.markAllSeen()
        XCTAssertEqual(center.unseenCount, 0)

        // 落盘后重建：状态还在
        let reloaded = makeCenter(RecordingTransport())
        XCTAssertEqual(reloaded.received.first?.state, .done)
        XCTAssertEqual(reloaded.received.first?.acked, true)
    }

    func testOldDesktopIsMarkedUnsupported() async {
        TransferStubProtocol.listStatus = 404
        let transport = RecordingTransport()
        let center = makeCenter(transport)
        await center.poll([target()])
        XCTAssertEqual(center.unsupported, ["c1"])
        XCTAssertTrue(transport.downloads.isEmpty)
        XCTAssertThrowsError(try center.send(file: URL(fileURLWithPath: "/dev/null"), to: "c1"))

        TransferStubProtocol.listStatus = 200
        await center.poll([target()])
        XCTAssertTrue(center.unsupported.isEmpty, "升级后恢复")
    }

    func testGoneAndFailedDownloads() async {
        TransferStubProtocol.list = #"""
        {"transfers":[
          {"id":"x","direction":"toPhone","fileName":"x.bin","size":3,"createdAt":1},
          {"id":"y","direction":"toPhone","fileName":"y.bin","size":3,"createdAt":2}
        ]}
        """#
        let transport = RecordingTransport()
        let center = makeCenter(transport)
        await center.poll([target()])
        center.downloadFinished("x", .http(410))
        center.downloadFinished("y", .failed("超时"))
        XCTAssertEqual(center.items.first { $0.id == "x" }?.state, .expired)
        XCTAssertEqual(center.items.first { $0.id == "y" }?.state, .failed("超时"))
        center.retry("y")
        XCTAssertNil(center.items.first { $0.id == "y" })
    }

    func testSendStagesCopyAndUploads() async throws {
        let transport = RecordingTransport()
        let center = makeCenter(transport)
        await center.poll([target()]) // 记住 c1 的客户端
        let source = dir.appending(path: "src/note.txt")
        try FileManager.default.createDirectory(at: source.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("hello".utf8).write(to: source)
        try center.send(file: source, to: "c1")
        let upload = try XCTUnwrap(transport.uploads.first)
        XCTAssertEqual(upload.0.httpMethod, "PUT")
        XCTAssertEqual(upload.0.value(forHTTPHeaderField: "Authorization"), "Bearer ccp_dev_t")
        XCTAssertTrue(upload.1.path.hasPrefix(center.outboxDirectory.path), "上传的是待发副本")
        XCTAssertEqual(center.sent.first?.size, 5)

        let saved = TransferRecord(id: "srv1", direction: .toComputer, fileName: "note.txt", size: 5, path: "/Users/x/.cc-panes/uploads/note.txt", createdAt: 1)
        center.uploadFinished(upload.2.id, .success(saved))
        XCTAssertEqual(center.sent.first?.state, .done)
        XCTAssertEqual(center.sent.first?.remotePath, "/Users/x/.cc-panes/uploads/note.txt")
        XCTAssertFalse(FileManager.default.fileExists(atPath: upload.1.path), "传完删掉副本")
    }

    func testActivateFailsOrphanedRunningDownloads() async {
        TransferStubProtocol.list = #"{"transfers":[{"id":"z","direction":"toPhone","fileName":"z","size":1,"createdAt":1}]}"#
        let transport = RecordingTransport()
        let center = makeCenter(transport)
        await center.poll([target()])
        let relaunched = makeCenter(RecordingTransport())
        await relaunched.activate()
        guard case .failed = relaunched.items.first?.state else { return XCTFail("应标为中断") }
    }
}

final class SharedMirrorTests: XCTestCase {
    func testMirrorsComputersAndTokensAndCleansRemoved() throws {
        let blobs = MemoryBlobStore()
        let tokens = MemorySecretStore(["c1": "ccp_dev_1"])
        let mirror = MemorySecretStore()
        let sync = SharedMirror(vault: TokenVault(store: tokens), mirror: mirror, blobs: blobs)
        var paired = Computer(id: "c1", name: "Mac", addresses: ["http://100.64.0.3:18080", "http://192.168.1.5:18080"],
                              tokenAccount: "c1", lastAddress: "http://100.64.0.3:18080")
        paired.hostname = "mac"
        let open = Computer(id: "c2", name: "NAS", addresses: ["http://192.168.1.9:18080"])
        let demo = DemoMode.makeComputer()

        sync.sync(computers: [paired, open, demo], names: ["c1": "Mac · 开发版"], online: ["c1"], unsupported: ["c2"])
        let shared = SharedComputerStore.load(blobs)
        XCTAssertEqual(shared.map(\.id), ["c1", "c2"], "演示电脑不进扩展")
        XCTAssertEqual(shared[0].name, "Mac · 开发版")
        XCTAssertEqual(shared[0].addresses.first, "http://100.64.0.3:18080", "最近连通的地址先试")
        XCTAssertTrue(shared[0].online)
        XCTAssertFalse(shared[1].supportsTransfer)
        XCTAssertEqual(mirror.all, ["c1": "ccp_dev_1"])
        XCTAssertEqual(tokens.all, ["c1": "ccp_dev_1"], "App 自己的钥匙串条目原样保留")

        // 换令牌（重新配对）→ 镜像跟上；删电脑 → 镜像清掉
        try tokens.write("ccp_dev_2", account: "c1")
        sync.sync(computers: [paired], names: [:], online: [], unsupported: [])
        XCTAssertEqual(mirror.all, ["c1": "ccp_dev_2"])
        sync.sync(computers: [open], names: [:], online: [], unsupported: [])
        XCTAssertEqual(mirror.all, [:])
        XCTAssertEqual(SharedComputerStore.load(blobs).map(\.id), ["c2"])
    }

    func testSharedSentStoreDrainAndCap() {
        let blobs = MemoryBlobStore()
        let items = (0..<60).map {
            SharedSentItem(id: "\($0)", computerId: "c1", computerName: "Mac", fileName: "a", size: 1, date: .now,
                           remotePath: "/x/a", error: nil)
        }
        SharedSentStore.append(items, store: blobs)
        XCTAssertEqual(SharedSentStore.load(blobs).count, SharedSentStore.limit)
        let drained = SharedSentStore.drain(blobs)
        XCTAssertEqual(drained.last?.id, "59")
        XCTAssertTrue(SharedSentStore.load(blobs).isEmpty)
    }

    func testTeamPrefixDetection() {
        XCTAssertTrue(SharedKeychain.hasTeamPrefix("SFBC2CUFZD.com.ccpanes.shared"))
        XCTAssertFalse(SharedKeychain.hasTeamPrefix("com.ccpanes.shared"), "未签名构建前缀为空")
        XCTAssertFalse(SharedKeychain.hasTeamPrefix(".com.ccpanes.shared"))
    }
}

@MainActor
final class SharedSentMergeTests: XCTestCase {
    func testExtensionSendsMergeIntoSentList() {
        let dir = FileManager.default.temporaryDirectory.appending(path: "merge-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let center = TransferCenter(storeURL: dir.appending(path: "s.json"), documents: dir, transport: RecordingTransport())
        let blobs = MemoryBlobStore()
        SharedSentStore.append([
            SharedSentItem(id: "e1", computerId: "c1", computerName: "Mac", fileName: "ok.png", size: 9, date: .now,
                           remotePath: "/Users/x/.cc-panes/uploads/ok.png", error: nil),
            SharedSentItem(id: "e2", computerId: "c1", computerName: "Mac", fileName: "bad.mov", size: 9, date: .now,
                           remotePath: nil, error: "文件太大"),
        ], store: blobs)
        center.mergeSharedSent(blobs)
        XCTAssertEqual(center.items.first { $0.id == "e1" }?.state, .done)
        XCTAssertEqual(center.items.first { $0.id == "e1" }?.remotePath, "/Users/x/.cc-panes/uploads/ok.png")
        XCTAssertEqual(center.items.first { $0.id == "e2" }?.state, .failed("文件太大"))
        center.mergeSharedSent(blobs)
        XCTAssertEqual(center.sent.count, 2, "取走后不重复并入")
    }
}
