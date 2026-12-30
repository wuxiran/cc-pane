import SwiftUI
import UIKit

/// 一张可点按的会话卡 + 菜单（行尾「⋯」点按 / 长按，同一份）（桌面 WorkspaceTerminalRowMenu.tsx 的 iPad 版）。
/// 菜单顺序同桌面，只留 iPad 能真正执行的项：
/// [leading（任务视图的「在此项目新开 ▸」）] — 复制 ▸（复制会话 ID / 复制工作目录）· 在新窗口中打开 ·
/// 在旁边的分屏打开（iPad 分屏） — 关闭（未置顶的终端，确认后结束会话）。
/// 桌面的 重命名 / 置顶 / 分叉 改的是电脑上的标签状态，iPad 没有写接口，不放。
struct SidebarSessionRow<Leading: View>: View {
    let row: SidebarRow
    let context: SidebarContext
    var status: SidebarStatusGlyph?
    var time: Date?
    let now: Date
    var dimmed = false
    let leading: () -> Leading
    @Environment(\.supportsMultipleWindows) private var supportsMultipleWindows
    @Environment(\.openWindow) private var openWindow
    @State private var confirmClose = false

    init(row: SidebarRow, context: SidebarContext, status: SidebarStatusGlyph?, time: Date?, now: Date,
         dimmed: Bool = false, @ViewBuilder leading: @escaping () -> Leading) {
        self.row = row
        self.context = context
        self.status = status
        self.time = time
        self.now = now
        self.dimmed = dimmed
        self.leading = leading
    }

    var body: some View {
        HStack(spacing: 0) {
            Button { context.open(row.primary, .focused) } label: {
                SidebarSessionCard(row: row, status: status, time: time, now: now, active: context.isActive(row),
                                   schedules: context.schedules(row))
                    .opacity(dimmed ? 0.7 : 1)
            }
            .buttonStyle(.plain)
            .hoverEffect(.highlight)
            SidebarMoreButton(label: "\(row.title) 的更多操作") { menu }
        }
        .contextMenu { menu }
        .confirmationDialog("关闭「\(row.title)」？", isPresented: $confirmClose, titleVisibility: .visible) {
            Button("关闭", role: .destructive) { Task { await context.close(row) } }
        } message: {
            Text(context.closeWarning(row.sessionCount > 1 ? "将结束这个标签里的 \(row.sessionCount) 个终端会话。"
                                      : "将结束这个终端会话。", row))
        }
    }

    @ViewBuilder private var menu: some View {
        leading()
        Menu {
            Button("复制会话 ID") { copy(row.resumeId) }.disabled(row.resumeId == nil)
            Button("复制工作目录") { copy(row.projectPath) }.disabled(row.projectPath == nil)
        } label: {
            Label("复制", systemImage: "doc.on.doc")
        }
        if supportsMultipleWindows {
            Button("在新窗口中打开", systemImage: "macwindow.badge.plus") {
                openWindow(id: CCPanesWindow.session, value: row.primary)
            }
        }
        Button("在旁边的分屏打开", systemImage: "rectangle.split.2x1") { context.open(row.primary, .beside) }
        TabScheduleMenuItem(count: context.schedules(row), action: context.openSchedules.map { open in { open(row) } })
        if row.kind == .terminal, !row.pinned {
            Divider()
            Button("关闭", systemImage: "xmark", role: .destructive) { confirmClose = true }
                .disabled(!context.canWrite)
        }
    }

    private func copy(_ text: String?) {
        guard let text, !text.isEmpty else { return }
        UIPasteboard.general.string = text
    }
}

extension SidebarSessionRow where Leading == EmptyView {
    init(row: SidebarRow, context: SidebarContext, status: SidebarStatusGlyph?, time: Date?, now: Date,
         dimmed: Bool = false) {
        self.init(row: row, context: context, status: status, time: time, now: now, dimmed: dimmed) { EmptyView() }
    }
}
