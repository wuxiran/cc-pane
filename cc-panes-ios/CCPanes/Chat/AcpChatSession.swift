import Foundation
import Observation
import os

private let log = Logger(subsystem: "com.ccpanes.ios", category: "acp-session")

/// 单个对话的连接状态机：取快照 → 连 WS（afterSeq 续传）→ 帧缓冲 16ms 合批进 reducer。
/// 每次 attach 一个新世代，迟到的旧连接帧一律丢弃；断线指数退避重连，带最后 seq 续传。
@MainActor
@Observable
final class AcpChatSession {
    enum Link: Equatable {
        case connecting, live, reconnecting, suspended, hostUnavailable, failed(String)
    }

    let chatId: String
    private(set) var state = AcpChatState()
    private(set) var link: Link = .connecting
    /// 写操作被服务端 403 拒绝过（远程只读）。
    private(set) var readOnly: Bool
    private(set) var actionError: String?
    /// 服务端明确回 404：电脑端没有这个 chatId 的活会话（还没开始 / 已回收）。界面据此区分文案。
    private(set) var chatNotFound = false
    private(set) var busy = false
    /// 换引擎进行中（等电脑端拉起新引擎）。
    private(set) var switchingEngine = false
    /// 由换引擎开出来、交接摘要还没随消息发出的对话（下一条消息带上它）。
    private(set) var pendingHandoff: PendingHandoff?

    @ObservationIgnored private let service: any AcpService
    @ObservationIgnored private var streamTask: Task<Void, Never>?
    @ObservationIgnored private var retryTask: Task<Void, Never>?
    @ObservationIgnored private var flushTask: Task<Void, Never>?
    @ObservationIgnored private var pending: [AcpFrame] = []
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var retryAttempt = 0
    @ObservationIgnored private let flushInterval: Duration
    @ObservationIgnored private let handoffs: ChatHandoffStore
    /// 正在显示上次的画面时，从电脑端完整重放的内容先攒在这里，同步完成才整体换上（nil = 直接进 `state`）。
    /// 不拿旧画面接着续传：电脑端重启后事件序号从头计，接上去会缺一段或重复一段。
    @ObservationIgnored private var rebuilding: AcpChatState?
    @ObservationIgnored private let cache: ChatStateCache?
    @ObservationIgnored private let cacheKey: String

    init(chatId: String, service: any AcpService, canWrite: Bool, flushInterval: Duration = .milliseconds(16),
         handoffs: ChatHandoffStore? = nil, cache: ChatStateCache? = nil, cacheKey: String? = nil) {
        self.chatId = chatId
        self.service = service
        self.readOnly = !canWrite
        self.flushInterval = flushInterval
        self.handoffs = handoffs ?? .shared
        self.pendingHandoff = self.handoffs.pending(chatId)
        self.cache = cache
        self.cacheKey = cacheKey ?? chatId
        if let saved = cache?.state(self.cacheKey) {
            state = saved
            rebuilding = AcpChatState()
        }
    }

    var isGenerating: Bool { state.phase == .generating }
    var canSend: Bool { sendBlockedReason == nil }

    /// 现在不能发送的原因（nil = 可以发）。发送按钮被绕过（快捷键 / 调试自动发送 / 状态刚变）时用它给出提示。
    var sendBlockedReason: String? {
        if readOnly { return "远程只读：不能发送消息" }
        if state.phase.isTerminal { return "会话已结束，不能再发送" }
        if state.phase == .starting { return "agent 还在启动，稍后再发" }
        if link != .live { return "对话尚未连上电脑，稍后再发" }
        return nil
    }

    /// 一次发送的结果：只有 `.sent` 时调用方才清空草稿 / 附件。
    enum SendOutcome: Equatable {
        case sent
        /// 没有发出（不满足发送条件 / 内容为空），气泡也没插入。
        case blocked(String)
        /// 已插入本地气泡但 POST 失败；气泡已标失败。
        case failed(String)

