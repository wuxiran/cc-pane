import Foundation

/// 服务端对话记录 → 对话页条目（复用 Agent 对话的 ChatItem / 工具卡渲染）。
/// 工具调用与紧随其后的工具结果（无 toolName 的 tool 消息）合成一张卡。
enum TranscriptMapper {
    /// `openStatus`：末尾未完成调用的状态（in_progress = 在跑、pending = 等待确认，nil = 会话已停）。
    static func items(_ messages: [TranscriptMessageDTO], openStatus: String? = nil) -> [ChatItem] {
        var items: [ChatItem] = []
        var openTool: Int?
        for message in messages {
            switch message.role {
            case "user":
                items.append(ChatItem(id: message.id, kind: .user(message.text)))
                openTool = nil
            case "assistant":
                items.append(ChatItem(id: message.id, kind: .assistant(message.text)))
                openTool = nil
            case "reasoning":
                items.append(ChatItem(id: message.id, kind: .thought(message.text, done: true)))
            case "tool" where message.toolName == nil:
                if let index = openTool, case .toolCall(var call) = items[index].kind {
                    call.content.append(textPiece(message.text))
                    call.status = "completed"
                    items[index].kind = .toolCall(call)
                    openTool = nil
                }
            case "tool":
                items.append(ChatItem(id: message.id, kind: .toolCall(toolCall(message))))
                openTool = items.count - 1
            default:
                continue
            }
        }
        // 没等到结果的调用：只有对话末尾那一个跟随会话状态（在跑 / 等确认），其余按已结束显示。
        for index in items.indices {
            guard case .toolCall(var call) = items[index].kind, call.status == nil else { continue }
            call.status = index == items.count - 1 ? (openStatus ?? "completed") : "completed"
            items[index].kind = .toolCall(call)
        }
        return items
    }

    static func toolCall(_ message: TranscriptMessageDTO) -> AcpToolCall {
        let name = message.toolName ?? "工具"
        let input = parseObject(message.text)
        let summary = input.flatMap(summary(of:))
        var call = AcpToolCall(toolCallId: message.id,
                               title: summary.map { "\(name) · \($0)" } ?? name,
                               kind: kind(for: name))
        if let path = input?["file_path"]?.string ?? input?["path"]?.string { call.locations = [path] }
        if !message.text.isEmpty { call.content = [textPiece(message.text)] }
        return call
    }

    static func kind(for toolName: String) -> String {
        switch toolName.lowercased() {
        case "bash", "shell", "exec_command", "local_shell", "bashoutput": "execute"
        case "read", "view_image", "notebookread": "read"
        case "edit", "write", "multiedit", "apply_patch", "notebookedit": "edit"
        case "grep", "glob", "ls", "search": "search"
        case "webfetch", "websearch", "web_search": "fetch"
        case "task", "agent": "think"
        default: "other"
        }
    }

    private static func textPiece(_ text: String) -> JSONValue {
        .object(["type": .string("content"), "content": .object(["type": .string("text"), "text": .string(text)])])
    }

    private static func parseObject(_ text: String) -> JSONValue? {
        guard text.hasPrefix("{"), let data = text.data(using: .utf8),
              let value = try? JSONDecoder().decode(JSONValue.self, from: data), value.object != nil else { return nil }
        return value
    }

    /// 标题里的一行摘要：命令 / 路径 / 模式 / 网址。
    private static func summary(of input: JSONValue) -> String? {
        for key in ["command", "cmd", "file_path", "path", "pattern", "url", "query", "description"] {
            if let text = input[key]?.string, !text.isEmpty { return oneLine(text) }
            if let parts = input[key]?.array?.compactMap(\.string), !parts.isEmpty {
                // Codex：["bash", "-lc", "ls"] → 取最后一段
                return oneLine(parts.last ?? "")
            }
        }
        return nil
    }

    private static func oneLine(_ text: String) -> String {
        let line = text.split(whereSeparator: \.isNewline).first.map(String.init) ?? text
        return line.count > 80 ? String(line.prefix(80)) + "…" : line
    }
}
