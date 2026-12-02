import Foundation
import Observation
import os

private let log = Logger(subsystem: "com.ccpanes.ios", category: "terminal-session")

/// 单个会话的终端状态机：连 WS（缓冲）→ 取恢复快照 → 去重拼接 → 实时流。
/// 每次 attach 一个新世代，迟到的旧连接/旧快照一律丢弃。
@MainActor
@Observable
final class TerminalSession {
    enum Phase: Equatable {
        case connecting, reconnecting, connected, suspended, exited(Int?), failed(String)
    }

    let sessionId: String
    let canWrite: Bool
    private(set) var phase: Phase = .connecting
    /// 共享 PTY 当前网格（快照几何 + 实时流里随输出下发的 resize；本端 resize 后更新）。
    /// 本端终端网格恒等于它——窗格放不下时缩字号（到可读下限为止）/ 滚动，绝不按窗格宽度重新折行。
    private(set) var ptyGeometry: TerminalGeometry?
    /// 「适配本机」：把共享 PTY 改成本机窗格网格，窗格尺寸变化时跟随。
    /// 电脑端改回尺寸（重新聚焦该会话会按电脑尺寸 resize）即视为收回，自动关闭；
    /// 关闭 / 离开时不主动改回。
    private(set) var fitsLocal = false
    /// 跟随电脑尺寸时网格明显放不满本机窗格（TerminalContainer 回报）。
    private(set) var underfillsPane = false
    /// 跟随电脑尺寸时网格在最小可读字号下仍放不下、要滚动才能看全（TerminalContainer 回报）。
    private(set) var overflowsPane = false
    /// 该不该给出「适配本机」入口：有写权限、已连上、未适配，且明显放不满或放不下。
    var suggestsFitLocal: Bool { isInteractive && !fitsLocal && (underfillsPane || overflowsPane) }

    /// 终端渲染接收端：reset 清屏，write 写入 VT 文本。由 TerminalHost 绑定。
    @ObservationIgnored var sink: TerminalSink?

    @ObservationIgnored private let api: APIClient
    @ObservationIgnored private var socket: TerminalSocket?
    @ObservationIgnored private var streamTask: Task<Void, Never>?
    @ObservationIgnored private var retryTask: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var backoff = ReconnectBackoff()
    @ObservationIgnored private var resyncToken = 0
    @ObservationIgnored private var sequencer = OutputSequencer()
    /// 本机窗格以舒适字号能容纳的网格（TerminalContainer 布局时上报）。
    @ObservationIgnored private var localGrid: TerminalGeometry?
    /// 最近一次由本端发出的 PTY 尺寸：回声不算电脑端收回。
    @ObservationIgnored private var lastSentGrid: TerminalGeometry?
    @ObservationIgnored private var localFitTask: Task<Void, Never>?
    /// 手机上的历史是否完整（列表顶部「加载更早的输出」按它显示）。
    enum HistoryState: Equatable { case partial, loading, complete }
    private(set) var history: HistoryState = .partial

    /// 当前输出流的 epoch（来自快照）。
    @ObservationIgnored private var epoch: String?
    /// 后台补全历史期间记下的实时帧（补全快照末尾之后的部分要接在新画面后面）；nil = 没在补。
    @ObservationIgnored private var liveLog: [OutputSequencer.OutputFrame]?

    /// 默认适配本机、但本端还没发出过网格：这期间快照 / 实时流带来的电脑端网格是「原本的尺寸」，
    /// 不是电脑端收回，不能据此关掉适配。
    @ObservationIgnored private var claimPending = false

    /// 断网中：重试已暂停，等网络恢复（界面显示「网络不可用」而不是一直转圈）。
    private(set) var waitingForNetwork = false
    @ObservationIgnored private let network: NetworkMonitor

    init(sessionId: String, api: APIClient, canWrite: Bool, fitByDefault: Bool = TerminalFitDefault.isOn,
         network: NetworkMonitor = .shared) {
        self.sessionId = sessionId
        self.api = api
        self.canWrite = canWrite
        self.network = network
        waitingForNetwork = !network.isAvailable
        network.addListener { [weak self] event in
            guard let self else { return false }
            self.networkChanged(event)
            return true
        }
        // iPad 新建的会话：按窗格网格创建，默认适配本机（创建网格算本端发出的，不算电脑端收回）
        if canWrite, let grid = TerminalLaunchFit.launchGrid(for: sessionId) {
            fitsLocal = true
            lastSentGrid = grid
        } else if canWrite, fitByDefault {
            fitsLocal = true
            claimPending = true
        }
    }