        var succeeded: Bool { self == .sent }
    }

    // MARK: - Lifecycle

    func attach() {
        generation += 1
        let gen = generation
        teardown()
        link = retryAttempt == 0 ? .connecting : .reconnecting
        let afterSeq = (rebuilding ?? state).lastSeq
        let service = self.service
        let chatId = self.chatId
        streamTask = Task { [weak self] in
            if afterSeq == 0, let (snapshot, _) = try? await service.detail(chatId: chatId) {
                guard let self, self.generation == gen else { return }
                if self.rebuilding != nil {
                    if self.rebuilding?.snapshot == nil { self.rebuilding?.snapshot = snapshot }
                } else if self.state.snapshot == nil {
                    self.state.snapshot = snapshot
                }
            }
            let frames = await service.openStream(chatId: chatId, afterSeq: afterSeq)
            for await frame in frames {
                guard let self, self.generation == gen else { return }
                self.receive(frame, generation: gen)
            }
            // 流未带 .closed 就结束（被取消以外）：同样按断线处理
            guard let self, self.generation == gen, !Task.isCancelled else { return }
            self.receive(.closed(status: nil), generation: gen)
        }
    }

    func suspend() {
        generation += 1
        teardown()
        flushNow()
        remember()
        link = .suspended
    }

    func resume() {
        guard link == .suspended else { return }
        retryAttempt = 0
        attach()
    }

    /// 手动重连（「对话还没开始」页的「重新连接」：电脑端开始对话后再连一次）。
    func reconnect() {
        chatNotFound = false
        retryAttempt = 0
        attach()
    }

    func detach() {
        generation += 1
        teardown()
        flushNow()
        remember()
    }

    /// 留住当前画面给下次打开（还没同步完的旧画面不重复存）。
    private func remember() {
        if rebuilding == nil { cache?.store(state, for: cacheKey) }
    }

    // MARK: - Frames

    private func receive(_ frame: AcpFrame, generation gen: Int) {
        switch frame {
        case .closed(let status):
            flushNow()
            if rebuilding == nil { state.apply(frame) } else { rebuilding?.apply(frame) }
            if status == 503 { link = .hostUnavailable }
            if status == 403 { readOnly = true }
            if status == 401 { link = .failed(APIError.tokenRejected.localizedDescription) }
            // 404 = 电脑端已没有这个对话的事件环（app 重启 / 已回收）：重连永远不会成功，停在可读的失败态。
            if status == 404 {
                generation += 1
                teardown()
                chatNotFound = true
                cache?.remove(cacheKey)
                // 只有上次的画面、电脑端已经没有这个对话：不留着旧内容，换成说明页
                if rebuilding != nil {
                    state = AcpChatState(snapshot: state.snapshot)
                    rebuilding = AcpChatState()
                }
                link = .failed("对话已不存在（电脑端可能已重启）")
                return
            }
            scheduleRetry(slow: status == 503 || status == 401)
        case .synchronized:
            pending.append(frame)
            flushNow()
            link = .live
            retryAttempt = 0
            #if DEBUG
            AcpDebugHooks.onLive(self)
            #endif
        default:
            pending.append(frame)
            scheduleFlush()
        }
    }

    /// 合批：流式 chunk 每帧都触发 @Observable 变更就是渲染风暴，攒 16ms 一次性进 reducer。
    private func scheduleFlush() {
        guard flushTask == nil else { return }
        let interval = flushInterval
        flushTask = Task { [weak self] in
            try? await Task.sleep(for: interval)
            guard !Task.isCancelled else { return }
            self?.flushNow()
        }
    }

