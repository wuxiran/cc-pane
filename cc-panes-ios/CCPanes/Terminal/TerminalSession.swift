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
    /// 共享 PTY 当前网格（来自快照几何；本端 resize 后更新）。
    private(set) var ptyGeometry: TerminalGeometry?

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

    init(sessionId: String, api: APIClient, canWrite: Bool) {
        self.sessionId = sessionId
        self.api = api
        self.canWrite = canWrite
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
                if case .exited = self.phase {} else { self.phase = .connected }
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

    /// 「适配手机」：把共享 PTY 改成本端网格（会影响电脑端同一会话的排版）。
    func resizePty(cols: Int, rows: Int) {
        guard isInteractive, cols >= 2, rows >= 1 else { return }
        log.info("resize pty to \(cols, privacy: .public)x\(rows, privacy: .public)")
        socket?.sendResize(cols: cols, rows: rows)
        ptyGeometry = TerminalGeometry(cols: cols, rows: rows)
    }

    // MARK: - Internals

    private struct Restored {
        var photo: String?
        var delta: String
        var endSeq: UInt64?
        var geometry: TerminalGeometry?
    }

    private func loadSnapshot() async throws -> Restored {
        do {
            if let r = try await api.recoverySnapshot(sessionId) {
                return Restored(photo: r.checkpoint?.snapshotAnsi, delta: r.delta, endSeq: r.endSeq, geometry: r.geometry)
            }
            return Restored(photo: nil, delta: "", endSeq: nil, geometry: nil)
        } catch APIError.http(404, _) {
            let legacy = try await api.replaySnapshot(sessionId)
            return Restored(photo: nil, delta: legacy?.data ?? "", endSeq: nil, geometry: nil)
        }
    }

    private func apply(_ restored: Restored) {
        if let geometry = restored.geometry { ptyGeometry = geometry }
        sink?.reset(geometry: ptyGeometry)
        if let photo = restored.photo, !photo.isEmpty { sink?.write(photo) }
        if !restored.delta.isEmpty { sink?.write(restored.delta) }
        let backlog = sequencer.snapshotApplied(endSeq: restored.endSeq)
        if !backlog.isEmpty { sink?.write(backlog) }
    }

    private func handle(_ event: TerminalEvent, generation gen: Int) {
        switch event {
        case .opened:
            backoff.reset() // WS 握手成功才算连上
        case .output(let data, let endSeq):
            backoff.reset()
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
        guard UserDefaults.standard.bool(forKey: "mockMirror"),
              let lines = MirrorFixture.terminalScreen(sessionId) else { return false }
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
