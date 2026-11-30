import CoreGraphics
import UIKit

/// 终端内边距：文字不贴窗格左右边缘与顶部导航栏（对照桌面 `.cc-terminal-host { padding: 4px 10px }`）。
///
/// 边距区由外层容器画成与终端同色的黑底；字号适配、「适配本机」网格、新会话网格估算**一律按扣掉边距后的区域算**，
/// 否则会多算出一列 / 一行，最后一列被裁。纵向比横向窄：上下每多一点都可能被向下取整吃掉一整行。
enum TerminalPadding {
    /// iPad 左右 12 / 上下 8；iPhone 屏窄，左右 8 / 上下 4。
    static func insets(isPad: Bool) -> UIEdgeInsets {
        isPad
            ? UIEdgeInsets(top: 8, left: 12, bottom: 8, right: 12)
            : UIEdgeInsets(top: 4, left: 8, bottom: 4, right: 8)
    }

    static var current: UIEdgeInsets { insets(isPad: BuildTarget.isPad) }

    /// 扣掉边距后的终端区域（太小时收成 0，不出负尺寸）。
    static func content(of rect: CGRect, insets: UIEdgeInsets) -> CGRect {
        CGRect(x: rect.minX + insets.left, y: rect.minY + insets.top,
               width: max(0, rect.width - insets.left - insets.right),
               height: max(0, rect.height - insets.top - insets.bottom))
    }

    /// 给定可用区域（已扣边距）与格子尺寸能放下的网格；下限 20×5。
    static func grid(in area: CGSize, cell: CGSize) -> TerminalGeometry {
        let cols = cell.width > 0 ? Int(area.width / cell.width) : 0
        let rows = cell.height > 0 ? Int(area.height / cell.height) : 0
        return TerminalGeometry(cols: max(cols, 20), rows: max(rows, 5))
    }
}
