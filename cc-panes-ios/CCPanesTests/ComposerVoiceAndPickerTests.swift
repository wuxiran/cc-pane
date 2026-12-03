import XCTest
@testable import CCPanes

/// 输入框：模式并入模型选择器（胶囊文字 / 友好模式名）+ 语音转录状态机与草稿合并。
final class ComposerSessionPickerTests: XCTestCase {
    private let modes = [AcpChoice(id: "default", name: "Default"), AcpChoice(id: "acceptEdits", name: "Accept Edits"),
                         AcpChoice(id: "plan", name: "Plan"), AcpChoice(id: "bypassPermissions", name: "Bypass"),
                         AcpChoice(id: "custom", name: "自定义模式"), AcpChoice(id: "bare", name: "")]

    private func snapshot(_ fields: [String: Any]) -> AcpChatSnapshot {
        let base: [String: Any] = ["chatId": "c", "engineId": "claude", "phase": "ready"]
        return AcpChatSnapshot(.from(base.merging(fields) { $1 }))
    }

    private let models: [String: Any] = ["currentModelId": "opus", "availableModels": [
        ["modelId": "opus", "name": "Opus 4"], ["modelId": "sonnet", "name": "Sonnet 4"],
    ]]

    private func modesJSON(current: String?) -> [String: Any] {
        var out: [String: Any] = ["availableModes": [
            ["id": "default", "name": "Default"], ["id": "acceptEdits", "name": "Accept Edits"],
            ["id": "plan", "name": "Plan"], ["id": "bypassPermissions", "name": "Bypass"],
            ["id": "custom", "name": "自定义模式"],
        ]]
        if let current { out["currentModeId"] = current }
        return out
    }

    func testKnownClaudeModesMapToChinese() {
        XCTAssertEqual(ComposerSessionPicker.modeName("default", choices: modes), "默认权限")
        XCTAssertEqual(ComposerSessionPicker.modeName("acceptEdits", choices: modes), "自动接受编辑")
        XCTAssertEqual(ComposerSessionPicker.modeName("plan", choices: modes), "计划模式")
        XCTAssertEqual(ComposerSessionPicker.modeName("bypassPermissions", choices: modes), "跳过权限确认")
    }

    func testUnknownModeFallsBackToNameThenId() {
        XCTAssertEqual(ComposerSessionPicker.modeName("custom", choices: modes), "自定义模式")
        XCTAssertEqual(ComposerSessionPicker.modeName("bare", choices: modes), "bare", "name 为空 → id")
        XCTAssertEqual(ComposerSessionPicker.modeName("missing", choices: modes), "missing", "不在列表 → id")
    }

    func testPickerLabelCombinesModelAndFriendlyMode() {
        let controls = ChatSessionControls(snapshot: snapshot(["models": models, "modes": modesJSON(current: "default")]))
        XCTAssertEqual(controls.pickerLabel, "Opus 4 · 默认权限")
        XCTAssertEqual(controls.modelLabel, "Opus 4", "模型档位文字不变")
        XCTAssertEqual(controls.mode?.title, "权限模式")
        XCTAssertEqual(controls.mode?.choices.map(\.name), ["默认权限", "自动接受编辑", "计划模式", "跳过权限确认", "自定义模式"])
        XCTAssertEqual(controls.mode?.choices.map(\.id), ["default", "acceptEdits", "plan", "bypassPermissions", "custom"],
                       "id 不变，切换仍走 setMode")
        let plan = ChatSessionControls(snapshot: snapshot(["models": models, "modes": modesJSON(current: "custom")]))
        XCTAssertEqual(plan.pickerLabel, "Opus 4 · 自定义模式")
    }

    func testPickerLabelWithEffort() {
        let controls = ChatSessionControls(snapshot: snapshot([
            "models": models, "modes": modesJSON(current: "plan"),
            "configOptions": [["id": "thinking", "category": "thought_level", "type": "select", "currentValue": "high",
                               "options": [["value": "low", "name": "低"], ["value": "high", "name": "高"]]]],
        ]))
        XCTAssertEqual(controls.pickerLabel, "Opus 4 · 高 · 计划模式")
    }