    var isInteractive: Bool { canWrite && phase == .connected }

    // MARK: - Lifecycle

    func attach() {
        if case .exited = phase { return }
        #if DEBUG
        if attachMockIfNeeded() { return }
        #endif
        generation += 1
        let gen = generation
        log.info("attach gen=\(gen, privacy: .public)")
        teardown()
        phase = backoff.attempt == 0 ? .connecting : .reconnecting
        sequencer.reset()

        // 1) 先连 WS 并缓冲，保证快照与实时流之间没有缺口
        let socket = TerminalSocket(request: api.terminalSocketRequest(sessionId: sessionId))
        self.socket = socket
        let events = socket.open()
        streamTask = Task { [weak self] in
            for await event in events {
                guard let self, self.generation == gen else { return }
                self.handle(event, generation: gen)
            }
        }

        // 2) 取快照，写入后冲刷缓冲
        resync(generation: gen)
    }

    /// 取快照并与缓冲中的实时帧拼接。desync 时在同一条 WS 上原地重做，不断线重连
    /// （整条重连在高频输出下会陷入「desync→重连→desync」循环，期间无法输入/resize）。
    private func resync(generation gen: Int) {
        resyncToken += 1
        let token = resyncToken
        sequencer.reset()
        liveLog = nil
        // 已有画面（缓存 / 断线重连）：只要增量。没有：拉完整快照（照片 + 其后全部输出）。
        // 不能只拉尾部：Claude Code 等 TUI 只重画变了的格子，丢了底图（照片）只剩零碎改动，画面一片黑。
        let resume = sink?.resumePoint
        let progressive = sink?.loadsProgressively == true
        Task { [weak self] in
            guard let self else { return }
            do {
                let restored = try await self.loadSnapshot(maxDelta: nil, since: resume)
                guard self.generation == gen, self.resyncToken == token else { return }
                log.info("snapshot applied gen=\(gen, privacy: .public) endSeq=\(restored.endSeq ?? 0, privacy: .public) increment=\(restored.isIncrement, privacy: .public)")
                if progressive, !restored.isIncrement {
                    self.applyProgressively(restored, hadScreen: resume != nil)
                } else {
                    self.apply(restored, keepScreen: resume != nil)
                }
                if !restored.isIncrement {
                    // 回滚默认留 3000 行：输出很多时更早的行已被挤掉，顶部给「加载更早的输出」（放大回滚重放）
                    self.history = restored.plan.delta.utf16.count > TerminalReplayPlan.likelyOverflowsScrollback
                        ? .partial : .complete
                }
                // 不在这里清退避：REST 通 ≠ WS 通（WS 握不上时快照照样成功，会退化成 1s 热循环）
                // WS 可能在快照途中已收到 exit；那时保持 exited
                if case .exited = self.phase {} else {
                    self.phase = .connected
                    self.waitingForNetwork = false
                    // apply() 时还没连上（isInteractive 为假），适配本机要在这里补一次
                    self.applyLocalFit()
                }
            } catch let error as APIError where !error.isNetwork {
                guard self.generation == gen, self.resyncToken == token else { return }
                self.phase = .failed(error.localizedDescription)
                self.teardown()
            } catch {
                guard self.generation == gen, self.resyncToken == token else { return }
                self.scheduleRetry()
            }
        }
    }

    /// 「加载更早的输出」：把电脑上还留着的全部输出拉下来，在后台重建（期间照常显示 / 接收输出）。
    func loadAllHistory() {
        guard history != .loading, case .connected = phase else { return }
        loadEarlierHistory(generation: generation, token: resyncToken, maxDelta: nil)
    }

    /// 「刷新画面」：画面渲染不对时，丢掉手机上的缓存，从电脑重新拉快照重建。
    func refreshScreen() {
        sink?.noteSynced(nil)
        history = .partial
        attach()
    }

    func suspend() {
        generation += 1
        teardown()
        if case .exited = phase { return }
        phase = .suspended
    }

