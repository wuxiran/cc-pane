import Foundation

/// 合并模型选择器里「权限模式」的显示名（同桌面 ChatSessionControls 把模式并入模型选择器）。
/// 原始 id（如 `default`）直接展示会让人困惑，已知的 Claude 模式换成中文友好名。
enum ComposerSessionPicker {
    static let knownModeNames: [String: String] = [
        "default": "默认权限",
        "acceptEdits": "自动接受编辑",
        "plan": "计划模式",
        "bypassPermissions": "跳过权限确认",
    ]

    /// 已知 id → 友好名；否则快照里的 `name`（非空）；再否则 id。
    static func modeName(_ id: String, choices: [AcpChoice]) -> String {
        if let known = knownModeNames[id] { return known }
        let name = choices.first { $0.id == id }?.name.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return name.isEmpty ? id : name
    }
}