    func testOnlyOneListShowsOnlyThatPart() {
        let modelOnly = ChatSessionControls(snapshot: snapshot(["models": models]))
        XCTAssertEqual(modelOnly.pickerLabel, "Opus 4")
        XCTAssertNil(modelOnly.mode)
        let modeOnly = ChatSessionControls(snapshot: snapshot(["modes": modesJSON(current: "acceptEdits")]))
        XCTAssertEqual(modeOnly.pickerLabel, "自动接受编辑")
        XCTAssertNil(modeOnly.model)
        XCTAssertTrue(modeOnly.hasPicker, "只有模式时也显示合并选择器")
        XCTAssertEqual(ChatToolbarFold.candidates(for: modeOnly), [.full, .allFolded])
        XCTAssertFalse(ChatSessionControls(snapshot: nil).hasPicker)
        XCTAssertNil(ChatSessionControls(snapshot: nil).pickerLabel)
    }

    func testConfigOptionModeAlsoFriendly() {
        let controls = ChatSessionControls(snapshot: snapshot([
            "configOptions": [["id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default",
                               "options": [["value": "default", "name": "Default"], ["value": "auto", "name": "Auto"]]]],
        ]))
        XCTAssertEqual(controls.mode?.target, .config("mode"))
        XCTAssertEqual(controls.mode?.title, "权限模式")
        XCTAssertEqual(controls.mode?.choices.map(\.name), ["默认权限", "Auto"])
        XCTAssertEqual(controls.pickerLabel, "默认权限")
    }

    func testMockSnapshotLabel() {
        let controls = ChatSessionControls(snapshot: AcpChatSnapshot(MockAcpScript.state("c1", engine: "claude", cwd: "/tmp", phase: "idle")))
        XCTAssertTrue(controls.pickerLabel?.hasPrefix("Opus") == true)
        XCTAssertTrue(controls.pickerLabel?.hasSuffix("默认权限") == true, controls.pickerLabel ?? "nil")
    }
}

final class VoiceDraftTests: XCTestCase {
    /// 终端输入栏：录音中的实时文字每次从开始前的内容重算，不越叠越长；没识别出文字就保持原样。
    func testLivePreviewRecomputesFromBase() {
        XCTAssertEqual(VoiceDraft.live("帮我", after: "git status"), "git status帮我")
        XCTAssertEqual(VoiceDraft.live("帮我看下", after: "git status"), "git status帮我看下")
        XCTAssertEqual(VoiceDraft.live("tests", after: "run"), "run tests", "英文之间补空格")
        XCTAssertEqual(VoiceDraft.live("  ", after: "git status"), "git status")
        XCTAssertEqual(VoiceDraft.live("run tests", after: ""), "run tests")
    }

    func testAppendToEmptyDraft() {
        XCTAssertEqual(VoiceDraft.append("  帮我看下这个报错 ", to: ""), "帮我看下这个报错")
    }

    func testAppendKeepsExistingTextAndSpacing() {
        XCTAssertEqual(VoiceDraft.append("再跑一下测试", to: "先修复编译"), "先修复编译再跑一下测试", "中文不补空格")
        XCTAssertEqual(VoiceDraft.append("run tests", to: "please"), "please run tests", "英文补空格")
        XCTAssertEqual(VoiceDraft.append("run", to: "please\n"), "please\nrun")
        XCTAssertEqual(VoiceDraft.append("中文", to: "fix"), "fix中文")
        XCTAssertEqual(VoiceDraft.append("   ", to: "原样"), "原样", "空识别不改草稿")
    }
}

@MainActor
private final class FakeSpeechBackend: SpeechBackend {
    var authorization: SpeechAuthorization = .granted
    var startError: Error?
    private(set) var onEvent: (@MainActor @Sendable (SpeechEvent) -> Void)?
    private(set) var startCount = 0
    private(set) var finishCount = 0
    private(set) var cancelCount = 0

    func authorize() async -> SpeechAuthorization { authorization }

    func start(onEvent: @escaping @MainActor @Sendable (SpeechEvent) -> Void) throws {
        if let startError { throw startError }
        startCount += 1
        self.onEvent = onEvent
    }

    func finish() { finishCount += 1 }
    func cancel() { cancelCount += 1 }

    func emit(_ event: SpeechEvent) { onEvent?(event) }
}

