#if DEBUG
import Foundation

/// `-mockMirror YES` 下对话视图的样例数据源（离线截图 / UI 调试）：
/// s-wait 停在权限确认，其余 Claude/Codex 样例在跑，shell 样例无对话记录。
@MainActor
final class MockConversationSource: ConversationSource {
    static let shellSessions: Set<String> = ["s-shell", "s-sim", "s-logs", "s-helm", "s-scratch"]

    func conversation(_ sessionId: String, limit: Int, before: String?, after: String?,
                      since: String?) async throws -> SessionConversationDTO {
        if Self.shellSessions.contains(sessionId) {
            return SessionConversationDTO(sessionId: sessionId, supported: false, cliTool: "none",
                                          errorCode: "unsupportedCli")
        }
        let waiting = sessionId == "s-wait"
        let revision = "fixture"
        if since == revision {
            return SessionConversationDTO(sessionId: sessionId, supported: true, cliTool: "claude",
                                          status: waiting ? "waitingInput" : "thinking", revision: revision,
                                          unchanged: true, pendingPrompt: waiting ? Self.prompt : nil)
        }
        return SessionConversationDTO(sessionId: sessionId, supported: true, cliTool: "claude",
                                      status: waiting ? "waitingInput" : "thinking", revision: revision,
                                      messages: Self.messages(waiting: waiting), hasEarlier: false,
                                      pendingPrompt: waiting ? Self.prompt : nil)
    }

    func submit(_ sessionId: String, text: String) async throws {}
    func write(_ sessionId: String, data: String) async throws {}

    static let prompt = PendingPromptDTO(
        text: "Bash command\nrm -rf build/DerivedData\nClean derived data\nDo you want to proceed?",
        options: [.init(key: "1", label: "Yes"),
                  .init(key: "2", label: "Yes, and don't ask again for rm commands in /Users/dev/workspace"),
                  .init(key: "3", label: "No, and tell Claude what to do differently (esc)")])

    static func messages(waiting: Bool) -> [TranscriptMessageDTO] {
        var list: [TranscriptMessageDTO] = [
            .init(id: "u1:0", role: "user", text: "帮我检查一下 iPad 分栏布局，竖屏时中栏为什么没收起"),
            .init(id: "a1:0", role: "reasoning", text: "先看 IPadHomeView 的 columnVisibility 逻辑，再对照 DeckState。"),
            .init(id: "a2:0", role: "tool", text: #"{"file_path":"CCPanes/Features/iPad/IPadHomeView.swift"}"#, toolName: "Read"),
            .init(id: "r2:0", role: "tool", text: "     1\timport SwiftUI\n     2\t…（212 行）"),
            .init(id: "a3:0", role: "assistant", text: """
            找到原因了：竖屏时 `columnVisibility` 只在 **首次出现** 时计算，旋转后没有重新判断。

            修复方案：
            1. 监听 `horizontalSizeClass` 变化
            2. 窗格数 ≥ 3 时收起中栏

            ```swift
            .onChange(of: sizeClass) { _, _ in updateColumns() }
            ```
            """),
            .init(id: "u4:0", role: "user", text: "可以，改吧，顺便清一下 DerivedData"),
        ]
        list.append(waiting
            ? .init(id: "a5:0", role: "tool", text: #"{"command":"rm -rf build/DerivedData","description":"Clean derived data"}"#, toolName: "Bash")
            : .init(id: "a5:0", role: "tool", text: #"{"file_path":"CCPanes/Features/iPad/IPadHomeView.swift"}"#, toolName: "Edit"))
        return list
    }
}
#endif
