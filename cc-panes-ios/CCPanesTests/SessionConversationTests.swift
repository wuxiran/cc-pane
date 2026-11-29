import XCTest
@testable import CCPanes

/// 按调用顺序回放预置响应，并记录请求参数。
@MainActor
private final class ScriptedSource: ConversationSource {
    var responses: [SessionConversationDTO]
    var requests: [(after: String?, since: String?)] = []
    var writes: [String] = []

    init(_ responses: [SessionConversationDTO]) { self.responses = responses }

    func conversation(_ sessionId: String, limit: Int, before: String?, after: String?,
                      since: String?) async throws -> SessionConversationDTO {
        requests.append((after, since))
        return responses.isEmpty ? SessionConversationDTO(supported: true, unchanged: true) : responses.removeFirst()
    }
    func submit(_ sessionId: String, text: String) async throws {}
    func write(_ sessionId: String, data: String) async throws { writes.append(data) }
}

private func msg(_ id: String, _ role: String, _ text: String, tool: String? = nil) -> TranscriptMessageDTO {
    TranscriptMessageDTO(id: id, role: role, text: text, toolName: tool)
}

@MainActor
final class SessionConversationTests: XCTestCase {
    func testMapperPairsToolResultWithCall() {
        let items = TranscriptMapper.items([
            msg("u", "user", "hi"),
            msg("t", "tool", #"{"command":"ls -la"}"#, tool: "Bash"),
            msg("r", "tool", "total 0"),
            msg("a", "assistant", "done"),
        ])
        XCTAssertEqual(items.count, 3)
        guard case .toolCall(let call) = items[1].kind else { return XCTFail("tool card") }
        XCTAssertEqual(call.title, "Bash · ls -la")
        XCTAssertEqual(call.kind, "execute")
        XCTAssertEqual(call.status, "completed")
        XCTAssertEqual(call.renderedContent.count, 2)
    }

    func testIncrementalPollingAppendsAndReloadsOnExpiredCursor() async {
        let source = ScriptedSource([
            SessionConversationDTO(supported: true, cliTool: "claude", status: "thinking", revision: "r1",
                                   messages: [msg("u1", "user", "hi")]),
            SessionConversationDTO(supported: true, status: "waitingInput", revision: "r1", unchanged: true,
                                   pendingPrompt: PendingPromptDTO(text: "Proceed?", options: [.init(key: "1", label: "Yes")])),
            SessionConversationDTO(supported: true, status: "idle", revision: "r2",
                                   messages: [msg("a1", "assistant", "ok")]),
            SessionConversationDTO(supported: true, errorCode: "cursorExpired"),
            SessionConversationDTO(supported: true, status: "idle", revision: "r3",
                                   messages: [msg("n1", "user", "fresh")]),
        ])
        let model = SessionConversationModel(sessionId: "s", source: source, canWrite: true)

        await model.refresh()
        XCTAssertEqual(model.availability, .available)
        XCTAssertEqual(model.messages.map(\.id), ["u1"])

        await model.refresh()
        XCTAssertEqual(source.requests[1].after, "u1")
        XCTAssertEqual(source.requests[1].since, "r1")
        XCTAssertTrue(model.isWaitingInput)
        XCTAssertEqual(model.prompt?.options?.first?.key, "1")

        await model.refresh()
        XCTAssertEqual(model.messages.map(\.id), ["u1", "a1"])
        XCTAssertNil(model.prompt)

        await model.refresh()  // 游标失效 → 同一轮内整页重载
        XCTAssertEqual(source.requests.last?.after, nil)
        XCTAssertEqual(model.messages.map(\.id), ["n1"])
    }

    func testShellSessionFallsBackToTerminal() async {
        let source = ScriptedSource([SessionConversationDTO(supported: false, cliTool: "none", errorCode: "unsupportedCli")])
        let model = SessionConversationModel(sessionId: "s", source: source, canWrite: true)
        await model.refresh()
        XCTAssertEqual(model.availability, .unavailable)
    }

    func testPressWritesKeyAndReadOnlyDoesNothing() async {
        let source = ScriptedSource([])
        await SessionConversationModel(sessionId: "s", source: source, canWrite: true).press(PromptCard.escape)
        await SessionConversationModel(sessionId: "s", source: source, canWrite: false).press("1")
        XCTAssertEqual(source.writes, ["\u{1B}"])
    }
}
