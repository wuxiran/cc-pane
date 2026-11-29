import SwiftUI

/// 对话正文列：消息列表、等待确认卡 / 审批卡、输入框共用同一条列宽，任何格宽下都铺满；
/// 只有超宽单格（iPad 横屏收起侧栏）才封顶居中，避免一行读几十厘米。
/// 气泡最大宽度按列宽比例给（窄屏保持 iPhone 原来「左侧至少空 56pt」的观感）。
enum ChatColumn {
    /// 正文列最大宽度（不含左右边距）。
    static let maxWidth: CGFloat = 960

    /// 用户气泡最大宽度：窄列 = 列宽 − 56（iPhone 原观感），宽列 = 列宽 × 0.75，中间平滑过渡。
    static func bubbleMaxWidth(columnWidth width: CGFloat) -> CGFloat {
        max(width * 0.75, min(width - 56, 464))
    }
}

extension EnvironmentValues {
    /// 正文列实测宽度；0 = 未测量（不在 `chatColumn` 里），气泡回落到 56pt 留白。
    @Entry var chatColumnWidth: CGFloat = 0
}

/// 把内容放进正文列：先封顶 `ChatColumn.maxWidth`，再在整格里居中铺开；
/// 同时把实测列宽注入环境，供气泡算比例。
private struct ChatColumnModifier: ViewModifier {
    let gutter: CGFloat
    @State private var width: CGFloat = 0

    func body(content: Content) -> some View {
        content
            .environment(\.chatColumnWidth, width)
            .frame(maxWidth: ChatColumn.maxWidth)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            .padding(.horizontal, gutter)
            .frame(maxWidth: .infinity)
    }
}

extension View {
    /// 正文列布局（`gutter` = 列两侧边距，列宽未封顶时即整格宽 − 2 × gutter）。
    func chatColumn(gutter: CGFloat) -> some View {
        modifier(ChatColumnModifier(gutter: gutter))
    }
}
