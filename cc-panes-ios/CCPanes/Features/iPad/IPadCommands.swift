import SwiftUI

/// 获焦窗口（key scene）发布的命令入口：菜单栏 / ⌘ 快捷键经它作用到「当前这个窗口」的外壳状态。
struct IPadCommandSink {
    var perform: @MainActor (IPadCommand) -> Void
    var canPerform: @MainActor (IPadCommand) -> Bool
}

extension FocusedValues {
    @Entry var ipadCommands: IPadCommandSink?
}

/// iPadOS 菜单栏「前往」「窗格」与 ⌘ 快捷键（按住 ⌘ 时的快捷键浮层也列这些）。
///
/// 只注册带 ⌘ 的组合：Ctrl / Esc / Tab / 方向键一律不注册，终端获焦时原样交给 SwiftTerm 发往 PTY。
/// 窄窗口（iPhone 布局）不发布 sink，菜单项置灰、快捷键不生效。
struct IPadCommands: Commands {
    @FocusedValue(\.ipadCommands) private var sink
    @Environment(\.openWindow) private var openWindow

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            item(.newSession)
            Button("新建窗口") { openWindow(id: CCPanesWindow.main) }
                .keyboardShortcut("n", modifiers: [.command, .option])
        }
        CommandMenu("前往") {
            ForEach(IPadSection.numbered) { section in item(.section(section)) }
            Divider()
            item(.search)
        }
        CommandMenu("窗格") {
            item(.previousPane)
            item(.nextPane)
            Divider()
            item(.splitPane)
            item(.closePane)
        }
    }

    private func item(_ command: IPadCommand) -> some View {
        let binding = IPadKeyBinding.binding(for: command)
        return Button(binding?.title ?? "") { sink?.perform(command) }
            .keyboardShortcut(KeyEquivalent(binding?.key ?? " "), modifiers: binding?.shift == true ? [.command, .shift] : .command)
            .disabled(sink.map { !$0.canPerform(command) } ?? true)
    }
}

enum CCPanesWindow {
    static let main = "main"
    static let session = "session"
}