    func resume() {
        guard phase == .suspended else { return }
        backoff.reset()
        attach()
    }

    func detach() {
        generation += 1
        teardown()
    }

    // MARK: - Input

    func send(_ text: String) {
        guard isInteractive else { return }
        socket?.sendInput(text)
    }

    /// 把共享 PTY 改成指定网格（会影响电脑端同一会话的排版）。只读 / 未连上时忽略。
    func resizePty(cols: Int, rows: Int) {
        guard isInteractive, cols >= 2, rows >= 1 else { return }
        log.info("resize pty to \(cols, privacy: .public)x\(rows, privacy: .public)")
        let grid = TerminalGeometry(cols: cols, rows: rows)
        socket?.sendResize(cols: cols, rows: rows)
        lastSentGrid = grid
        if grid != ptyGeometry {
            ptyGeometry = grid
            sink?.resize(geometry: grid)
        }
    }

    /// 打开 / 关闭「适配本机」。关闭不改回 PTY（电脑端重新聚焦时自会按它的尺寸 resize）。
    func setFitsLocal(_ on: Bool) {
        fitsLocal = on && canWrite
        if !fitsLocal { claimPending = false }
        localFitTask?.cancel()
        if fitsLocal { applyLocalFit() }
    }

    /// 终端网格是否明显放不满窗格（布局变化时回报）。
    func paneOverflowChanged(_ overflows: Bool) {
        if overflowsPane != overflows { overflowsPane = overflows }
    }

    func paneUnderfillChanged(_ underfills: Bool) {
        if underfillsPane != underfills { underfillsPane = underfills }
    }