@MainActor
final class VoiceTranscriberTests: XCTestCase {
    private func make(_ backend: FakeSpeechBackend, grace: Duration = .seconds(5)) -> VoiceTranscriber {
        VoiceTranscriber(backend: backend, finishGrace: grace)
    }

    func testStartStopCommitsFinalText() async {
        let backend = FakeSpeechBackend()
        let voice = make(backend)
        var committed: [String] = []
        await voice.start { committed.append($0) }
        XCTAssertEqual(voice.phase, .recording)
        backend.emit(.partial("你好"))
        XCTAssertEqual(voice.partial, "你好")
        XCTAssertTrue(committed.isEmpty, "录音中不写草稿")
        voice.stop()
        XCTAssertEqual(voice.phase, .finishing)
        XCTAssertEqual(backend.finishCount, 1)
        backend.emit(.final("你好世界"))
        XCTAssertEqual(voice.phase, .idle)
        XCTAssertEqual(committed, ["你好世界"])
        backend.emit(.final("迟到"))
        XCTAssertEqual(committed, ["你好世界"], "收尾后迟到事件丢弃")
        XCTAssertGreaterThanOrEqual(backend.cancelCount, 1, "收尾释放后端")
    }

    func testStopWithoutFinalFallsBackToPartialAfterGrace() async throws {
        let backend = FakeSpeechBackend()
        let voice = make(backend, grace: .milliseconds(50))
        var committed: [String] = []
        await voice.start { committed.append($0) }
        backend.emit(.partial("部分结果"))
        voice.stop()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(voice.phase, .idle)
        XCTAssertEqual(committed, ["部分结果"])
    }

    func testPermissionDeniedShowsAlert() async {
        let backend = FakeSpeechBackend()
        backend.authorization = .micDenied
        let voice = make(backend)
        await voice.start { _ in XCTFail("不应提交") }
        XCTAssertEqual(voice.phase, .idle)
        XCTAssertEqual(backend.startCount, 0)
        XCTAssertEqual(voice.alert?.canOpenSettings, true)
        XCTAssertTrue(voice.alert?.message.contains("麦克风") == true)

        backend.authorization = .restricted
        voice.alert = nil
        await voice.start { _ in }
        XCTAssertEqual(voice.alert?.canOpenSettings, false)
    }

    func testStartFailureShowsAlertAndResets() async {
        let backend = FakeSpeechBackend()
        backend.startError = SpeechBackendError.noMicrophone
        let voice = make(backend)
        await voice.start { _ in }
        XCTAssertEqual(voice.phase, .idle)
        XCTAssertNotNil(voice.alert)
    }

    func testCancelCommitsPartialImmediately() async {
        let backend = FakeSpeechBackend()
        let voice = make(backend)
        var committed: [String] = []
        await voice.start { committed.append($0) }
        backend.emit(.partial("离开页面前说的"))
        voice.cancel()
        XCTAssertEqual(voice.phase, .idle)
        XCTAssertEqual(committed, ["离开页面前说的"])
        voice.cancel()
        XCTAssertEqual(committed.count, 1, "幂等")
    }

    func testQuietEndAndFailure() async {
        let backend = FakeSpeechBackend()
        let voice = make(backend)
        var committed: [String] = []
        await voice.start { committed.append($0) }
        backend.emit(.ended)
        XCTAssertEqual(voice.phase, .idle)
        XCTAssertTrue(committed.isEmpty, "没听到说话：不提交、不提示")
        XCTAssertNil(voice.alert)

        await voice.start { committed.append($0) }
        backend.emit(.partial("说到一半"))
        backend.emit(.failed("语音识别出错"))
        XCTAssertEqual(committed, ["说到一半"], "出错前的实时文字保留")
        XCTAssertEqual(voice.alert?.message, "语音识别出错")
    }

    func testErrorMapping() {
        XCTAssertEqual(SystemSpeechBackend.event(for: NSError(domain: "kAFAssistantErrorDomain", code: 1110)), .ended)
        XCTAssertEqual(SystemSpeechBackend.event(for: NSError(domain: "kAFAssistantErrorDomain", code: 216)), .ended)
        if case .failed = SystemSpeechBackend.event(for: NSError(domain: "kAFAssistantErrorDomain", code: 1700)) {} else {
            XCTFail("未知错误应提示")
        }
    }
}
