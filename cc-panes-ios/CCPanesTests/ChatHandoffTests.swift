import XCTest
@testable import CCPanes

/// 换引擎上下文交接：请求体 / 条目上传形状 / 响应解码 / 错误映射 / 待发摘要 / 交接上下文不当用户气泡。
@MainActor
final class ChatHandoffTests: XCTestCase {
    private func item(_ kind: ChatItem.Kind, parent: String? = nil, promptError: String? = nil) -> ChatItem {
        ChatItem(id: UUID().uuidString, kind: kind, parentToolCallId: parent, promptError: promptError)
    }

    func testTranscriptItemsMatchDesktopShape() {
        var edit = AcpToolCall(toolCallId: "t1")
        edit.merge(.from([
            "kind": "edit", "status": "completed",
            "content": [["type": "diff", "path": "/repo/a.swift", "oldText": "x", "newText": "y"],
                        ["type": "diff", "path": "/repo/same.swift", "oldText": "z", "newText": "z"]],
            "locations": [["path": "/repo/a.swift", "line": 12]],
        ]))
        var failed = AcpToolCall(toolCallId: "t2")
        failed.merge(.from(["kind": "edit", "status": "failed", "locations": [["path": "/repo/b.swift"]]]))
        let items = [
            item(.user("  修登录页  ")),
            item(.user("没发出去"), promptError: "网络错误"),
            item(.thought("想一想", done: true)),
            item(.assistant("子 agent"), parent: "task-1"),
            item(.assistant("好的")),
            item(.toolCall(edit)),
            item(.toolCall(failed)),
            item(.notice("提示")),
            item(.user("<handoff_context>\n旧摘要\n</handoff_context>")),
        ]
        let out = ChatHandoff.transcriptItems(items)
        XCTAssertEqual(out.count, 3)
        XCTAssertEqual(out[0], .from(["type": "user", "text": "修登录页"]))
        XCTAssertEqual(out[1], .from(["type": "assistant", "text": "好的"]))
        let call = out[2]["call"]
        XCTAssertEqual(out[2]["type"]?.string, "tool_call")
        XCTAssertEqual(call?["status"]?.string, "completed")
        XCTAssertEqual(call?["kind"]?.string, "edit")
        // diff 正文不上传，只报路径；未改动的 diff 丢弃；locations 去掉行号
        XCTAssertEqual(call?["content"], .from([["type": "diff", "path": "/repo/a.swift", "oldText": NSNull(), "newText": ""]]))
        XCTAssertEqual(call?["locations"], .from([["path": "/repo/a.swift"]]))
    }

    func testLongTranscriptKeepsFirstPromptAndRecentItems() {
        var items = [item(.user("最初的任务"))]
        for i in 0..<500 { items.append(item(.assistant("reply \(i)"))); items.append(item(.user("q \(i)"))) }
        let out = ChatHandoff.transcriptItems(items)
        XCTAssertEqual(out.count, ChatHandoff.maxItems)
        XCTAssertEqual(out.first?["text"]?.string, "最初的任务")
        XCTAssertEqual(out.last?["text"]?.string, "q 499")
        let long = ChatHandoff.transcriptItems([item(.assistant(String(repeating: "长", count: 10_000)))])
        XCTAssertEqual(long[0]["text"]?.string?.count, ChatHandoff.maxTextChars)
    }

    func testStripLineOnlyRemovesTrailingNumber() {
        XCTAssertEqual(ChatHandoff.stripLine("/a/b.swift:42"), "/a/b.swift")
        XCTAssertEqual(ChatHandoff.stripLine("/a/b.swift"), "/a/b.swift")
        XCTAssertEqual(ChatHandoff.stripLine("C:\\repo\\a.rs"), "C:\\repo\\a.rs")
    }

    func testRequestBodyCarriesTargetEngine() throws {
        let body = ChatHandoff.requestBody(sourceChatId: "mobile-1", targetEngineId: "gemini", items: [], dryRun: true)
        XCTAssertEqual(body, .from(["sourceChatId": "mobile-1", "targetEngineId": "gemini", "items": [Any](),
                                    "dryRun": true]))
        let withPrompt = ChatHandoff.requestBody(sourceChatId: "c", targetEngineId: "claude", items: [], prompt: " 继续 ")
        XCTAssertEqual(withPrompt["prompt"]?.string, "继续")
        XCTAssertEqual(withPrompt["dryRun"]?.bool, false)
        XCTAssertNil(ChatHandoff.requestBody(sourceChatId: "c", targetEngineId: "x", items: [], prompt: "  ")["prompt"])
    }

