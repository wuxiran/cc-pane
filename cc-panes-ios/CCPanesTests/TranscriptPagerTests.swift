import XCTest
@testable import CCPanes

/// 往上划按需加载对话记录：渲染规则与不该发请求的情况。
@MainActor
final class TranscriptPagerTests: XCTestCase {
    private func message(_ role: String, _ text: String, tool: String? = nil) -> TranscriptMessage {
        TranscriptMessage(id: UUID().uuidString, role: role, text: text, toolName: tool, timestampMs: nil)
    }

    func testRenderingByRole() {
        XCTAssertEqual(TranscriptRender.text(message("user", "  修一下登录  "))?.string, "› 修一下登录")
        XCTAssertEqual(TranscriptRender.text(message("assistant", "好的"))?.string, "好的")
        XCTAssertNil(TranscriptRender.text(message("reasoning", "想一想")), "推理不显示")
        XCTAssertNil(TranscriptRender.text(message("assistant", "   ")), "空回复不占行")
        let long = String(repeating: "x", count: 300) + "\n第二行"
        let tool = TranscriptRender.text(message("tool", long, tool: "Bash"))?.string ?? ""
        XCTAssertTrue(tool.hasPrefix("⎿ Bash  "))
        XCTAssertFalse(tool.contains("第二行"), "工具输出只留第一行")
        XCTAssertTrue(tool.hasSuffix("…"))
    }

    func testShellSessionsHaveNoTranscript() async {
        let pager = TranscriptPager(api: APIClient(baseURL: URL(string: "http://127.0.0.1:1")!))
        pager.meta = SessionShareMeta(resumeId: "abc", cliTool: "none")
        await pager.loadEarlier()
        XCTAssertEqual(pager.status, .unavailable("这个会话没有对话记录可加载"))
    }

    func testWaitsForCliToolBeforeDeciding() async {
        let pager = TranscriptPager(api: APIClient(baseURL: URL(string: "http://127.0.0.1:1")!))
        pager.meta = SessionShareMeta(resumeId: "abc")
        await pager.loadEarlier()
        XCTAssertEqual(pager.status, .more, "还不知道是哪个 CLI：不能判成「没有对话记录」")
    }

    func testWaitsForResumeIdBeforeRequesting() async {
        let pager = TranscriptPager(api: APIClient(baseURL: URL(string: "http://127.0.0.1:1")!))
        pager.meta = SessionShareMeta(cliTool: "claude")
        await pager.loadEarlier()
        XCTAssertEqual(pager.status, .more, "续接 id 还没补齐：先不发请求，下次划到顶再试")
    }
}
