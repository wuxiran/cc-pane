import Foundation
import os

private let log = Logger(subsystem: "com.ccpanes.ios", category: "acp-socket")

/// `/ws/acp/{chatId}?afterSeq=N`：只读下行（event / reset / synchronized）。
/// 私网地址经 DirectRoute 绕过系统代理（否则 WS 升级被代理断开）。
/// 保活：握手 10s 超时 + 25s ping 心跳，失败按 closed 处理（见 WebSocketKeepAlive）。
final class AcpSocket: @unchecked Sendable {
    private let task: URLSessionWebSocketTask
    private let session: URLSession
    private let delegate = SocketLifecycleDelegate(category: "acp-socket")

    init(request: URLRequest) {
        let config = URLSessionConfiguration.default
        config.httpShouldSetCookies = false // Cookie 头已手动带上
        if let url = request.url { DirectRoute.configure(config, for: url) }
        session = URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
        task = session.webSocketTask(with: request)
        task.maximumMessageSize = 16 * 1024 * 1024
    }

    func open() -> AsyncStream<AcpFrame> {
        let task = self.task
        let session = self.session
        let signal = delegate.signal
        return AsyncStream { continuation in
            let watchdog = WebSocketKeepAlive.watchHandshake(task, signal: signal)
            let receiver = Task {
                while !Task.isCancelled {
                    do {
                        let message = try await task.receive()
                        if let frame = Self.parse(message) { continuation.yield(frame) }
                    } catch {
                        let status = (task.response as? HTTPURLResponse)?.statusCode
                        // 只记 domain/code：错误描述里带完整 WS 地址（含 ?token=）
                        log.info("acp ws closed status=\(status ?? -1, privacy: .public) error=\(LogRedaction.describe(error), privacy: .public)")
                        continuation.yield(.closed(status: status))
                        break
                    }
                }
                continuation.finish()
            }
            let heartbeat = Task {
                guard await WebSocketKeepAlive.run(ping: { await WebSocketKeepAlive.ping(task) }) else { return }
                log.error("acp ws heartbeat failed")
                task.cancel(with: .goingAway, reason: nil) // receive 随即抛错 → closed
            }
            continuation.onTermination = { _ in
                receiver.cancel()
                heartbeat.cancel()
                watchdog.cancel()
                task.cancel(with: .goingAway, reason: nil)
                session.finishTasksAndInvalidate()
            }
            task.resume()
        }
    }

    static func parse(_ message: URLSessionWebSocketTask.Message) -> AcpFrame? {
        switch message {
        case .string(let text): AcpFrame.parse(Data(text.utf8))
        case .data(let data): AcpFrame.parse(data)
        @unknown default: nil
        }
    }
}
