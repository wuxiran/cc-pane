import CoreGraphics
import UIKit

/// 打开已有会话时是否默认「适配本机尺寸」（设置 → 终端）。
///
/// iPhone 默认开：电脑端一屏常有 150～250 列，跟随电脑网格时手机上字号到下限仍放不下，
/// 只能在外层上下左右拖着看，和终端自身的回滚滚动抢手势，滑动发卡。
/// iPad 默认关：窗格通常放得下电脑网格，抢走电脑端的尺寸反而打乱桌面排版。
enum TerminalFitDefault {
    static let key = "terminal.fitLocalByDefault"

    static var isOn: Bool {
        UserDefaults.standard.object(forKey: key) as? Bool ?? !BuildTarget.isPad
    }
}

/// iPad 发起创建的会话：建会话时直接用窗格网格，并默认开启「适配本机尺寸」。
///
/// 新会话还没有窗格（标签要等会话建好才打开），所以网格取「最近一次 iPad 内嵌终端窗格上报的
/// 舒适网格」，没有就按窗口尺寸估算。估得不准也无妨：适配本机默认开启，首次布局后自会改成窗格的准确网格。
@MainActor
enum TerminalLaunchFit {
    /// 最近一次内嵌（iPad 工作台）终端窗格上报的本机网格。
    private(set) static var lastPaneGrid: TerminalGeometry?
    /// sessionId → 创建时用的网格（适配本机的起点，避免把自己的创建尺寸误判成电脑端收回）。
    private static var pending: [String: TerminalGeometry] = [:]

    static func notePaneGrid(_ grid: TerminalGeometry) { lastPaneGrid = grid }

    /// 新会话的创建网格：已知窗格网格优先，否则按窗口尺寸估算。
    static func launchGrid(window: CGSize, cell: CGSize) -> TerminalGeometry {
        lastPaneGrid ?? estimate(window: window, cell: cell)
    }

    /// 按窗口估算单格终端区：宽窗口扣掉侧栏，高度扣掉标签栏 / 导航栏 / 按键栏，再扣终端内边距。
    nonisolated static func estimate(window: CGSize, cell: CGSize,
                                     padding: UIEdgeInsets = TerminalPadding.current) -> TerminalGeometry {
        let sidebar: CGFloat = window.width >= 900 ? 300 : 0
        let pane = CGRect(x: 0, y: 0, width: max(0, window.width - sidebar), height: max(0, window.height - 200))
        return TerminalPadding.grid(in: TerminalPadding.content(of: pane, insets: padding).size, cell: cell)
    }

    static func register(sessionId: String, grid: TerminalGeometry) { pending[sessionId] = grid }

    /// 只看不取：SwiftUI 可能多次构造同一会话的初始值，由会话真正开启适配后 `consume`。
    static func launchGrid(for sessionId: String) -> TerminalGeometry? { pending[sessionId] }

    static func consume(_ sessionId: String) { pending[sessionId] = nil }
}
