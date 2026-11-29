import CoreGraphics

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

    /// 按窗口估算单格终端区：宽窗口扣掉侧栏，高度扣掉标签栏 / 导航栏 / 按键栏。
    nonisolated static func estimate(window: CGSize, cell: CGSize) -> TerminalGeometry {
        let sidebar: CGFloat = window.width >= 900 ? 300 : 0
        let width = max(0, window.width - sidebar)
        let height = max(0, window.height - 200)
        let cols = cell.width > 0 ? Int(width / cell.width) : 0
        let rows = cell.height > 0 ? Int(height / cell.height) : 0
        return TerminalGeometry(cols: max(cols, 20), rows: max(rows, 5))
    }

    static func register(sessionId: String, grid: TerminalGeometry) { pending[sessionId] = grid }

    /// 只看不取：SwiftUI 可能多次构造同一会话的初始值，由会话真正开启适配后 `consume`。
    static func launchGrid(for sessionId: String) -> TerminalGeometry? { pending[sessionId] }

    static func consume(_ sessionId: String) { pending[sessionId] = nil }
}
