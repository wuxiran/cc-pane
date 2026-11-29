import SwiftUI

/// iPad 工作台下，复用 iPhone 的各 tab 视图（在侧栏菜单弹出的面板里）把「打开终端 / 对话 / Bot」交给工作台的标签与分屏，
/// 而不是推进自己的 NavigationStack。environment 为 nil（iPhone / 窄窗口）时各视图保持原有导航。
struct DeckOpener {
    /// 在聚焦的分屏打开（新标签）。
    var open: @MainActor (DeckItem) -> Void
    /// 在旁边的分屏打开（「终端 + 对话」并排）。
    var openInNewPane: @MainActor (DeckItem) -> Void
    /// 按桌面布局分屏（终端 tab 当前布局，最多 4 格）。
    var mirror: @MainActor (MirrorGroup) -> Void
}

extension EnvironmentValues {
    @Entry var deckOpener: DeckOpener?
}

extension View {
    /// 兜底：工作台下若有路由仍被推进本栏（调试启动参数 / 未改造的入口），转交给窗格组并从本栏弹出。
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
