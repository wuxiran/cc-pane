import SwiftUI
import UIKit

/// 标签菜单（长按标签 / 当前标签上的「⋯」共用），顺序对照桌面 `TabContextMenuContent.tsx`：
/// 重命名 → 复制（会话 ID / 工作目录，对应桌面「复制 CCP ID / 文件路径」）→ 拆分（在旁边的分屏打开 / 单屏显示）
/// → 移动到（在新窗口打开）→ 关闭其他（左侧 / 右侧 / 其他）→ 关闭标签。
/// 桌面菜单里 iPad 做不了的不放：固定 / 星标 / 分叉 / 克隆终端 / 编辑运行环境 / 快捷命令 / 恢复已关闭——
/// 它们改的是电脑上的标签状态或要起本机进程，web 端没有对应写接口。
struct WorkbenchTabMenu: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let tab: WorkbenchTab
    let onRename: () -> Void
    @Environment(\.supportsMultipleWindows) private var supportsMultipleWindows
    @Environment(\.openWindow) private var openWindow

    private var index: Int { bench.tabs.firstIndex { $0.id == tab.id } ?? 0 }

    var body: some View {
        Button("重命名", systemImage: "pencil", action: onRename)
        if tab.customTitle != nil {
            Button("恢复默认标题", systemImage: "arrow.uturn.backward") { bench.rename(tab.id, to: "") }
        }
        copyItems
        Divider()
        Button("在旁边的分屏打开", systemImage: "rectangle.split.2x1") { animate { bench.showBeside(tab.id) } }
        if bench.split != .one {
            Button("单屏显示", systemImage: "arrow.up.left.and.arrow.down.right") {
                animate {
                    bench.show(tab.id)
                    bench.setSplit(.one)
                }
            }
        }
        if supportsMultipleWindows {
            Button("在新窗口打开", systemImage: "macwindow.badge.plus") {
                openWindow(id: CCPanesWindow.session, value: tab.item)
                bench.closeTab(tab.id)
            }
        }
        Divider()
        if bench.tabs.count > 1 {
            Menu("关闭其他") {
                Button("关闭左侧标签") { animate { bench.closeTabs(besides: tab.id, toLeft: true) } }
                    .disabled(index == 0)
                Button("关闭右侧标签") { animate { bench.closeTabs(besides: tab.id, toLeft: false) } }
                    .disabled(index == bench.tabs.count - 1)
                Button("关闭其他标签") { animate { bench.closeOtherTabs(keeping: tab.id) } }
            }
        }
        Button("关闭标签", systemImage: "xmark", role: .destructive) { animate { bench.closeTab(tab.id) } }
    }

    @ViewBuilder private var copyItems: some View {
        if tab.item.kind != .bot {
            Button(tab.item.kind == .chat ? "复制对话 ID" : "复制会话 ID", systemImage: "doc.on.doc") {
                UIPasteboard.general.string = tab.item.targetId
            }
        }
        if let cwd = hub.workingDirectory(for: tab.item) {
            Button("复制工作目录", systemImage: "folder") { UIPasteboard.general.string = cwd }
        }
    }

    private func animate(_ change: () -> Void) {
        withAnimation(.snappy(duration: 0.2), change)
    }
}
