import XCTest
@testable import CCPanes

/// 复制格式与桌面终端右键「复制 ▸」一致（terminalSessionShare.ts）。
final class SessionShareTests: XCTestCase {
    private let meta = SessionShareMeta(tabId: "tab-1", resumeId: "abc-123", cliTool: "claude",
                                        cwd: "/Users/me/it's here", projectPath: "/Users/me/proj",
                                        workspaceName: "ws")

    func testResumeCommandQuotesCwd() {
        XCTAssertEqual(SessionShare.resumeCommand(meta), "cd '/Users/me/it'\\''s here' && claude --resume abc-123")
        var codex = meta
        codex.cliTool = "codex"
        codex.cwd = nil
        XCTAssertEqual(SessionShare.resumeCommand(codex), "codex resume abc-123")
    }

    func testUnsafeOrUnknownResumeIsNotShared() {
        var m = meta
        m.resumeId = "new"
        XCTAssertNil(SessionShare.resumeCommand(m))
        m.resumeId = "abc; rm -rf /"
        XCTAssertNil(SessionShare.resumeCommand(m))
        m.resumeId = "abc"
        m.cliTool = "gemini"
        XCTAssertNil(SessionShare.resumeCommand(m))
        XCTAssertNil(SessionShare.deepLink(m))
    }

    func testDeepLinkUsesProjectPath() throws {
        let link = try XCTUnwrap(SessionShare.deepLink(meta))
        let components = try XCTUnwrap(URLComponents(string: link))
        XCTAssertEqual(components.scheme, "ccpanes")
        XCTAssertEqual(components.host, "v1")
        XCTAssertEqual(components.path, "/session")
        XCTAssertEqual(components.queryItems?.first { $0.name == "project" }?.value, "/Users/me/proj")
        XCTAssertEqual(components.queryItems?.first { $0.name == "id" }?.value, "abc-123")
    }

    func testInfoJSONIsValidAndWhitelisted() throws {
        let json = SessionShare.infoJSON(meta, ptySessionId: "pty-1")
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
        XCTAssertEqual(object["ptySessionId"] as? String, "pty-1")
        XCTAssertEqual(object["cwd"] as? String, "/Users/me/it's here")
        XCTAssertEqual(object["tabId"] as? String, "tab-1")
        XCTAssertEqual(object["runtime"] as? String, "local")
        XCTAssertTrue(object["providerId"] == nil)
    }

    func testLaunchRecordFillsOnlyMissingFields() {
        let record = LaunchRecord(projectPath: "/p", ptySessionId: "pty", cliTool: "codex",
                                  resumeSessionId: "r-9", launchCwd: "/p/wt")
        let filled = SessionShareMeta(tabId: "tab-2", cliTool: "claude").filled(from: record)
        XCTAssertEqual(filled.resumeId, "r-9")
        XCTAssertEqual(filled.cliTool, "claude")
        XCTAssertEqual(filled.cwd, "/p/wt")
        XCTAssertEqual(filled.tabId, "tab-2")
    }

    func testImageIsDownscaledToMaxSide() throws {
        let big = UIGraphicsImageRenderer(size: CGSize(width: 4000, height: 1000),
                                          format: { let f = UIGraphicsImageRendererFormat.default(); f.scale = 1; return f }())
            .image { ctx in UIColor.red.setFill(); ctx.fill(CGRect(x: 0, y: 0, width: 4000, height: 1000)) }
        let data = try XCTUnwrap(ImageAttachment.jpeg(big))
        let decoded = try XCTUnwrap(UIImage(data: data))
        XCTAssertEqual(decoded.size.width * decoded.scale, 2048)
        XCTAssertEqual(decoded.size.height * decoded.scale, 512)
    }
}