    /// 本机窗格网格变化（旋转 / 分栏 / 键盘）。适配本机时去抖后跟随。
    func localGridChanged(_ grid: TerminalGeometry) {
        guard grid != localGrid else { return }
        localGrid = grid
        guard fitsLocal else { return }
        localFitTask?.cancel()
        localFitTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled else { return }
            self?.applyLocalFit()
        }
    }

    private func applyLocalFit() {
        guard fitsLocal, isInteractive, let grid = localGrid else { return }
        TerminalLaunchFit.consume(sessionId)
        claimPending = false
        if grid == ptyGeometry {
            lastSentGrid = grid
            return
        }
        resizePty(cols: grid.cols, rows: grid.rows)
    }

    /// 服务端告知的 PTY 网格（快照末尾 / 实时流）。与本端发出的不一致 = 电脑端收回了尺寸。
    private func adoptRemoteGeometry(_ geometry: TerminalGeometry, sinkAlreadyApplied: Bool = false) {
        if fitsLocal, !claimPending, geometry != lastSentGrid, geometry != localGrid {
            log.info("pty resized elsewhere to \(geometry.cols, privacy: .public)x\(geometry.rows, privacy: .public): stop fitting local")
            fitsLocal = false
            localFitTask?.cancel()
        }
        let changed = geometry != ptyGeometry
        ptyGeometry = geometry
        if changed, !sinkAlreadyApplied { sink?.resize(geometry: geometry) }
    }

    // MARK: - Internals

    struct Restored {
        var plan: TerminalReplayPlan.Input
        var endSeq: UInt64?
        var epoch: String?
        /// 服务端只回了 `since` 之后的增量（接在已有画面后面写，不清屏）。
        var isIncrement = false

        /// 只拿到了尾部（没有照片、delta 用满了预算）：更早的历史还在电脑上。
        func mayHaveEarlierHistory(budget: Int) -> Bool {
            !isIncrement && (plan.photo ?? "").isEmpty && plan.delta.utf16.count >= budget * 9 / 10
        }
    }

    /// 取恢复快照。`since` 接得上时服务端只回增量；旧版电脑端不认 maxDelta / sinceSeq，本地照同一规则截。
    /// `maxDelta == nil`：要电脑上还留着的全部输出（照片 + 全部 delta，不截）。
    func loadSnapshot(maxDelta: Int?, since: TerminalResumePoint?) async throws -> Restored {
        do {
            if let r = try await api.recoverySnapshot(sessionId, maxDelta: maxDelta, since: since) {
                let plan = TerminalReplayPlan.Input(photo: r.checkpoint?.snapshotAnsi, photoGeometry: r.photoGeometry,
                                                    delta: r.delta, deltaGeometry: r.geometry,
                                                    deltaResizes: r.deltaResizes ?? [])
                let increment = since != nil && r.sinceSeq == since?.seq
                let trimmed = increment || maxDelta == nil ? plan : TerminalReplayPlan.trimmed(plan, maxDelta: maxDelta!)
                return Restored(plan: trimmed, endSeq: r.endSeq, epoch: r.checkpointEpoch, isIncrement: increment)
            }
            return Restored(plan: .init(delta: ""), endSeq: nil)
        } catch APIError.http(404, _) {
            let legacy = try await api.replaySnapshot(sessionId)
            return Restored(plan: .init(delta: legacy?.data ?? ""), endSeq: nil)
        }
    }

    /// `keepScreen`：已有画面（缓存）时不清屏——增量直接接着写；接不上时在后台重建后整体换上。
    private func apply(_ restored: Restored, keepScreen: Bool) {
        let plan = restored.plan
        epoch = restored.epoch
        if restored.isIncrement {
            // 增量：先把网格对到增量起点，再接着写
            if let start = TerminalReplayPlan.initialGeometry(plan), start != ptyGeometry {
                ptyGeometry = start
                sink?.resize(geometry: start)
            }
            for step in TerminalReplayPlan.steps(plan) {
                switch step {
                case .resize(let geometry): sink?.resize(geometry: geometry)
                case .write(let text): sink?.write(text)
                }
            }
            if let final = TerminalReplayPlan.finalGeometry(plan) { adoptRemoteGeometry(final, sinkAlreadyApplied: true) }
            let backlog = sequencer.snapshotApplied(endSeq: restored.endSeq)
            if !backlog.isEmpty { sink?.write(backlog) }
        } else if keepScreen, sink?.loadsProgressively == true {
            // 缓存接不上（会话重启 / 离开太久）：旧画面先留着，后台按新快照重建后换上
            if let final = TerminalReplayPlan.finalGeometry(plan) ?? TerminalReplayPlan.initialGeometry(plan) {
                adoptRemoteGeometry(final, sinkAlreadyApplied: true)
            }
            let backlog = sequencer.snapshotApplied(endSeq: restored.endSeq)
            sink?.rebase(plan, then: backlog)
        } else {
            // 旧服务端不带尺寸：沿用已知网格（无则回落按窗格自适应）
            let initial = TerminalReplayPlan.initialGeometry(plan) ?? ptyGeometry
            ptyGeometry = initial
            sink?.reset(geometry: initial)
            for step in TerminalReplayPlan.steps(plan) {
                switch step {
                case .resize(let geometry): sink?.resize(geometry: geometry)
                case .write(let text): sink?.write(text)
                }
            }
            if let final = TerminalReplayPlan.finalGeometry(plan) {
                adoptRemoteGeometry(final, sinkAlreadyApplied: true)
            }
            let backlog = sequencer.snapshotApplied(endSeq: restored.endSeq)
            if !backlog.isEmpty { sink?.write(backlog) }
        }
        noteSynced()
        applyLocalFit()
    }

    /// 阅读排版首次打开：有照片先把照片画上（几 KB，立即出画面），再在后台线程重放「照片 + 其后全部输出」，
    /// 建好后连同期间到达的实时输出一起换上。已有画面（缓存接不上）时旧画面先留着。
    private func applyProgressively(_ restored: Restored, hadScreen: Bool) {
        let plan = restored.plan
        epoch = restored.epoch
        if let final = TerminalReplayPlan.finalGeometry(plan) ?? TerminalReplayPlan.initialGeometry(plan) {
            adoptRemoteGeometry(final, sinkAlreadyApplied: true)
        }
        if !hadScreen, let photo = plan.photo, !photo.isEmpty {
            sink?.reset(geometry: plan.photoGeometry ?? TerminalReplayPlan.initialGeometry(plan))
            sink?.write(photo)
        }
        let backlog = sequencer.snapshotApplied(endSeq: restored.endSeq)
        sink?.rebase(plan, then: backlog)
        noteSynced()
        applyLocalFit()
    }

    /// 把当前同步位置告诉画面端（缓存续接用）。帧不带序号（旧 daemon）时作废，下次走完整快照。
    private func noteSynced() {
        guard let epoch, let seq = sequencer.snapshotEnd, seq > 0 else {
            sink?.noteSynced(nil)
            return
        }
        sink?.noteSynced(TerminalResumePoint(seq: seq, epoch: epoch))
    }

    /// 先显示了尾部：在后台拉完整（≤1M 码元）快照，建好后连同期间到达的实时输出一起换上。
    private func loadEarlierHistory(generation gen: Int, token: Int, maxDelta: Int?) {
        liveLog = []
        let before = history
        history = .loading
        Task { [weak self] in
            guard let self else { return }
            let full = try? await self.loadSnapshot(maxDelta: maxDelta, since: nil)
            guard self.generation == gen, self.resyncToken == token else { return }
            let frames = self.liveLog ?? []
            self.liveLog = nil
            guard let full, let end = full.endSeq, full.epoch == self.epoch else {
                self.history = before
                return
            }
            // 全量（不截）= 电脑上能给的都拿到了；1M 预算用满仍可能还有
            self.history = maxDelta == nil || !full.mayHaveEarlierHistory(budget: maxDelta!) ? .complete : .partial
            // 完整快照末尾之后才到的帧接在后面（之前的已含在快照里）
            var cursor = end
            var tail = ""
            for frame in frames {
                if let piece = OutputSequencer.trim(frame, after: cursor, buffered: true) { tail += piece }
                if let frameEnd = frame.endSeq { cursor = max(cursor, frameEnd) }
            }
            log.info("earlier history loaded gen=\(gen, privacy: .public) endSeq=\(end, privacy: .public)")
            self.sink?.rebase(full.plan, then: tail)
        }
    }

    private func handle(_ event: TerminalEvent, generation gen: Int) {
        switch event {
        case .opened:
            backoff.reset() // WS 握手成功才算连上
        case .output(let data, let endSeq, let geometry):
            backoff.reset()
            // 快照前缓冲的帧不换网格：快照末尾网格已含这些 resize
            if let geometry, sequencer.snapshotEnd != nil { adoptRemoteGeometry(geometry) }
            let frame = OutputSequencer.OutputFrame(data: data, endSeq: endSeq)
            if let text = sequencer.accept(frame), !text.isEmpty {
                sink?.write(text)
                liveLog?.append(frame)
                noteSynced()
            }
        case .exit(let code):
            // 不推进世代：快照若尚在途中仍应写入，让用户看到退出前的画面
            phase = .exited(code)
            socket?.close()
            socket = nil
        case .desync:
            log.info("desync gen=\(gen, privacy: .public): resync in place")
            resync(generation: gen)
        case .closed:
            if self.generation == gen { scheduleRetry() }
        }
    }

    /// 网络恢复 / 换路：正在重连的会话立即重连（清退避）；断网：暂停重试。
    func networkChanged(_ event: NetworkEvent) {
        switch event {
        case .recovered:
            waitingForNetwork = false
            guard Self.reattachesOnRecovery(phase) else { return }
            log.info("network recovered: reconnect now")
            backoff.reset()
            attach()
        case .lost:
            waitingForNetwork = true
            if phase == .reconnecting {
                // 停掉退避计时器，等恢复事件
                generation += 1
                teardown()
            }
        }
    }

    /// 网络恢复时哪些状态要立刻重连：重连中 / 连接中（网络错误都落在这两个状态；`.failed` 是非网络错误，重连也没用）。
    nonisolated static func reattachesOnRecovery(_ phase: Phase) -> Bool {
        phase == .reconnecting || phase == .connecting
    }

    private func scheduleRetry() {
        if case .exited = phase { return }
        generation += 1
        let gen = generation
        teardown()
        phase = .reconnecting
        // 断网时不空转：等 NetworkMonitor 的恢复事件
        if !network.isAvailable {
            waitingForNetwork = true
            return
        }
        let seconds = backoff.next()
        retryTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard let self, self.generation == gen else { return }
            self.attach()
        }
    }

    private func teardown() {
        if socket != nil { log.info("teardown closes socket") }
        streamTask?.cancel()
        streamTask = nil
        retryTask?.cancel()
        retryTask = nil
        socket?.close()
        socket = nil
    }
}

