import SwiftUI
import UIKit

/// Agent 对话面板的视觉 token：1:1 取自桌面 `web/assets/index.css` 默认主题（light `:root` / dark）
/// 与 `agentChatAppearance.css`。只给对话面板用，其余页面仍走 `DK`（系统分组色）。
/// 混色 token（message / input）按 CSS `color-mix` 预先换算成实色。
enum CT {
    // MARK: 面

    /// `--app-content` / `--app-panel-bg`：对话面板底色。
    static let content = dyn(0xFFFFFF, 0x181818)
    /// `--app-overlay`：浮层（popover / 提问卡 / plan 卡）。
    static let overlay = dyn(0xFFFFFF, 0x2F2F2F)
    /// `--agent-chat-message-bg`（text-primary 7% 混 content）：用户气泡 / 代码块。
    static let messageBg = dyn(0xEFEFEF, 0x272727)
    /// `--agent-chat-input-bg`（text-primary 10% 混 content）：输入卡。
    static let inputBg = dyn(0xE8E8E9, 0x2D2D2D)
    /// `--agent-chat-rule`（text-primary 10%）：输入卡下沿 / 聚焦描边。
    static let rule = dyn(0x1A1D21, 0xECECEC, alpha: 0.10)

    // MARK: 文字 / 图标

    static let textPrimary = dyn(0x1A1D21, 0xECECEC)
    static let textSecondary = dyn(0x5A626C, 0xA6A6A6)
    static let textTertiary = dyn(0x6A717B, 0x969696)
    static let iconInactive = dyn(0x8B929B, 0x7C7C7C)

    // MARK: 线 / 交互态

    static let border = Color(uiColor: UIColor { $0.userInterfaceStyle == .dark
        ? UIColor(white: 1, alpha: 0.09) : rgb(0x111827, alpha: 0.09) })
    static let hover = Color(uiColor: UIColor { $0.userInterfaceStyle == .dark
        ? UIColor(white: 1, alpha: 0.06) : rgb(0x111827, alpha: 0.04) })
    static let activeBg = Color(uiColor: UIColor { $0.userInterfaceStyle == .dark
        ? UIColor(white: 1, alpha: 0.09) : rgb(0x0E7490, alpha: 0.10) })

    // MARK: 强调 / 状态

    static let accent = dyn(0x0E7490, 0x22D3EE)
    static let success = dyn(0x1A7F37, 0x3FB950)
    static let warning = dyn(0x9A6700, 0xD6A625)
    static let danger = dyn(0xCF222E, 0xFA7D76)

    /// `--app-status-*-bg`（10%）。
    static func statusBg(_ color: Color) -> Color { color.opacity(0.10) }
    /// `--app-status-*-border`（30%）。
    static func statusBorder(_ color: Color) -> Color { color.opacity(0.30) }

    // MARK: 字号（px → pt 1:1）

    static let micro: CGFloat = 10
    static let caption: CGFloat = 11
    static let small: CGFloat = 12
    static let row: CGFloat = 13
    static let title: CGFloat = 15

    static func font(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font { .system(size: size, weight: weight) }
    static func mono(_ size: CGFloat) -> Font { .system(size: size, design: .monospaced) }

    // MARK: -

    private static func rgb(_ hex: UInt32, alpha: CGFloat = 1) -> UIColor {
        UIColor(red: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255,
                blue: CGFloat(hex & 0xFF) / 255, alpha: alpha)
    }

    private static func dyn(_ light: UInt32, _ dark: UInt32, alpha: CGFloat = 1) -> Color {
        Color(uiColor: UIColor { $0.userInterfaceStyle == .dark ? rgb(dark, alpha: alpha) : rgb(light, alpha: alpha) })
    }
}

/// 对话面板的版式尺寸。桌面以容器宽 540 为界切窄版（`@container agent-chat (max-width: 540px)`）。
struct ChatMetrics: Equatable {
    var narrow: Bool

    static let narrowBreakpoint: CGFloat = 540
    static func forWidth(_ width: CGFloat) -> ChatMetrics { ChatMetrics(narrow: width > 0 && width <= narrowBreakpoint) }

    /// 正文列两侧边距（`--agent-chat-gutter` 56；窄 28）。
    var gutter: CGFloat { narrow ? 20 : 56 }
    var scrollTop: CGFloat { narrow ? 18 : 30 }
    var scrollBottom: CGFloat { narrow ? 24 : 36 }
    /// 回合间距（reading-column gap 26；窄 20）。
    var turnGap: CGFloat { narrow ? 20 : 26 }
    /// 用户回合（非首个）额外上边距。
    var userTurnExtra: CGFloat { 24 }
    /// 回合内块间距（gap-4）。
    var blockGap: CGFloat { 16 }
    var proseSize: CGFloat { narrow ? 14 : 15 }
    var composerRadius: CGFloat { narrow ? 20 : 24 }
    var composerMinInput: CGFloat { narrow ? 54 : 68 }
    var userBubbleRatio: CGFloat { narrow ? 0.94 : 0.85 }
}

extension EnvironmentValues {
    @Entry var chatMetrics = ChatMetrics(narrow: false)
    /// 头部「全部展开 / 折叠工具卡」信号：seq 变化时各卡置为 expanded。
    @Entry var chatToolFold = ChatToolFold()
}

struct ChatToolFold: Equatable {
    var seq = 0
    var expanded = false
}
