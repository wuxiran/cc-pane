import XCTest
@testable import CCPanes

/// 输入区会话控件派生（对齐桌面 ChatSessionControls）+ 工具条折叠 + 回合排版。
final class ChatControlsTests: XCTestCase {
    private func snapshot(_ fields: [String: Any]) -> AcpChatSnapshot {
        let base: [String: Any] = ["chatId": "c", "engineId": "claude", "phase": "ready"]
        return AcpChatSnapshot(.from(base.merging(fields) { $1 }))
    }

    func testLegacyModesModelsWithDescriptionsAndEffort() {
        let controls = ChatSessionControls(snapshot: snapshot([
            "modes": ["currentModeId": "default", "availableModes": [
                ["id": "default", "name": "Default", "description": "每次编辑都询问"],
                ["id": "plan", "name": "Plan"],
            ]],
            "models": ["currentModelId": "opus", "availableModels": [
                ["modelId": "opus", "name": "Opus", "description": "最强"], ["modelId": "sonnet", "name": "Sonnet"],
            ]],
            "configOptions": [
                ["id": "model", "category": "model", "type": "select", "currentValue": "opus",
                 "options": [["value": "opus"], ["value": "sonnet"]]],
                ["id": "thinking", "name": "Thinking", "category": "thought_level", "type": "select", "currentValue": "high",
                 "options": [["value": "low", "name": "低"], ["value": "high", "name": "高", "description": "更慢更准"]]],
                ["id": "sandbox", "name": "沙箱", "type": "select", "currentValue": "on",
                 "options": [["value": "on", "name": "开"], ["value": "off", "name": "关"]]],
            ],
        ]))
        XCTAssertEqual(controls.mode?.target, .mode)
        XCTAssertEqual(controls.mode?.choices.first?.description, "每次编辑都询问")
        XCTAssertEqual(controls.model?.target, .model, "legacy models 优先，config model 不重复出现")
        XCTAssertEqual(controls.model?.choices.first?.description, "最强")
        XCTAssertEqual(controls.effort?.target, .config("thinking"))
        XCTAssertEqual(controls.effort?.title, "思维深度")
        XCTAssertEqual(controls.effort?.choices.last?.description, "更慢更准")
        XCTAssertEqual(controls.extras.map(\.id), ["config:sandbox"])
        XCTAssertEqual(controls.modelLabel, "Opus · 高")
    }

    func testConfigOnlyModeAndModel() {
        let controls = ChatSessionControls(snapshot: snapshot([
            "configOptions": [
                ["id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "ask",
                 "options": [["value": "ask", "name": "Ask"], ["value": "auto", "name": "Auto"]]],
                ["id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "m1",
                 "options": [["value": "m1", "name": "M1"]]],
            ],
        ]))
        XCTAssertEqual(controls.mode?.target, .config("mode"))
        XCTAssertEqual(controls.model?.target, .config("model"))
        XCTAssertNil(controls.effort)
        XCTAssertTrue(controls.extras.isEmpty)
        XCTAssertTrue(ChatSessionControls(snapshot: nil).isEmpty)
    }

    func testToolbarFoldCandidatesNeverTruncate() {
        let group = ChatPickerGroup(target: .config("x"), title: "X", symbol: "gearshape", current: "a",
                                    choices: [ChatPickerChoice(id: "a", name: "A")])
        let model = ChatPickerGroup(target: .model, title: "模型", symbol: "cpu", current: "a",
                                    choices: [ChatPickerChoice(id: "a", name: "A")])
        let both = ChatSessionControls(model: model, extras: [group])
        XCTAssertEqual(ChatToolbarFold.candidates(for: both), [.full, .extrasFolded, .allFolded])
        XCTAssertEqual(ChatToolbarFold.extrasFolded.overflowGroups(both).map(\.id), ["config:x"])
        XCTAssertEqual(ChatToolbarFold.allFolded.overflowGroups(both).map(\.id), ["model", "config:x"])
        XCTAssertEqual(ChatToolbarFold.candidates(for: ChatSessionControls(model: model)), [.full, .allFolded])
        XCTAssertEqual(ChatToolbarFold.candidates(for: ChatSessionControls()), [])
    }

    func testTurnLayoutSpacingAndReplyMeta() {
        let items = [
            ChatItem(id: "u1", kind: .user("hi")),
            ChatItem(id: "t1", kind: .thought("…", done: true)),
            ChatItem(id: "a1", kind: .assistant("第一段")),
            ChatItem(id: "a2", kind: .assistant("第二段")),
            ChatItem(id: "u2", kind: .user("again")),
            ChatItem(id: "a3", kind: .assistant("回复")),
        ]
        let groups = ChatRowGroup.build(items)
        let metrics = ChatMetrics(narrow: false)
        let layout = ChatTurnLayout(groups: groups, generating: false)
        XCTAssertEqual(layout.spacing(before: 1, metrics: metrics), 26, "用户回合之后 = 回合间距")
        XCTAssertEqual(layout.spacing(before: 2, metrics: metrics), 16, "回合内块间距")
        XCTAssertEqual(layout.spacing(before: 4, metrics: metrics), 50, "用户回合额外 +24")
        XCTAssertNil(layout.replyEnding(at: 2))
        XCTAssertEqual(layout.replyEnding(at: 3), "第一段\n\n第二段")
        XCTAssertEqual(layout.replyEnding(at: 5), "回复")
        XCTAssertNil(ChatTurnLayout(groups: groups, generating: true).replyEnding(at: 5), "生成中的回合不挂 meta")
        let thinking = ChatRowGroup.build([ChatItem(id: "t", kind: .thought("x", done: false))])
        XCTAssertFalse(ChatTurnLayout(groups: thinking, generating: true).showsGenerating)
    }

    func testMetricsBreakpointAndBaseName() {
        XCTAssertTrue(ChatMetrics.forWidth(390).narrow)
        XCTAssertFalse(ChatMetrics.forWidth(900).narrow)
        XCTAssertFalse(ChatMetrics.forWidth(0).narrow, "未测量时按宽版")
        XCTAssertEqual(ChatPaths.baseName("/Users/dev/workspace/cc-pane/"), "cc-pane")
        XCTAssertEqual(ChatPaths.baseName(#"C:\work\repo"#), "repo")
    }
}