    func testPromptBodyPutsHandoffContextFirst() {
        let body = AcpClient.promptBody(text: "继续", promptId: "p1", context: "<handoff_context>x</handoff_context>")
        XCTAssertEqual(body["blocks"], .from([["type": "text", "text": "<handoff_context>x</handoff_context>"],
                                              ["type": "text", "text": "继续"]]))
        XCTAssertEqual(AcpClient.promptBody(text: "hi", promptId: "p2")["blocks"]?.array?.count, 1)
    }

    func testDecodesSwitchResponses() throws {
        let preview = """
        {"fromLabel":"Claude Code · Opus","toLabel":"Gemini CLI","userMessages":2,"assistantMessages":1,
         "omittedMessages":0,"fileCount":1,"files":["/repo/a.swift"],"contextChars":321,
         "firstUserMessage":"修登录页"}
        """
        let switched = """
        {"dryRun":false,"sourceChatId":"mobile-1","targetEngineId":"gemini","cwd":"/repo",
         "fromLabel":"Claude Code · Opus","toLabel":"Gemini CLI · 2.5 Pro","preview":\(preview),
         "context":"<handoff_context>…</handoff_context>",
         "chat":{"snapshot":{"chatId":"mobile-new","phase":"ready"},"lastSeq":3},"promptSent":false}
        """
        let a = try JSONDecoder().decode(ChatHandoffResult.self, from: Data(switched.utf8))
        XCTAssertEqual(a.chatId, "mobile-new")
        XCTAssertEqual(a.targetEngineId, "gemini")
        XCTAssertEqual(a.toLabel, "Gemini CLI · 2.5 Pro")
        XCTAssertEqual(a.preview?.files, ["/repo/a.swift"])
        XCTAssertEqual(a.context, "<handoff_context>…</handoff_context>")
        XCTAssertFalse(a.promptSent)
        // 空对话：照样换引擎，没有摘要
        let empty = """
        {"dryRun":false,"targetEngineId":"claude","cwd":"/repo","fromLabel":"Codex","toLabel":"Claude Code",
         "preview":null,"context":null,"chat":{"snapshot":{"chatId":"mobile-2"}}}
        """
        let b = try JSONDecoder().decode(ChatHandoffResult.self, from: Data(empty.utf8))
        XCTAssertEqual(b.chatId, "mobile-2")
        XCTAssertNil(b.context)
        XCTAssertNil(b.preview)
    }

