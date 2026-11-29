import Foundation
import Observation

/// 终端会话的对话视图状态：首屏拉最近一页，之后按 `since=revision&after=最后一条` 轻量轮询。
/// 记录文件没变时服务端不解析文件，只回状态（含等待确认的提示）。
@MainActor
@Observable
final class SessionConversationModel {
    enum Availability: Equatable {
        /// 首次请求还没回来。
        case probing
        /// claude / codex / grok：有对话记录（可能暂时为空）。
        case available
        /// shell / 不支持的 CLI / 旧服务端：用终端视图。
        case unavailable
    }

    let sessionId: String
    let canWrite: Bool
    private(set) var availability: Availability = .probing
    private(set) var messages: [TranscriptMessageDTO] = []
    private(set) var items: [ChatItem] = []
    private(set) var status: String?
    private(set) var cliTool: String?
    private(set) var prompt: PendingPromptDTO?
    /// 记录暂不可读的原因（resume id 未捕获 / 文件未生成），空态文案用。
    private(set) var notice: String?
    private(set) var hasEarlier = false
    private(set) var loadingEarlier = false
    /// 本机已提交、还没在记录里出现的消息。
    private(set) var pendingSends: [String] = []
    var actionError: String?

    @ObservationIgnored private let source: ConversationSource
    @ObservationIgnored private var revision: String?
    @ObservationIgnored private var earlierCursor: String?

    static let pageSize = 200

    init(sessionId: String, source: ConversationSource, canWrite: Bool) {
        self.sessionId = sessionId
        self.source = source
        self.canWrite = canWrite
    }

    var isWaitingInput: Bool { status == "waitingInput" }
    var isBusy: Bool { ["thinking", "toolRunning", "compacting", "active"].contains(status ?? "") }
    var isExited: Bool { status == "exited" }

    /// 轮询循环（由视图 `.task` 驱动，视图消失即取消）。
    func run() async {
        while !Task.isCancelled {
            await refresh()
            let interval: Duration = isBusy || isWaitingInput || !pendingSends.isEmpty ? .milliseconds(1200) : .seconds(3)
            try? await Task.sleep(for: interval)
        }
    }

    /// 拉一次增量；游标失效时退回整页重载。
    func refresh() async {
        do {
            var after = messages.last?.id
            for _ in 0..<5 {
                let page = try await source.conversation(sessionId, limit: Self.pageSize, before: nil,
                                                         after: after, since: after == nil ? nil : revision)
                if page.errorCode == "cursorExpired" {
                    reset()
                    after = nil
                    continue
                }
                apply(page, appending: after != nil)
                guard page.hasLater == true, let last = messages.last?.id else { break }
                after = last
            }
        } catch {
            // 旧服务端（无此路由）首屏就失败 → 回终端视图；之后的瞬时失败保持现状继续轮询。
            if availability == .probing { availability = .unavailable }
        }
    }

    func loadEarlier() async {
        guard hasEarlier, !loadingEarlier, let cursor = earlierCursor ?? messages.first?.id else { return }
        loadingEarlier = true
        defer { loadingEarlier = false }
        guard let page = try? await source.conversation(sessionId, limit: Self.pageSize, before: cursor,
                                                        after: nil, since: nil),
              page.errorCode == nil else { return }
        let known = Set(messages.map(\.id))
        messages = (page.messages ?? []).filter { !known.contains($0.id) } + messages
        hasEarlier = page.hasEarlier ?? false
        earlierCursor = page.nextBeforeMessageId
        rebuild()
    }

    func submit(_ text: String) async -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard canWrite, !trimmed.isEmpty else { return false }
        do {
            try await source.submit(sessionId, text: trimmed)
            pendingSends.append(trimmed)
            return true
        } catch {
            actionError = error.localizedDescription
            return false
        }
    }

    /// 写入按键（选项数字 / Esc / 回车），随后尽快刷新状态。
    func press(_ key: String) async {
        guard canWrite else { return }
        do {
            try await source.write(sessionId, data: key)
            prompt = nil
            try? await Task.sleep(for: .milliseconds(400))
            await refresh()
        } catch {
            actionError = error.localizedDescription
        }
    }

    // MARK: - 合并

    private func reset() {
        messages = []
        revision = nil
        earlierCursor = nil
    }

    func apply(_ page: SessionConversationDTO, appending: Bool) {
        status = page.status
        cliTool = page.cliTool ?? cliTool
        prompt = page.status == "waitingInput" ? page.pendingPrompt : nil
        guard page.supported == true else {
            if availability == .probing || messages.isEmpty { availability = .unavailable }
            return
        }
        availability = .available
        if page.errorCode != nil {
            notice = Self.noticeText(page.errorCode)
            rebuild()
            return
        }
        notice = nil
        if page.unchanged == true { rebuild(); return }
        let incoming = page.messages ?? []
        if appending {
            let known = Set(messages.map(\.id))
            messages += incoming.filter { !known.contains($0.id) }
        } else {
            messages = incoming
            hasEarlier = page.hasEarlier ?? false
            earlierCursor = page.nextBeforeMessageId
        }
        // has_later 时还没拿全，不记 revision，下一轮继续按 after 追。
        if page.hasLater != true { revision = page.revision }
        consumePendingSends(incoming.filter { $0.role == "user" })
        rebuild()
    }

    private func consumePendingSends(_ users: [TranscriptMessageDTO]) {
        for user in users {
            let text = user.text.trimmingCharacters(in: .whitespacesAndNewlines)
            if let index = pendingSends.firstIndex(where: { text.hasPrefix($0) || $0.hasPrefix(text) }) {
                pendingSends.remove(at: index)
            } else if !pendingSends.isEmpty {
                pendingSends.removeFirst()
            }
        }
    }

    private func rebuild() {
        items = TranscriptMapper.items(messages, openStatus: isWaitingInput ? "pending" : isBusy ? "in_progress" : nil)
    }

    static func noticeText(_ code: String?) -> String {
        switch code {
        case "notFound": "还没有对话记录：发出第一条消息后会显示在这里"
        case "ioError", "parseError": "对话记录暂时读不出来，可切到终端查看"
        default: "对话记录不可用，可切到终端查看"
        }
    }
}