    func flushNow() {
        flushTask?.cancel()
        flushTask = nil
        guard !pending.isEmpty else { return }
        var next = rebuilding ?? state
        for frame in pending { next.apply(frame) }
        pending.removeAll()
        if rebuilding != nil {
            guard next.synchronized else {
                rebuilding = next
                return
            }
            rebuilding = nil
        }
        #if DEBUG
        let known = Set(state.pendingPermissions.map(\.requestKey))
        let fresh = next.pendingPermissions.map(\.requestKey).filter { !known.contains($0) }
        #endif
        state = next
        #if DEBUG
        for key in fresh { AcpDebugHooks.onPermission(self, requestKey: key) }
        AcpDebugHooks.dump(self)
        #endif
    }

    #if DEBUG
    /// 联调：模拟 WS 断线（与真实断线同一条重连 + afterSeq 续传路径）。
    func debugSimulateDrop() {
        guard link == .live else { return }
        log.info("debug: simulate drop at lastSeq=\(self.state.lastSeq, privacy: .public)")
        receive(.closed(status: nil), generation: generation)
    }
    #endif

    private func scheduleRetry(slow: Bool) {
        generation += 1
        let gen = generation
        teardown()
        let seconds = slow ? 10 : min(30, 1 << min(retryAttempt, 5))
        retryAttempt += 1
        if case .failed = link {} else if link != .hostUnavailable { link = .reconnecting }
        log.info("retry in \(seconds, privacy: .public)s afterSeq=\(self.state.lastSeq, privacy: .public)")
        retryTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard let self, self.generation == gen else { return }
            self.attach()
        }
    }

    private func teardown() {
        streamTask?.cancel()
        streamTask = nil
        retryTask?.cancel()
        retryTask = nil
    }

    // MARK: - Actions

    @discardableResult
    func send(_ text: String, images: [PromptImage] = []) async -> SendOutcome {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty else { return .blocked("没有要发送的内容") }
        if let reason = sendBlockedReason { return .blocked(reason) }
        flushNow()
        let promptId = "ios-\(UUID().uuidString.lowercased())"
        state.addLocalUser(trimmed, promptId: promptId, images: images.map(\.chatImage))
        let context = pendingHandoff?.context
        let error = await performCapturing { [service, chatId] in
            if let context {
                try await service.prompt(chatId: chatId, text: trimmed, images: images, promptId: promptId, context: context)
            } else {
                try await service.prompt(chatId: chatId, text: trimmed, images: images, promptId: promptId)
            }
        }
        guard let error else {
            if pendingHandoff != nil { dismissHandoff() }
            return .sent
        }
        state.markPromptFailed(promptId: promptId, error: error)
        return .failed(error)
    }

    /// 附件入口是否可用（引擎 promptCapabilities.image / 只读 / 会话状态）。
    func attachmentAvailability(engineLabel: String) -> ChatAttachmentAvailability {
        ChatAttachmentAvailability.evaluate(snapshot: state.snapshot, readOnly: readOnly, engineLabel: engineLabel)
    }

    func cancelTurn() async {
        await perform { [service, chatId] in try await service.cancel(chatId: chatId) }
    }

    func setMode(_ id: String) async {
        await perform { [service, chatId] in try await service.setMode(chatId: chatId, modeId: id) }
    }

    func setModel(_ id: String) async {
        await perform { [service, chatId] in try await service.setModel(chatId: chatId, modelId: id) }
    }

    func setConfigOption(_ configId: String, value: String) async {
        await perform { [service, chatId] in
            try await service.setConfigOption(chatId: chatId, configId: configId, value: value)
        }
    }

    func stop() async {
        await perform { [service, chatId] in try await service.stop(chatId: chatId) }
    }

    func respondPermission(_ key: String, optionId: String?) async {
        guard let i = state.pendingPermissions.firstIndex(where: { $0.requestKey == key }),
              !state.pendingPermissions[i].responding else { return }
        state.pendingPermissions[i].responding = true
        state.pendingPermissions[i].error = nil
        let error = await performCapturing { [service, chatId] in
            try await service.respondPermission(chatId: chatId, requestKey: key, optionId: optionId)
        }
        // 成功才出队；失败保留原卡供重试（与桌面同）。permission_resolved 也会移除，幂等。
        if let error, let j = state.pendingPermissions.firstIndex(where: { $0.requestKey == key }) {
            state.pendingPermissions[j].responding = false
            state.pendingPermissions[j].error = error
        } else if error == nil {
            state.resolvePermission(key)
        }
    }

    func respondQuestion(_ key: String, response: JSONValue) async {
        guard let i = state.pendingQuestions.firstIndex(where: { $0.requestKey == key }),
              !state.pendingQuestions[i].responding else { return }
        state.pendingQuestions[i].responding = true
        let error = await performCapturing { [service, chatId] in
            try await service.respondElicitation(chatId: chatId, requestKey: key, response: response)
        }
        if let error, let j = state.pendingQuestions.firstIndex(where: { $0.requestKey == key }) {
            state.pendingQuestions[j].responding = false
            state.pendingQuestions[j].error = error
        } else if error == nil {
            state.resolveQuestion(key)
        }
    }

    func clearActionError() { actionError = nil }

    // MARK: - 换引擎（上下文交接）

    func engines() async throws -> [AcpEngineInfo] { try await service.engines() }

    /// 同桌面 `canSwitchEngine`：就绪、没在生成、没有待处理审批 / 提问、非只读；Bot 对话不切。
    var canSwitchEngine: Bool {
        !readOnly && link == .live && state.phase == .ready && !busy && !switchingEngine
            && state.pendingPermissions.isEmpty && state.pendingQuestions.isEmpty && ChatHandoff.supports(chatId: chatId)
    }

    /// 换到 `target` 继续：电脑端同目录新开目标引擎对话并回交接摘要；摘要记进 `ChatHandoffStore`，
    /// 等用户在新对话里发下一条消息时挂在前面。原对话保持不动。返回新对话（失败时 nil，原因进 actionError）。
    func switchEngine(to target: AcpEngineInfo, sourceTitle: String) async -> ChatHandoffResult? {
        let current = state.snapshot?.engineId ?? ""
        guard canSwitchEngine, target.id != current else { return nil }
        switchingEngine = true
        defer { switchingEngine = false }
        flushNow()
        let items = ChatHandoff.transcriptItems(state.items)
        do {
            let result = try await service.handoff(sourceChatId: chatId, targetEngineId: target.id, items: items,
                                                   dryRun: false)
            guard let next = result.chatId else {
                actionError = "电脑端没有返回新对话"
                return nil
            }
            handoffs.set(PendingHandoff(context: result.context, fromLabel: result.fromLabel, toLabel: result.toLabel,
                                        sourceChatId: chatId, sourceEngineId: current, sourceTitle: sourceTitle,
                                        createdAt: Date()), for: next)
            return result
        } catch let error as AcpError {
            if case .readOnly = error { readOnly = true }
            if case .hostUnavailable = error { link = .hostUnavailable }
            actionError = error.localizedDescription
        } catch {
            actionError = error.localizedDescription
        }
        return nil
    }

    /// 不再携带交接摘要（横幅上关掉 / 已随消息发出）。
    func dismissHandoff() {
        handoffs.clear(chatId)
        pendingHandoff = nil
    }

    private func perform(_ body: @escaping @Sendable () async throws -> Void) async {
        if let error = await performCapturing(body) { actionError = error }
    }

    /// 执行写操作；403 → 切只读；返回错误文案（nil = 成功）。
    private func performCapturing(_ body: @escaping @Sendable () async throws -> Void) async -> String? {
        busy = true
        defer { busy = false }
        do {
            try await body()
            return nil
        } catch let error as AcpError {
            if case .readOnly = error { readOnly = true }
            if case .hostUnavailable = error { link = .hostUnavailable }
            return error.localizedDescription
        } catch {
            return error.localizedDescription
        }
    }
}