#if DEBUG
extension TerminalSession {
    /// 单测：attach / detach 次数的代理（每次都推进世代）。
    var generationForTesting: Int { generation }

    /// 调试：`-mockMirror YES` 时样例布局里的会话不连 WS，直接把样例输出写进终端（离线截图 / UI 调试）。
    fileprivate func attachMockIfNeeded() -> Bool {
        guard UserDefaults.standard.bool(forKey: "mockMirror") else { return false }
        // `-mockTermCols N`：模拟电脑端 N 列的宽 PTY（含窗口内 resize），验证镜像不折行 / 不错位
        let wide = UserDefaults.standard.integer(forKey: "mockTermCols")
        if wide >= 20, let plan = MirrorFixture.wideTerminalReplay(sessionId, cols: wide) {
            apply(Restored(plan: plan, endSeq: nil), keepScreen: false)
            phase = .connected
            // `-mockTermResizeAfter S`：S 秒后模拟电脑端把 PTY 改成 60% 宽（尺寸随输出下发）
            let after = UserDefaults.standard.double(forKey: "mockTermResizeAfter")
            if after > 0 {
                let target = TerminalGeometry(cols: max(20, wide * 6 / 10), rows: MirrorFixture.wideRows)
                Task { [weak self] in
                    try? await Task.sleep(for: .seconds(after))
                    guard let self else { return }
                    self.adoptRemoteGeometry(target)
                    self.sink?.write(MirrorFixture.wideRedraw(cols: target.cols))
                }
            }
            return true
        }
        guard let lines = MirrorFixture.terminalScreen(sessionId) else { return false }
        ptyGeometry = TerminalGeometry(cols: 64, rows: 30)
        sink?.reset(geometry: ptyGeometry)
        sink?.write(lines.joined(separator: "\r\n"))
        phase = .connected
        return true
    }
}
#endif

