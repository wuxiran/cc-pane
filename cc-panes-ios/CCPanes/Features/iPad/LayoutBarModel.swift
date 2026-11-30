import Foundation

// iPad 布局条（桌面 web/components/layoutbar/LayoutTopBar）的纯逻辑：数据映射、分组、高亮判定。
// 无视图依赖，`LayoutBarModelTests` 覆盖。

/// 布局切换器放哪（桌面 `useLayoutUiStore.switcherMode`）：
/// topbar = 工作台顶部的布局条；corner = 收起，回到活动栏底部的「布局」图标 + 弹出面板。
enum LayoutBarMode: String, Sendable {
    case topbar, corner
}

/// 布局条密度（桌面 `layoutBarDensity`）：舒适 = 两行卡片；紧凑 = 单行。
enum LayoutBarDensity: String, Sendable {
    case comfortable, compact
}

/// 布局条的本机偏好（纯 UI，与电脑上的布局数据无关；AppStorage 键）。
enum LayoutBarPrefs {
    static let modeKey = "ipad.layoutBar.mode"
    static let densityKey = "ipad.layoutBar.density"
    /// 折叠的工作空间分组，`\n` 分隔。
    static let collapsedGroupsKey = "ipad.layoutBar.collapsedGroups"
    /// ⌘⌥1…⌘⌥8（桌面 ⌥1…⌥8；iPad 单 ⌥ 要留给终端输入特殊字符）。
    static let shortcutCount = 8

    static func decodeGroups(_ raw: String) -> Set<String> {
        Set(raw.split(separator: "\n").map(String.init).filter { !$0.isEmpty })
    }

    static func encodeGroups(_ groups: Set<String>) -> String { groups.sorted().joined(separator: "\n") }
}

/// 条上的一个布局：桌面布局信息 + 镜像组里的活会话（状态桁、分屏打开的内容）。
struct LayoutBarItem: Identifiable, Equatable, Sendable {
    var info: DesktopLayoutInfo
    /// nil = 布局里没有活会话（桌面卡片显示「无会话」）。
    var status: LayoutStatusSummary?
    /// 「按此布局分屏」要打开的内容（每个 pane 一个会话，最多 4 格）；空 = 没有可打开的。
    var deckItems: [DeckItem]

    var id: String { info.id }
    var title: String { info.name.isEmpty ? "未命名布局" : info.name }
    var canOpen: Bool { !deckItems.isEmpty }
    var groupKey: String? { info.workspace?.name }
}

struct LayoutBarGroup: Equatable, Sendable {
    var key: String
    var members: [LayoutBarItem]
    var collapsed: Bool

    /// 折叠态只露一个最紧急状态：出错 > 等授权 > 运行；都没有为 nil。
    var urgent: (status: DesktopStatus, count: Int)? {
        let total = members.compactMap(\.status).reduce(into: (blocked: 0, waiting: 0, running: 0)) {
            $0.blocked += $1.blocked
            $0.waiting += $1.waitingInput
            $0.running += $1.running
        }
        if total.blocked > 0 { return (.error, total.blocked) }
        if total.waiting > 0 { return (.waitingInput, total.waiting) }
        if total.running > 0 { return (.active, total.running) }
        return nil
    }
}

enum LayoutBarEntry: Equatable, Sendable, Identifiable {
    case group(LayoutBarGroup)
    case layout(LayoutBarItem, groupKey: String?)

    var id: String {
        switch self {
        case .group(let group): "group:" + group.key
        case .layout(let item, _): "layout:" + item.id
        }
    }
}

enum LayoutBar {
    /// 镜像 → 条上的布局（桌面顺序）。状态与分屏内容按 layoutId join 镜像组。
    static func items(_ state: MirrorState, computerId: String) -> [LayoutBarItem] {
        let groups = Dictionary(state.groups.compactMap { group in
            group.kind == .layout ? group.layoutId.map { ($0, group) } : nil
        }, uniquingKeysWith: { a, _ in a })
        return state.desktopLayouts.map { info in
            let group = groups[info.id]
            return LayoutBarItem(info: info, status: group.map(LayoutStatusSummary.init),
                                 deckItems: group.map { PaletteRow.mirrorItems($0, computerId: computerId) } ?? [])
        }
    }

    /// iPad 工作台正在显示的就是这个布局：各格内容恰好是「按此布局分屏」会打开的那组会话（顺序不论）。
    /// 用户之后换了某格的会话 / 关了标签，高亮随之消失——高亮说的是「眼前这屏」，不是历史。
    static func isShowing(_ item: LayoutBarItem, in bench: WorkbenchState) -> Bool {
        guard item.canOpen else { return false }
        let shown = (0..<bench.split.rawValue).compactMap { bench.tab(inCell: $0)?.item }
        guard shown.count == item.deckItems.count else { return false }
        return item.deckItems.allSatisfy { wanted in shown.contains { $0.sameTarget(as: wanted) } }
    }

    static func showingId(_ items: [LayoutBarItem], in bench: WorkbenchState) -> String? {
        items.first { isShowing($0, in: bench) }?.id
    }

    /// 分组（web `buildLayoutStripEntries`）：同一工作空间 ≥2 个布局才成组，组员连续排在第一个成员的位置、组头在前；
    /// 折叠的组只剩组头，但正在显示的布局仍紧跟组头（避免「看不到自己在哪」）。
    static func entries(_ items: [LayoutBarItem], collapsed: Set<String>, showingId: String?) -> [LayoutBarEntry] {
        var members: [String: [LayoutBarItem]] = [:]
        for item in items { if let key = item.groupKey { members[key, default: []].append(item) } }
        var emitted = Set<String>()
        var entries: [LayoutBarEntry] = []
        for item in items {
            guard let key = item.groupKey, let group = members[key], group.count >= 2 else {
                entries.append(.layout(item, groupKey: nil))
                continue
            }
            guard emitted.insert(key).inserted else { continue }
            let isCollapsed = collapsed.contains(key)
            entries.append(.group(LayoutBarGroup(key: key, members: group, collapsed: isCollapsed)))
            for member in group where !isCollapsed || member.id == showingId {
                entries.append(.layout(member, groupKey: key))
            }
        }
        return entries
    }

    /// 「全部布局」菜单（web `groupLayoutsByWorkspace`）：按工作空间分段，未绑定的归末尾 nil 段；段内保持条内顺序。
    static func sections(_ items: [LayoutBarItem]) -> [(key: String?, members: [LayoutBarItem])] {
        var order: [String] = []
        var byKey: [String: [LayoutBarItem]] = [:]
        var loose: [LayoutBarItem] = []
        for item in items {
            guard let key = item.groupKey else { loose.append(item); continue }
            if byKey[key] == nil { order.append(key) }
            byKey[key, default: []].append(item)
        }
        var result: [(key: String?, members: [LayoutBarItem])] = order.map { ($0, byKey[$0] ?? []) }
        if !loose.isEmpty { result.append((nil, loose)) }
        return result
    }

    /// ⌘⌥n（1-based）对应的布局：按条内（桌面）顺序数，越界为 nil（桌面 `switchLayoutByIndex` 越界静默忽略）。
    static func shortcutTarget(_ items: [LayoutBarItem], number: Int) -> LayoutBarItem? {
        items.indices.contains(number - 1) ? items[number - 1] : nil
    }
}
