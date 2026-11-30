import SwiftUI

/// 布局切换面板（桌面活动栏底部 Layers 弹出的 LayoutSelectorPanel 的 iPad 版）：
/// 每行 = 布局名 + 状态桁（出错▲ / 等授权◆ / 运行● / 空闲○ 各带数字，零值不显示）；当前布局高亮。
/// 点按 = 按该桌面布局在 iPad 上分屏（iPad 不能切换电脑上的当前布局，这是镜像）。
struct IPadLayoutPanel: View {
    let groups: [MirrorGroup]
    /// 切回顶部布局条（桌面 corner 面板标题栏的「布局条模式」按钮）。
    var onMoveToTop: (() -> Void)?
    let onSelect: (MirrorGroup) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("布局").font(.subheadline.weight(.semibold))
                Spacer()
                if let onMoveToTop {
                    Button(action: onMoveToTop) {
                        Image(systemName: "rectangle.topthird.inset.filled").frame(width: 28, height: 28)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    .hoverEffect(.highlight)
                    .accessibilityLabel("布局条模式（移到顶部，⌘⌥L）")
                }
            }
            .padding(.horizontal, 6)
            if groups.isEmpty {
                Text("电脑上的布局里还没有运行中的会话").font(.footnote).foregroundStyle(.secondary)
                    .padding(.horizontal, 6).padding(.vertical, 8)
            } else {
                ScrollView {
                    VStack(spacing: 2) {
                        ForEach(groups) { group in
                            Button { onSelect(group) } label: { row(group) }
                                .buttonStyle(.plain)
                                .hoverEffect(.highlight)
                        }
                    }
                }
                .frame(maxHeight: 420)
            }
        }
        .padding(10)
        .frame(width: 320)
        .presentationCompactAdaptation(.popover)
    }

    private func row(_ group: MirrorGroup) -> some View {
        HStack(spacing: 8) {
            Text(group.title.isEmpty ? "未命名布局" : group.title)
                .font(.subheadline).lineLimit(1)
            Spacer(minLength: 6)
            LayoutStatusCells(summary: LayoutStatusSummary(group))
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 8)
        .background(group.isCurrentLayout ? Color.accentColor.opacity(0.14) : .clear,
                    in: RoundedRectangle(cornerRadius: 6, style: .continuous))
        .contentShape(Rectangle())
        .accessibilityAddTraits(group.isCurrentLayout ? .isSelected : [])
    }
}

/// 布局状态桶（layoutStatusSummary.ts）：error → 出错；waitingInput → 等授权；idle → 空闲；忙碌 / 启动中 → 运行。
struct LayoutStatusSummary: Equatable {
    var blocked = 0, waitingInput = 0, running = 0, idle = 0

    init(_ group: MirrorGroup) {
        for card in group.cards {
            let status = card.chat.map(SidebarTree.chatStatus) ?? DesktopStatus(raw: card.info.status,
                                                                                exited: card.info.exited)
            switch status {
            case .error: blocked += 1
            case .waitingInput: waitingInput += 1
            case .idle: idle += 1
            case .exited, nil: break
            default: running += 1
            }
        }
    }
}

struct LayoutStatusCells: View {
    let summary: LayoutStatusSummary

    var body: some View {
        HStack(spacing: 8) {
            cell(.error, summary.blocked)
            cell(.waitingInput, summary.waitingInput)
            cell(.active, summary.running)
            cell(.idle, summary.idle)
        }
    }

    @ViewBuilder private func cell(_ status: DesktopStatus, _ count: Int) -> some View {
        if count > 0 {
            HStack(spacing: 3) {
                SidebarStatusGlyph(status: status, label: "")
                Text("\(count)").font(.caption.weight(status.severity <= 1 ? .bold : .regular)).monospacedDigit()
                    .foregroundStyle(SidebarStyle.color(status.tone))
            }
            .accessibilityLabel("\(status.label) \(count)")
        }
    }
}
