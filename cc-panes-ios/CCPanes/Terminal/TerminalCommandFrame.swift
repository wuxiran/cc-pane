import Foundation

/// 逻辑命令首次发送时生成 ID。重传同一命令应复用编码后的帧。
enum TerminalCommandFrame {
    static func encode(_ command: [String: Any]) throws -> String {
        var payload = command
        payload["version"] = 1
        payload["requestId"] = UUID().uuidString
        let data = try JSONSerialization.data(withJSONObject: payload)
        return String(decoding: data, as: UTF8.self)
    }
}
