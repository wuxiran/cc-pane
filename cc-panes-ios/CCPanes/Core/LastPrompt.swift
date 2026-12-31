import Foundation

/// 会话列表的副标题：用户最后发给这个会话的一句话。
/// 电脑端给（`/api/sessions`、`/api/acp/chats` 的 `lastPrompt`）；旧版电脑端没有，各行照旧显示原来的副标题。
enum LastPrompt {
    /// 「你：…」，换行压成一行；没有、或和标题是同一句时为 nil。
    static func line(_ prompt: String?, title: String) -> String? {
        let text = oneLine(prompt ?? "")
        return text.isEmpty || text == oneLine(title) ? nil : "你：" + text
    }

    private static func oneLine(_ text: String) -> String {
        text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }
}
