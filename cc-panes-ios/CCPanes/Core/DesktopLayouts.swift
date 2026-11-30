import Foundation

// 桌面布局条（web/components/layoutbar）要的「布局本身」信息：纯函数，单测覆盖。
// 与 MirrorGroup 的区别：MirrorGroup 只收「有活会话」的布局且把桌面当前布局提到最前；
// 布局条要的是桌面原顺序的**全部**普通布局（空布局也在条上），状态桁再按 layoutId join 镜像组。

/// 卡片类型计数桁（web `layoutTypeSummary.ts` + `lib/tabContentType.ts` 的四桁分组）：
/// 终端（含 dsh / agent-chat）/ 浏览器 / 文件（editor / review / file-explorer）/ 工具（memory-manager）。
/// 各桁之和 = 标签总数。
struct LayoutTypeCounts: Equatable, Sendable {
    var terminal = 0
    var browser = 0
    var files = 0
    var tools = 0

    var total: Int { terminal + browser + files + tools }

    enum Group: CaseIterable, Sendable {
        case terminal, browser, files, tools
    }

    func count(_ group: Group) -> Int {
        switch group {
        case .terminal: terminal
        case .browser: browser
        case .files: files
        case .tools: tools
        }
    }

    /// contentType → 分组；未知类型不计（与 web 一致：映射表外的类型不进任何桁）。
    static func group(of tab: LayoutTab) -> Group? {
        switch tab.contentType {
        case "terminal", "dsh", "agent-chat": .terminal
        case "browser": .browser
        case "editor", "review", "file-explorer": .files
        case "memory-manager": .tools
        // 字段演进期的旧快照缺 contentType：按终端字段兜底（同 LayoutTab.isTerminal）
        case "": tab.isTerminal ? .terminal : nil
        default: nil
        }
    }
}

/// 布局 ↔ 工作空间绑定（web `utils/layoutWorkspace.ts`）：手动绑定优先，否则取首个终端标签的工作空间。
struct LayoutWorkspaceBinding: Equatable, Sendable {
    var name: String
    var manual: Bool
}

/// 布局条上的一个桌面布局。
struct DesktopLayoutInfo: Equatable, Sendable, Identifiable {
    var id: String
    var name: String
    /// 电脑上当前打开的布局。
    var isCurrent: Bool
    var workspace: LayoutWorkspaceBinding?
    var typeCounts: LayoutTypeCounts
}

/// 快照 → 布局条的布局列表：保持桌面顺序，跳过星标布局（web `isNormalLayout`）与无 id 的坏条目。
func desktopLayoutInfos(_ snapshot: LayoutSnapshot?) -> [DesktopLayoutInfo] {
    guard let snapshot else { return [] }
    return snapshot.layouts.compactMap { layout in
        guard !layout.id.isEmpty, layout.kind != "starred" else { return nil }
        let tabs = layout.rootPane.map(paneTabsDepthFirst) ?? []
        var counts = LayoutTypeCounts()
        for tab in tabs {
            switch LayoutTypeCounts.group(of: tab) {
            case .terminal: counts.terminal += 1
            case .browser: counts.browser += 1
            case .files: counts.files += 1
            case .tools: counts.tools += 1
            case nil: break
            }
        }
        return DesktopLayoutInfo(id: layout.id, name: layout.name,
                                 isCurrent: layout.id == snapshot.currentLayoutId,
                                 workspace: layoutWorkspaceBinding(layout, tabs: tabs),
                                 typeCounts: counts)
    }
}

func layoutWorkspaceBinding(_ layout: LayoutEntry, tabs: [LayoutTab]) -> LayoutWorkspaceBinding? {
    if let manual = nonEmpty(layout.workspaceName?.trimmingCharacters(in: .whitespacesAndNewlines)) {
        return LayoutWorkspaceBinding(name: manual, manual: true)
    }
    for tab in tabs where tab.contentType == "terminal" {
        if let name = nonEmpty(tab.workspaceName?.trimmingCharacters(in: .whitespacesAndNewlines)) {
            return LayoutWorkspaceBinding(name: name, manual: false)
        }
    }
    return nil
}

private func paneTabsDepthFirst(_ node: PaneNode) -> [LayoutTab] {
    switch node {
    case .panel(_, _, let tabs): tabs
    case .split(let children, _, _): children.flatMap(paneTabsDepthFirst)
    }
}
