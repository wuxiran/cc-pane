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
        let summary = "This session is being continued from a previous conversation that ran out of context. The summary below…"
        XCTAssertEqual(TranscriptRender.text(message("user", summary))?.string, "────── 上下文已压缩 ──────", "压缩摘要不当成用户说的话")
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
        pager.update(meta: SessionShareMeta(resumeId: "abc", cliTool: "none"))
        await pager.requestEarlier()
        XCTAssertEqual(pager.status, .unavailable("这个会话没有对话记录可加载"))
    }

    func testAutoStartWaitsQuietlyForCliTool() async {
        let pager = TranscriptPager(api: APIClient(baseURL: URL(string: "http://127.0.0.1:1")!))
        pager.update(meta: SessionShareMeta(resumeId: "abc"))
        await pager.start()
        XCTAssertEqual(pager.status, .idle, "自动加载时还不知道 CLI：不判「没有对话记录」，也不报错")
    }

    func testTapWithoutResumeIdShowsReasonInsteadOfDoingNothing() async {
        let pager = TranscriptPager(api: APIClient(baseURL: URL(string: "http://127.0.0.1:1")!))
        pager.update(meta: SessionShareMeta(cliTool: "claude"))
        await pager.requestEarlier()
        guard case .failed(let reason) = pager.status else { return XCTFail("应显示原因，实际 \(pager.status)") }
        XCTAssertTrue(reason.contains("对话 id"))
        XCTAssertTrue(pager.status.actionable, "失败可点重试")
    }

    func testMetaUpdateKeepsKnownFields() {
        let pager = TranscriptPager(api: APIClient(baseURL: URL(string: "http://127.0.0.1:1")!))
        pager.update(meta: SessionShareMeta(resumeId: "abc", cliTool: "claude", cwd: "/p"))
        pager.update(meta: SessionShareMeta(cwd: "/q"))
        XCTAssertEqual(pager.meta.resumeId, "abc", "新信息没有的字段不冲掉已知的")
        XCTAssertEqual(pager.meta.cwd, "/q")
        XCTAssertEqual(pager.resolveTarget(), .ready(cli: "claude", resumeId: "abc"))
    }

    func testStatusActionable() {
        XCTAssertTrue(TranscriptPager.Status.idle.actionable)
        XCTAssertTrue(TranscriptPager.Status.more.actionable)
        XCTAssertTrue(TranscriptPager.Status.failed("x").actionable)
        XCTAssertFalse(TranscriptPager.Status.loading.actionable)
        XCTAssertFalse(TranscriptPager.Status.end.actionable)
        XCTAssertFalse(TranscriptPager.Status.unavailable("x").actionable)
    }

    func testErrorCodesMapToVisibleStates() {
        guard case .failed(let notFound) = TranscriptPager.failure("notFound", nil) else { return XCTFail() }
        XCTAssertTrue(notFound.contains("没找到这个会话的对话记录"), "可能只是新会话还没写记录：可重试而不是永久不可用")
        XCTAssertEqual(TranscriptPager.failure("unsupportedCli", nil), .unavailable("这个会话没有对话记录可加载"))
        XCTAssertEqual(TranscriptPager.failure("ioError", "读不了"), .failed("读不了"))
        XCTAssertEqual(TranscriptPager.describe(APIError.network("timeout")), "连不上电脑，检查网络后再试")
    }
}
