import Foundation
import os

private let log = Logger(subsystem: "com.ccpanes.ios", category: "terminal-socket")

/// 服务端 → 客户端的终端帧（/ws/{sessionId} 文本 JSON）。
enum TerminalEvent: Sendable, Equatable {
    /// WS 握手完成（didOpen）：连接已被证明可用，重连退避据此清零。
    case opened
    /// `geometry`：PTY 刚被 resize 成的网格（只在 resize 后第一批带；旧服务端不发）。
    case output(String, endSeq: UInt64?, geometry: TerminalGeometry? = nil)
    case exit(Int?)
    case desync
    case closed
}

/// 终端会话的双向通道（真电脑 = `/ws/{sessionId}` 的 `TerminalSocket`，演示电脑 = 进程内 `DemoTerminalChannel`）。
protocol TerminalChannel: AnyObject, Sendable {
    /// 打开连接并返回事件流；流结束即连接关闭。
    func open() -> AsyncStream<TerminalEvent>
    func sendInput(_ data: String)
    func sendResize(cols: Int, rows: Int)
    func close()
}

enum TerminalChannels {
    /// 按地址选通道：演示电脑不建 WebSocket。
    static func open(sessionId: String, api: APIClient) -> any TerminalChannel {
        if DemoMode.isDemo(api.baseURL) { return DemoTerminalChannel(sessionId: sessionId) }
        return TerminalSocket(request: api.terminalSocketRequest(sessionId: sessionId))
    }
}

/// /ws/{sessionId}：下行 output/exit/desync，上行 input/resize。
/// 用 URLSessionWebSocketTask（原生 permessage-deflate、大帧，t3code 同款理由）。
/// 保活：握手 10s 超时 + 25s ping 心跳，失败按 closed 处理（见 WebSocketKeepAlive）。
final class TerminalSocket: TerminalChannel, @unchecked Sendable {
    private let task: URLSessionWebSocketTask
    private let session: URLSession
    private let delegate = SocketLifecycleDelegate(category: "terminal-socket")

    init(request: URLRequest) {
        let config = URLSessionConfiguration.default
        config.httpShouldSetCookies = false // Cookie 头已手动带上
        if let url = request.url { DirectRoute.configure(config, for: url) }
        session = URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
        task = session.webSocketTask(with: request)
        task.maximumMessageSize = 64 * 1024 * 1024
    }

    /// 打开连接并返回事件流；流结束即连接关闭。
    func open() -> AsyncStream<TerminalEvent> {
        let task = self.task
        let signal = delegate.signal
        return AsyncStream { continuation in
            signal.onOpen { continuation.yield(.opened) }
            let watchdog = WebSocketKeepAlive.watchHandshake(task, signal: signal)
            let receiver = Task {
                while !Task.isCancelled {
                    do {
                        let message = try await task.receive()
                        if let event = Self.parse(message) { continuation.yield(event) }
                    } catch {
                        log.error("ws receive failed: \(LogRedaction.describe(error), privacy: .public)")
                        break
                    }
                }
                continuation.yield(.closed)
                continuation.finish()
            }
            let heartbeat = Task {
                guard await WebSocketKeepAlive.run(ping: { await WebSocketKeepAlive.ping(task) }) else { return }
                log.error("ws heartbeat failed")
                task.cancel(with: .goingAway, reason: nil) // receive 随即抛错 → closed
            }
            continuation.onTermination = { _ in
                receiver.cancel()
                heartbeat.cancel()
                watchdog.cancel()
            }
            task.resume()
        }
    }

    func sendInput(_ data: String) { send(["type": "input", "data": data]) }

    func sendResize(cols: Int, rows: Int) { send(["type": "resize", "cols": cols, "rows": rows]) }

    func close() {
        task.cancel(with: .goingAway, reason: nil)
        session.finishTasksAndInvalidate()
    }

    private func send(_ command: [String: Any]) {
        var payload = command
        payload["version"] = 1
        payload["requestId"] = UUID().uuidString
        guard let data = try? JSONSerialization.data(withJSONObject: payload),
              let text = String(data: data, encoding: .utf8) else { return }
        task.send(.string(text)) { _ in }
    }

    static func parseGeometry(_ value: Any?) -> TerminalGeometry? {
        guard let dict = value as? [String: Any],
              let cols = (dict["cols"] as? NSNumber)?.intValue,
              let rows = (dict["rows"] as? NSNumber)?.intValue,
              cols >= 2, rows >= 1 else { return nil }
        return TerminalGeometry(cols: cols, rows: rows)
    }

    static func parse(_ message: URLSessionWebSocketTask.Message) -> TerminalEvent? {
        let data: Data
        switch message {
        case .string(let text): data = Data(text.utf8)
        case .data(let d): data = d
        @unknown default: return nil
        }
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let type = obj["type"] as? String else { return nil }
        switch type {
        case "output":
            let seq = (obj["endSeq"] as? NSNumber)?.uint64Value
            return .output(obj["data"] as? String ?? "", endSeq: seq, geometry: parseGeometry(obj["geometry"]))
        case "exit":
            return .exit((obj["exitCode"] as? NSNumber)?.intValue)
        case "killed", "sessionKilled":
            return .exit(nil)
        case "desync":
            return .desync
        default:
            return nil
        }
    }
}
