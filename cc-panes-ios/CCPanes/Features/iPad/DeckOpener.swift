import SwiftUI

/// 三栏布局下，中栏列表（复用 iPhone 的各 tab 视图）把「打开终端 / 对话 / Bot」交给右侧窗格组，
/// 而不是推进自己的 NavigationStack。environment 为 nil（iPhone / 窄窗口）时各视图保持原有导航。
struct DeckOpener {
    /// 在获焦窗格打开。
    var open: @MainActor (DeckItem) -> Void
    /// 新开一格打开（「终端 + 对话」并排）。
    var openInNewPane: @MainActor (DeckItem) -> Void
    /// 按桌面布局分屏（终端 tab 当前布局）。
    var mirror: @MainActor (MirrorGroup) -> Void
}

extension EnvironmentValues {
    @Entry var deckOpener: DeckOpener?
    /// ⌘K：每次 +1 请求搜索框获焦（只有 iPad 三栏会改它）。
    @Entry var searchFocusRequest = 0
    /// iPad 多窗格：非获焦窗格不发布标题 / 工具栏（各格共用详情列的导航栏，只显示获焦那一格的）。
    @Entry var paneChromeSuppressed = false
}

extension View {
    /// `.navigationTitle`，但在非获焦窗格里不设（让获焦窗格的标题生效）。
    func paneNavigationTitle(_ title: String) -> some View { modifier(PaneNavigationTitle(title: title)) }
}

private struct PaneNavigationTitle: ViewModifier {
    let title: String
    @Environment(\.paneChromeSuppressed) private var suppressed

    // 只改值不改结构：if/else 两个分支会让下面的终端视图换身份、重建后黑屏。
    func body(content: Content) -> some View {
        content.navigationTitle(suppressed ? "" : title)
    }
}

extension View {
    /// 兜底：分栏时若有路由仍被推进本栏（调试启动参数 / 未改造的入口），转交给窗格组并从本栏弹出。
    /// `map` 返回 nil 的路由（如 Bot 详情）留在本栏。
    func deckForwarding<Route: Hashable>(_ path: Binding<[Route]>, map: @escaping (Route) -> DeckItem?) -> some View {
        modifier(DeckForwarding(path: path, map: map))
    }
}

private struct DeckForwarding<Route: Hashable>: ViewModifier {
    @Binding var path: [Route]
    let map: (Route) -> DeckItem?
    @Environment(\.deckOpener) private var opener

    func body(content: Content) -> some View {
        content.onChange(of: path, initial: true) { _, routes in
            guard let opener else { return }
            let forwarded = routes.compactMap(map)
            guard !forwarded.isEmpty else { return }
            for item in forwarded { opener.open(item) }
            path = routes.filter { map($0) == nil }
        }
    }
}