    func testErrorMappingFlagsOutdatedDesktop() {
        let old = Data(#"{"code":"NOT_FOUND","message":"Unknown ACP route"}"#.utf8)
        XCTAssertEqual(ChatHandoff.error(status: 404, body: old), .other(ChatHandoff.outdatedMessage))
        XCTAssertEqual(ChatHandoff.error(status: 404, body: Data()), .other(ChatHandoff.outdatedMessage))
        let missing = Data(#"{"code":"HANDOFF_ENGINE_UNAVAILABLE","message":"x"}"#.utf8)
        XCTAssertEqual(ChatHandoff.error(status: 409, body: missing).errorDescription,
                       "电脑端这个引擎不可用（请在电脑上安装并登录对应 CLI）")
        let readOnly = Data(#"{"code":"READ_ONLY","message":""}"#.utf8)
        XCTAssertEqual(ChatHandoff.error(status: 403, body: readOnly), .readOnly(""))
        XCTAssertEqual(ChatHandoff.error(status: 503, body: Data()), .hostUnavailable)
    }

    func testSwitchTargetsAreAvailableOtherEngines() {
        let engines = [AcpEngineInfo(id: "claude", label: "Claude", available: true, requirement: ""),
                       AcpEngineInfo(id: "codex-app-server", label: "Codex", available: true, requirement: ""),
                       AcpEngineInfo(id: "gemini", label: "Gemini", available: false, requirement: ""),
                       AcpEngineInfo(id: "grok", label: "Grok", available: true, requirement: "")]
        XCTAssertEqual(ChatHandoff.targets(engines, current: "claude").map(\.id), ["codex-app-server", "grok"])
        XCTAssertEqual(ChatHandoff.targets(engines, current: "codex-app-server").map(\.id), ["claude", "grok"])
        XCTAssertTrue(ChatHandoff.supports(chatId: "mobile-1"))
        XCTAssertFalse(ChatHandoff.supports(chatId: "bot-reviewer"))
    }

    func testPendingHandoffStorePersistsAndExpires() {
        let defaults = UserDefaults(suiteName: "handoff-\(UUID())")!
        let record = PendingHandoff(context: "ctx", fromLabel: "A", toLabel: "B", sourceChatId: "s", sourceEngineId: "claude",
                                    sourceTitle: "t", createdAt: Date())
        ChatHandoffStore(defaults: defaults).set(record, for: "new")
        XCTAssertEqual(ChatHandoffStore(defaults: defaults).pending("new"), record, "重开 App 仍在")
        XCTAssertNil(ChatHandoffStore(defaults: defaults, now: Date().addingTimeInterval(8 * 86_400)).pending("new"), "7 天过期")
        let store = ChatHandoffStore(defaults: defaults)
        store.clear("new")
        XCTAssertNil(ChatHandoffStore(defaults: defaults).pending("new"))
        XCTAssertEqual(ChatHandoffBanner.message(record), "已从 A 切换到 B，下一条消息会带上之前对话的上下文")
        var bare = record
        bare.context = nil
        XCTAssertEqual(ChatHandoffBanner.message(bare), "已从 A 切换到 B")
    }

    /// 端到端（mock 后端）：对话里换引擎 → 新对话记下待发摘要 → 下一条消息带上摘要，发出后清掉。
    func testSwitchEngineCarriesContextIntoNextMessage() async throws {
        let service = MockAcpService(defaults: UserDefaults(suiteName: "acp-test-\(UUID())")!)
        let store = ChatHandoffStore(defaults: UserDefaults(suiteName: "handoff-\(UUID())")!)
        let source = try await service.create(engineId: "claude", cwd: "/tmp/x", resumeAcpSessionId: nil)
        let old = AcpChatSession(chatId: source.chatId!, service: service, canWrite: true, handoffs: store)
        old.attach()
        try await waitUntil { old.link == .live && old.state.phase == .ready }
        await old.send("修登录页")
        try await waitUntil { old.state.items.contains { if case .assistant = $0.kind { true } else { false } } }
        try await waitUntil { old.state.phase == .ready && old.canSwitchEngine }
        let target = AcpEngineInfo(id: "codex", label: "Codex", available: true, requirement: "")
        let switched = await old.switchEngine(to: target, sourceTitle: "登录页")
        let result = try XCTUnwrap(switched)
        let newId = try XCTUnwrap(result.chatId)
        XCTAssertNotEqual(newId, old.chatId)
        let pending = try XCTUnwrap(store.pending(newId))
        XCTAssertEqual(pending.sourceChatId, old.chatId)
        XCTAssertEqual(pending.sourceEngineId, "claude")
        XCTAssertNotNil(pending.context)
        old.detach()

        let next = AcpChatSession(chatId: newId, service: service, canWrite: true, handoffs: store)
        XCTAssertEqual(next.pendingHandoff, pending)
        next.attach()
        try await waitUntil { next.link == .live && next.state.phase == .ready }
        let outcome = await next.send("继续")
        XCTAssertEqual(outcome, .sent)
        XCTAssertNil(next.pendingHandoff)
        XCTAssertNil(store.pending(newId))
        try await waitUntil { next.state.items.contains { $0.kind == .notice(AcpChatState.handoffNotice) } }
        let users = next.state.items.filter { if case .user = $0.kind { true } else { false } }
        XCTAssertEqual(users.map(\.kind), [.user("继续")], "摘要不当用户气泡")
        next.detach()
    }

    private func waitUntil(_ timeout: Duration = .seconds(5), _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            if ContinuousClock.now > deadline {
                XCTFail("等待超时")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    func testHandoffContextBlockRendersAsNoticeNotUserBubble() {
        var state = AcpChatState()
        state.apply(AcpEvent(seq: 1, kind: "user_prompt", payload: .from([
            "promptId": "handoff-1", "origin": "mobile",
            "blocks": [["type": "text", "text": "<handoff_context>\n很长的摘要\n</handoff_context>"],
                       ["type": "text", "text": "继续写测试"]],
        ])))
        // 适配器回显上下文块：不重复上屏
        state.apply(AcpEvent(seq: 2, kind: "update", payload: .from([
            "update": ["sessionUpdate": "user_message_chunk",
                       "content": ["type": "text", "text": "<handoff_context>\n很长的摘要\n</handoff_context>"]],
        ])))
        XCTAssertEqual(state.items.map(\.kind), [.notice(AcpChatState.handoffNotice), .user("继续写测试")])
    }
}
