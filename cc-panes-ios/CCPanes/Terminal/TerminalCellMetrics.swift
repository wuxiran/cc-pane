import CoreText
import UIKit

/// 终端格子尺寸——与 SwiftTerm（iOS）`computeFontDimensions` 完全同算法：
/// 宽 = "W" 的宽度按像素四舍五入，高 = ceil(ascent + descent + leading) 再按像素向上取整。
///
/// 必须同算法：本端按它推「cols 列需要多宽」，SwiftTerm 按它的算法推「这么宽是几列」。
/// 两边差一点点，200 列累积下来就差出整列——镜像的 TUI 立刻折行错位。
enum TerminalCellMetrics {
    static func font(_ size: CGFloat) -> UIFont {
        UIFont.monospacedSystemFont(ofSize: size, weight: .regular)
    }

    static func cell(fontSize: CGFloat, scale: CGFloat) -> CGSize {
        let font = font(fontSize)
        let width = ("W" as NSString).size(withAttributes: [.font: font]).width
        let ctFont = font as CTFont
        let height = ceil(CTFontGetAscent(ctFont) + CTFontGetDescent(ctFont) + CTFontGetLeading(ctFont))
        let s = max(scale, 1)
        return CGSize(width: max(1, (width * s).rounded() / s),
                      height: max(1, ceil(height * s) / s))
    }

    /// 能把 cols×rows 完整放进 `container` 的最大字号（0.25pt 步进）；放不下就返回 `minSize`（由调用方滚动）。
    static func fittingFontSize(cols: Int, rows: Int, in container: CGSize,
                                maxSize: CGFloat, minSize: CGFloat, scale: CGFloat,
                                cell: (CGFloat, CGFloat) -> CGSize = cell(fontSize:scale:)) -> CGFloat {
        guard cols > 0, rows > 0 else { return maxSize }
        var size = maxSize
        while size > minSize {
            let c = cell(size, scale)
            if CGFloat(cols) * c.width <= container.width, CGFloat(rows) * c.height <= container.height {
                return size
            }
            size -= 0.25
        }
        return minSize
    }
}
