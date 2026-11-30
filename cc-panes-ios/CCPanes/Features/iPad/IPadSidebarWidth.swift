import SwiftUI

/// 侧栏面板宽度（不含 52pt 活动栏），口径对齐桌面 `web/lib/sidebarWidth.ts`（默认 248 / 最小 200 / 最大 500）：
/// iPad 默认 260（触控行高略大）、最大 420，且不超过窗口宽的 40%，免得分屏 / 竖屏时主区被挤没。
enum SidebarWidth {
    static let defaultWidth: CGFloat = 260
    static let minWidth: CGFloat = 200
    static let maxWidth: CGFloat = 420
    /// 面板最多占窗口宽的比例。
    static let maxFraction: CGFloat = 0.4
    /// 拖到比最小宽度再窄这么多 = 收起面板（桌面 sash 拖过下限即收起）。
    static let collapseOvershoot: CGFloat = 60

    /// 夹到 [min, 上限]；上限 = min(maxWidth, 窗口宽 × maxFraction)，但不低于 minWidth。
    static func clamp(_ width: CGFloat, window: CGFloat? = nil) -> CGFloat {
        guard width.isFinite else { return defaultWidth }
        var upper = maxWidth
        if let window, window > 0 { upper = max(minWidth, min(maxWidth, window * maxFraction)) }
        return min(upper, max(minWidth, width))
    }

    /// 拖拽结束时的提议宽度是否意味着「收起面板」。
    static func shouldCollapse(_ proposed: CGFloat) -> Bool { proposed < minWidth - collapseOvershoot }
}

extension EnvironmentValues {
    /// 侧栏面板宽度（由工作台根视图按拖拽结果下发）。
    @Entry var ipadSidebarPanelWidth: CGFloat = SidebarWidth.defaultWidth
}

/// 侧栏与主区之间的分隔线 + 拖拽把手（桌面 `.sidebar-sash`）：
/// 拖动只画预览线，松手才提交宽度——拖动中不实时改主区宽度，免得终端每帧重算网格、向电脑连发 resize。
/// 双击 = 收起面板（桌面双击 sash 收起）；拖过下限再往左 60pt 也收起。
struct SidebarResizeHandle: View {
    /// 当前面板宽度（已夹过）。
    let width: CGFloat
    /// 面板是否展开（收起时只留分隔线，不可拖）。
    let enabled: Bool
    let window: CGFloat
    let onCommit: (CGFloat) -> Void
    let onCollapse: () -> Void
    @State private var preview: CGFloat?

    var body: some View {
        Divider()
            .ignoresSafeArea()
            .overlay {
                if enabled {
                    Color.clear
                        .frame(width: 16)
                        .contentShape(Rectangle())
                        .hoverEffect(.highlight)
                        .gesture(drag)
                        .onTapGesture(count: 2, perform: onCollapse)
                        .accessibilityElement()
                        .accessibilityLabel("调整侧栏宽度")
                        .accessibilityValue("\(Int(width)) 点")
                        .accessibilityAdjustableAction { direction in
                            switch direction {
                            case .increment: onCommit(SidebarWidth.clamp(width + 20, window: window))
                            case .decrement: onCommit(SidebarWidth.clamp(width - 20, window: window))
                            @unknown default: break
                            }
                        }
                        .accessibilityIdentifier("sidebar-resize-handle")
                }
            }
            .overlay(alignment: .leading) {
                if let preview {
                    Rectangle()
                        .fill(Color.accentColor)
                        .frame(width: 2)
                        .offset(x: preview - width)
                        .ignoresSafeArea()
                        .allowsHitTesting(false)
                }
            }
            .zIndex(1)
    }

    private var drag: some Gesture {
        DragGesture(minimumDistance: 2, coordinateSpace: .global)
            .onChanged { value in preview = SidebarWidth.clamp(width + value.translation.width, window: window) }
            .onEnded { value in
                preview = nil
                let proposed = width + value.translation.width
                if SidebarWidth.shouldCollapse(proposed) {
                    onCollapse()
                } else {
                    onCommit(SidebarWidth.clamp(proposed, window: window))
                }
            }
    }
}
