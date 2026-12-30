import Foundation

/// 输入框内容怎么写进终端、回车键算发送还是换行（纯函数）。
enum TerminalPaste {
    /// 单行照原样写（斜杠命令要靠逐字输入触发补全）；多行按粘贴写，免得中间的换行被当成一次次回车。
    /// 换行换成 `\r`、去掉 ESC，与桌面终端粘贴同一做法；程序没开括号粘贴时没有办法区分，只能逐行执行。
    static func payload(_ text: String, bracketed: Bool) -> String {
        let normalized = text.replacingOccurrences(of: "\r\n", with: "\n")
        guard normalized.contains("\n") else { return text }
        let body = normalized.replacingOccurrences(of: "\u{1b}", with: "").replacingOccurrences(of: "\n", with: "\r")
        return bracketed ? "\u{1b}[200~" + body + "\u{1b}[201~" : body
    }

    /// 多行输入框里按回车会插入一个换行。返回非 nil = 这次变化就是按了回车，值为按之前的内容。
    static func textBeforeReturn(old: String, new: String) -> String? {
        guard new.utf16.count == old.utf16.count + 1 else { return nil }
        let prefix = new.commonPrefix(with: old, options: .literal)
        let rest = new.dropFirst(prefix.count)
        guard rest.first == "\n", String(rest.dropFirst()) == String(old.dropFirst(prefix.count)) else { return nil }
        return old
    }
}
