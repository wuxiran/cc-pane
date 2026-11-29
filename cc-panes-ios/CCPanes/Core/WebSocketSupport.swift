import Foundation
import os

/// 两条 WS（终端 / ACP 对话）共用的连接保活：握手超时 + 25s 心跳。
/// 握手超时与空闲超时分开：握手 10s 不 open 即放弃；open 之后靠心跳判活（URLRequest 的
/// timeoutInterval 在 WS 上是空闲超时，设成 10s 会把安静的终端掐掉，见 APIClient.webSocketIdleTimeout）。
enum WebSocketKeepAlive {
    static let pingInterval: Duration = .seconds(25)
    static let pongTimeout: Duration = .seconds(10)
    static let handshakeTimeout: Duration = .seconds(10)

    /// 每隔 `interval` 调一次 `ping`；ping 失败（含超时）即返回 true，被取消返回 false。
    static func run(interval: Duration = pingInterval,
                    ping: @escaping @Sendable () async -> Bool) async -> Bool {
        while !Task.isCancelled {
            do { try await Task.sleep(for: interval) } catch { return false }
            if Task.isCancelled { return false }
            if await !ping() { return !Task.isCancelled }
        }
        return false
    }

    /// 发一次 ping，`timeout` 内没收到 pong 视为失败（死连接上 pong 回调可能永远不来）。
    static func ping(_ task: URLSessionWebSocketTask, timeout: Duration = pongTimeout) async -> Bool {
        let once = OneShot()
        return await withCheckedContinuation { continuation in
            let timer = Task {
                try? await Task.sleep(for: timeout)
                if once.claim() { continuation.resume(returning: false) }
            }
            task.sendPing { error in
                timer.cancel()
                if once.claim() { continuation.resume(returning: error == nil) }
            }
        }
    }

    /// 握手看门狗：`timeout` 内 `signal` 未 open 就取消 task（receive 随即抛错 → closed）。
    static func watchHandshake(_ task: URLSessionWebSocketTask, signal: SocketOpenSignal,
                               timeout: Duration = handshakeTimeout) -> Task<Void, Never> {
        Task {
            try? await Task.sleep(for: timeout)
            guard !Task.isCancelled, !signal.isOpen else { return }
            task.cancel(with: .goingAway, reason: nil)
        }
    }
}

/// 只允许第一次 claim 成功（continuation 只能 resume 一次）。
final class OneShot: Sendable {
    private let state = OSAllocatedUnfairLock(initialState: false)
    func claim() -> Bool {
        state.withLock { done in
            if done { return false }
            done = true
            return true
        }
    }
}

/// didOpen 信号：delegate 在 URLSession 队列上 fire，socket 的事件流在 open() 里订阅。
final class SocketOpenSignal: Sendable {
    private struct State {
        var open = false
        var handler: (@Sendable () -> Void)?
    }
    private let state = OSAllocatedUnfairLock(initialState: State())

    var isOpen: Bool { state.withLock(\.open) }

    /// 订阅；已经 open 过则立即回调一次。
    func onOpen(_ handler: @escaping @Sendable () -> Void) {
        let fireNow = state.withLock { s -> Bool in
            s.handler = handler
            return s.open
        }
        if fireNow { handler() }
    }

    func fire() {
        let handler = state.withLock { s -> (@Sendable () -> Void)? in
            guard !s.open else { return nil }
            s.open = true
            return s.handler
        }
        handler?()
    }
}

/// WS 会话 delegate：记录开 / 关（错误只记 domain/code），并把 didOpen 转给 signal。
final class SocketLifecycleDelegate: NSObject, URLSessionWebSocketDelegate, Sendable {
    let signal = SocketOpenSignal()
    private let log: Logger

    init(category: String) {
        log = Logger(subsystem: "com.ccpanes.ios", category: category)
    }

    func urlSession(_ session: URLSession, webSocketTask: URLSessionWebSocketTask, didOpenWithProtocol protocol: String?) {
        log.info("ws opened")
        signal.fire()
    }

    func urlSession(_ session: URLSession, webSocketTask: URLSessionWebSocketTask,
                    didCloseWith closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?) {
        log.info("ws closed code=\(closeCode.rawValue, privacy: .public)")
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        let status = (task.response as? HTTPURLResponse)?.statusCode ?? -1
        log.info("ws task complete error=\(LogRedaction.describe(error), privacy: .public) status=\(status, privacy: .public)")
    }
}
