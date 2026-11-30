import SwiftUI

/// 获焦窗口发布的布局条入口（`LayoutTopBarHost` 发布，与 `WorkbenchCommandSink` 并列，互不依赖）。
struct LayoutBarCommandSink {
    /// 条内顺序的前 8 个布局标题；nil = 该位置的布局没有活会话，不能打开。
    var titles: [String?]
    var barVisible: Bool
    /// 1-based。
    var select: @MainActor (Int) -> Void
    var toggleBar: @MainActor () -> Void

    func canSelect(_ number: Int) -> Bool { titles.indices.contains(number - 1) && titles[number - 1] != nil }
}

extension FocusedValues {
    @Entry var layoutBarCommands: LayoutBarCommandSink?
}

/// 菜单栏「布局」：⌘⌥1…⌘⌥8 按条内顺序切布局（桌面 ⌥1…⌥8；iPad 单 ⌥ 留给终端输入特殊字符），
/// ⌘⌥L 显示 / 收起布局条（桌面 Ctrl+Alt+L 打开布局面板）。
struct LayoutBarCommands: Commands {
    @FocusedValue(\.layoutBarCommands) private var sink

    var body: some Commands {
        CommandMenu("布局") {
            Button(sink?.barVisible == false ? "显示布局条" : "收起布局条") { sink?.toggleBar() }
                .keyboardShortcut("l", modifiers: [.command, .option])
                .disabled(sink == nil)
            Divider()
            ForEach(1...LayoutBarPrefs.shortcutCount, id: \.self) { number in
                item(number)
            }
        }
    }

    private func item(_ number: Int) -> some View {
        let title = sink.flatMap { $0.titles.indices.contains(number - 1) ? $0.titles[number - 1] : nil }
        return Button(title.map { "布局 \(number)：\($0)" } ?? "布局 \(number)") { sink?.select(number) }
            .keyboardShortcut(KeyEquivalent(Character(String(number))), modifiers: [.command, .option])
            .disabled(!(sink?.canSelect(number) ?? false))
    }
}
