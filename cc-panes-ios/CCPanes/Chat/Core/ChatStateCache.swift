import Foundation

/// 最近打开过的对话画面（只在内存）：再次打开先显示上次的内容，不用对着空白等。
/// 只是过渡画面：`AcpChatSession` 随后从电脑端完整重放一遍，同步完成后整体替换。
@MainActor
final class ChatStateCache {
    static let shared = ChatStateCache()
    static let capacity = 10

    private var states: [String: AcpChatState] = [:]
    /// 最近用过的在最后。
    private var order: [String] = []

    /// 待处理的审批 / 提问不恢复：可能已经在别处处理了，等同步后再出现。
    func state(_ key: String) -> AcpChatState? {
        guard var state = states[key] else { return nil }
        state.pendingPermissions = []
        state.pendingQuestions = []
        return state
    }

    func store(_ state: AcpChatState, for key: String) {
        guard !state.items.isEmpty else { return }
        states[key] = state
        order.removeAll { $0 == key }
        order.append(key)
        while order.count > Self.capacity { states[order.removeFirst()] = nil }
    }

    func remove(_ key: String) {
        states[key] = nil
        order.removeAll { $0 == key }
    }
}