/// 输出流里的位置：epoch 内按 UTF-8 字节计的序号（与输出帧 endSeq 同口径）。
struct TerminalResumePoint: Equatable, Sendable {
    var seq: UInt64
    var epoch: String
}

/// 终端渲染端抽象（SwiftTerm 视图实现；测试可替换）。
@MainActor
protocol TerminalSink: AnyObject {
    func reset(geometry: TerminalGeometry?)
    /// 换网格（必须同步生效：紧随其后的 write 按新网格解析）。
    func resize(geometry: TerminalGeometry)
    func write(_ text: String)
    /// 画面已同步到的位置（缓存续接用）；nil = 没有可续接的画面。
    var resumePoint: TerminalResumePoint? { get }
    func noteSynced(_ point: TerminalResumePoint?)
    /// 能否先显示尾部、在后台补全更早的历史（阅读排版可以；SwiftTerm 视图按原样一次写完）。
    var loadsProgressively: Bool { get }
    /// 用另一份快照在后台重建画面，期间照常显示、照常接收 write，建好后无缝换上，再补 `tail`。
    func rebase(_ plan: TerminalReplayPlan.Input, then tail: String)
}

extension TerminalSink {
    var resumePoint: TerminalResumePoint? { nil }
    func noteSynced(_ point: TerminalResumePoint?) {}
    var loadsProgressively: Bool { false }
    func rebase(_ plan: TerminalReplayPlan.Input, then tail: String) {
        reset(geometry: TerminalReplayPlan.initialGeometry(plan))
        for step in TerminalReplayPlan.steps(plan) {
            switch step {
            case .resize(let geometry): resize(geometry: geometry)
            case .write(let text): write(text)
            }
        }
        if !tail.isEmpty { write(tail) }
    }
}

/// 终端重连退避：1、2、4…封顶 30s。只有 WS 真正连上（didOpen / 收到首帧）才清零——
/// 快照（REST）成功不算，否则「REST 通、WS 不通」时每次都从 1s 起跳，形成热循环。
struct ReconnectBackoff: Equatable, Sendable {
    private(set) var attempt = 0

    /// 本次重试前要等的秒数，并推进计数。
    mutating func next() -> Int {
        defer { attempt += 1 }
        return min(30, 1 << min(attempt, 5))
    }

    mutating func reset() { attempt = 0 }
}
