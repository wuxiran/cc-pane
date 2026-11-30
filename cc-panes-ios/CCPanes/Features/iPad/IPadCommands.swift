import SwiftUI

/// 获焦窗口（key scene）发布的命令入口：菜单栏 / ⌘ 快捷键经它作用到「当前这个窗口」的工作台。
struct WorkbenchCommandSink {
    var perform: @MainActor (WorkbenchCommand) -> Void
    var canPerform: @MainActor (WorkbenchCommand) -> Bool
}

extension FocusedValues {
    @Entry var workbenchCommands: WorkbenchCommandSink?
}

/// iPadOS 菜单栏「显示」「标签」与 ⌘ 快捷键（按住 ⌘ 时的快捷键浮层也列这些）。
///
/// 只注册带 ⌘ 的组合：Ctrl / Esc / Tab / 方向键一律不注册，终端获焦时原样交给 SwiftTerm 发往 PTY。
/// 窄窗口（iPhone 布局）不发布 sink，菜单项置灰、快捷键不生效。
struct IPadCommands: Commands {
    @FocusedValue(\.workbenchCommands) private var sink
    @Environment(\.openWindow) private var openWindow

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            item(.newSession)
            Button("新建窗口") { openWindow(id: CCPanesWindow.main) }
                .keyboardShortcut("n", modifiers: [.command, .option])
            Divider()
            item(.closeTab)
        }
        CommandMenu("显示") {
            item(.toggleSidebar)
            item(.commandPalette)
            Divider()
            ForEach(SplitLayout.allCases) { layout in item(.split(layout), title: layout.title) }
        }
        CommandMenu("标签") {
            item(.previousCell)
            item(.nextCell)
            Divider()
            ForEach(0..<9, id: \.self) { index in item(.selectTab(index)) }
        }
    }

    @ViewBuilder
    private func item(_ command: WorkbenchCommand, title: String? = nil) -> some View {
        let binding = WorkbenchKeyBinding.binding(for: command)
        let button = Button(title ?? binding?.title ?? "") { sink?.perform(command) }
            .disabled(sink.map { !$0.canPerform(command) } ?? true)
        if let binding {
            button.keyboardShortcut(KeyEquivalent(binding.key), modifiers: .command)
        } else {
            button
        }
    }
}

enum CCPanesWindow {
    static let main = "main"
    static let session = "session"
}
