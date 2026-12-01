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

    /// 默认适配本机、但本端还没发出过网格：这期间快照 / 实时流带来的电脑端网格是「原本的尺寸」，
    /// 不是电脑端收回，不能据此关掉适配。
    @ObservationIgnored private var claimPending = false

    init(sessionId: String, api: APIClient, canWrite: Bool, fitByDefault: Bool = TerminalFitDefault.isOn) {
        self.sessionId = sessionId
        self.api = api
        self.canWrite = canWrite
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
        Task { [weak self] in
            guard let self else { return }
            do {
                let restored = try await self.loadSnapshot()
                guard self.generation == gen, self.resyncToken == token else { return }
                log.info("snapshot applied gen=\(gen, privacy: .public) endSeq=\(restored.endSeq ?? 0, privacy: .public)")
                self.apply(restored)
                // 不在这里清退避：REST 通 ≠ WS 通（WS 握不上时快照照样成功，会退化成 1s 热循环）
                // WS 可能在快照途中已收到 exit；那时保持 exited
                if case .exited = self.phase {} else {
                    self.phase = .connected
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

    private struct Restored {
        var plan: TerminalReplayPlan.Input
        var endSeq: UInt64?
    }

    private func loadSnapshot() async throws -> Restored {
        do {
            if let r = try await api.recoverySnapshot(sessionId, maxDelta: TerminalReplayPlan.mobileMaxDelta) {
                let plan = TerminalReplayPlan.Input(photo: r.checkpoint?.snapshotAnsi, photoGeometry: r.photoGeometry,
                                                    delta: r.delta, deltaGeometry: r.geometry,
                                                    deltaResizes: r.deltaResizes ?? [])
                // 旧版电脑端不认 maxDelta：本地照同一规则截（照片过旧时 delta 可达数 MB，从头重放要好几秒）
                return Restored(plan: TerminalReplayPlan.trimmed(plan, maxDelta: TerminalReplayPlan.mobileMaxDelta),
                                endSeq: r.endSeq)
            }
            return Restored(plan: .init(delta: ""), endSeq: nil)
        } catch APIError.http(404, _) {
            let legacy = try await api.replaySnapshot(sessionId)
            return Restored(plan: .init(delta: legacy?.data ?? ""), endSeq: nil)
        }
    }

    private func apply(_ restored: Restored) {
        let plan = restored.plan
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
        applyLocalFit()
    }

    private func handle(_ event: TerminalEvent, generation gen: Int) {
        switch event {
        case .opened:
            backoff.reset() // WS 握手成功才算连上
        case .output(let data, let endSeq, let geometry):
            backoff.reset()
            // 快照前缓冲的帧不换网格：快照末尾网格已含这些 resize
            if let geometry, sequencer.snapshotEnd != nil { adoptRemoteGeometry(geometry) }
            if let text = sequencer.accept(.init(data: data, endSeq: endSeq)), !text.isEmpty {
                sink?.write(text)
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

    private func scheduleRetry() {
        if case .exited = phase { return }
        generation += 1
        let gen = generation
        teardown()
        let seconds = backoff.next()
        phase = .reconnecting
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
    /// 调试：`-mockMirror YES` 时样例布局里的会话不连 WS，直接把样例输出写进终端（离线截图 / UI 调试）。
    fileprivate func attachMockIfNeeded() -> Bool {
        guard UserDefaults.standard.bool(forKey: "mockMirror") else { return false }
        // `-mockTermCols N`：模拟电脑端 N 列的宽 PTY（含窗口内 resize），验证镜像不折行 / 不错位
        let wide = UserDefaults.standard.integer(forKey: "mockTermCols")
        if wide >= 20, let plan = MirrorFixture.wideTerminalReplay(sessionId, cols: wide) {
            apply(Restored(plan: plan, endSeq: nil))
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

/// 终端渲染端抽象（SwiftTerm 视图实现；测试可替换）。
@MainActor
protocol TerminalSink: AnyObject {
    func reset(geometry: TerminalGeometry?)
    /// 换网格（必须同步生效：紧随其后的 write 按新网格解析）。
    func resize(geometry: TerminalGeometry)
    func write(_ text: String)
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
