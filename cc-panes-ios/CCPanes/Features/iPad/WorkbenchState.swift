import CoreGraphics
import Foundation
import SwiftUI

// iPad 工作台（桌面式外壳）的纯逻辑：会话标签 + 1/2/4 分屏 + 聚焦格 + 侧栏开合。
// 无视图依赖，`WorkbenchStateTests` 覆盖。

/// 主区分屏：单屏 / 两格 / 四格。
enum SplitLayout: Int, Codable, CaseIterable, Identifiable, Sendable {
    case one = 1, two = 2, four = 4

    var id: Int { rawValue }

    var title: String {
        switch self {
        case .one: "单屏"
        case .two: "两分屏"
        case .four: "四分屏"
        }
    }

    var symbol: String {
        switch self {
        case .one: "rectangle"
        case .two: "rectangle.split.2x1"
        case .four: "square.grid.2x2"
        }
    }

    /// 各格矩形：两格在宽区域左右排、窄 / 竖向区域上下排；四格田字。
    func frames(in rect: CGRect, spacing: CGFloat) -> [CGRect] {
        switch self {
        case .one:
            return [rect]
        case .two:
            if Self.isWide(rect.size) {
                let w = (rect.width - spacing) / 2
                return [CGRect(x: rect.minX, y: rect.minY, width: w, height: rect.height),
                        CGRect(x: rect.minX + w + spacing, y: rect.minY, width: w, height: rect.height)]
            }
            let h = (rect.height - spacing) / 2
            return [CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: h),
                    CGRect(x: rect.minX, y: rect.minY + h + spacing, width: rect.width, height: h)]
        case .four:
            let w = (rect.width - spacing) / 2, h = (rect.height - spacing) / 2
            return [(0, 0), (1, 0), (0, 1), (1, 1)].map { col, row in
                CGRect(x: rect.minX + CGFloat(col) * (w + spacing), y: rect.minY + CGFloat(row) * (h + spacing),
                       width: w, height: h)
            }
        }
    }

    /// 宽区域：横向且至少 700pt（竖屏 iPad 两格左右排每格不到 400pt，终端字小到看不清）。
    static func isWide(_ size: CGSize) -> Bool { size.width >= 700 && size.width >= size.height }
}

/// 一个打开的会话标签。
struct WorkbenchTab: Codable, Equatable, Identifiable, Sendable {
    var id = UUID()
    var item: DeckItem
    /// 用户在 iPad 上手动改的标题（nil = 跟随会话标题）。只在本窗口生效：桌面标签名没有远程写接口。
    var customTitle: String?
}

/// 硬件键盘 / 菜单栏 / 命令面板共用的命令。
enum WorkbenchCommand: Hashable, Sendable {
    /// ⌘1…⌘9：第 n 个标签（0-based）。
    case selectTab(Int)
    case previousCell
    case nextCell
    case newSession
    case closeTab
    case toggleSidebar
    case commandPalette
    case split(SplitLayout)
}

/// 命令执行后需要界面出面的事（弹面板 / 弹新建）。一次性，不进状态。
enum WorkbenchRequest: Equatable, Sendable {
    case newSession
    case palette
}

/// 侧栏面板视图（桌面活动栏「工作空间 / 联系人 / 设备」）。
enum SidebarView: String, Codable, CaseIterable, Sendable {
    case explorer, contacts, devices
}

/// 一个 iPad 窗口（scene）的工作台状态。标签与分屏随 SceneStorage 恢复；键盘请求这类一次性字段不持久化。
struct WorkbenchState: Equatable, Codable {
    private(set) var tabs: [WorkbenchTab] = []
    private(set) var split: SplitLayout = .one
    /// 每格显示哪个标签（nil = 空格）；个数恒等于 `split.rawValue`，同一标签至多出现在一格。
    private(set) var cells: [UUID?] = [nil]
    private(set) var focusedCell = 0
    var sidebarVisible = true
    /// 侧栏面板当前视图（桌面 Sidebar.tsx 的 activeView：活动栏图标切换）。
    private(set) var sidebarView: SidebarView = .explorer
    /// 侧栏面板是否展开（收起时活动栏保留）。
    private(set) var sidebarPanelOpen = true
    /// 侧栏当前展示哪台电脑（nil = 第一台）。
    var computerId: String?

    /// 一次性的「让某格的终端接住键盘」请求：只有键盘命令（⌘[ ⌘] ⌘1-9）会发，点按切格不发（不弹软键盘）。
    struct KeyboardFocusRequest: Equatable, Sendable {
        var cell: Int
        var serial: Int
    }

    private(set) var keyboardFocusRequest: KeyboardFocusRequest?
    private var keyboardSerial = 0

    private enum CodingKeys: String, CodingKey {
        case tabs, split, cells, focusedCell, sidebarVisible, sidebarView, sidebarPanelOpen, computerId
    }

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        tabs = try c.decodeIfPresent([WorkbenchTab].self, forKey: .tabs) ?? []
        split = try c.decodeIfPresent(SplitLayout.self, forKey: .split) ?? .one
        cells = try c.decodeIfPresent([UUID?].self, forKey: .cells) ?? [nil]
        focusedCell = try c.decodeIfPresent(Int.self, forKey: .focusedCell) ?? 0
        sidebarVisible = try c.decodeIfPresent(Bool.self, forKey: .sidebarVisible) ?? true
        sidebarView = (try? c.decodeIfPresent(SidebarView.self, forKey: .sidebarView)) ?? .explorer
        sidebarPanelOpen = try c.decodeIfPresent(Bool.self, forKey: .sidebarPanelOpen) ?? true
        computerId = try c.decodeIfPresent(String.self, forKey: .computerId)
        normalize()
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(tabs, forKey: .tabs)
        try c.encode(split, forKey: .split)
        try c.encode(cells, forKey: .cells)
        try c.encode(focusedCell, forKey: .focusedCell)
        try c.encode(sidebarVisible, forKey: .sidebarVisible)
        try c.encode(sidebarView, forKey: .sidebarView)
        try c.encode(sidebarPanelOpen, forKey: .sidebarPanelOpen)
        try c.encodeIfPresent(computerId, forKey: .computerId)
    }

    // MARK: - 查询

    func tab(inCell index: Int) -> WorkbenchTab? {
        guard cells.indices.contains(index), let id = cells[index] else { return nil }
        return tabs.first { $0.id == id }
    }

    /// 聚焦格里的标签（标签栏高亮的那个）。
    var activeTab: WorkbenchTab? { tab(inCell: focusedCell) }

    func cell(of tabId: UUID) -> Int? { cells.firstIndex(of: tabId) }

    func keyboardFocusSerial(forCell index: Int) -> Int {
        keyboardFocusRequest?.cell == index ? keyboardFocusRequest?.serial ?? 0 : 0
    }

    // MARK: - 打开 / 切换

    enum Placement: Equatable, Sendable {
        /// 在聚焦格打开（已在别的格显示就只切焦点）。
        case focused
        /// 在旁边的格打开：单屏时先切成两格。
        case beside
    }

    /// 打开会话：同一目标只开一个标签。
    mutating func open(_ item: DeckItem, placement: Placement = .focused) {
        let id = upsert(item)
        switch placement {
        case .focused: show(id)
        case .beside: showBeside(id)
        }
    }

    /// 切到某个标签：已在某格显示 → 聚焦那格；否则放进聚焦格。
    mutating func show(_ tabId: UUID) {
        guard tabs.contains(where: { $0.id == tabId }) else { return }
        keyboardFocusRequest = nil
        if let existing = cell(of: tabId) {
            focusedCell = existing
        } else {
            cells[focusedCell] = tabId
        }
    }

    /// 在聚焦格旁边打开：优先空格，否则聚焦格的下一格；单屏先切两格。
    mutating func showBeside(_ tabId: UUID) {
        guard tabs.contains(where: { $0.id == tabId }) else { return }
        keyboardFocusRequest = nil
        if let existing = cell(of: tabId) {
            focusedCell = existing
            return
        }
        if split == .one {
            split = .two
            cells.append(nil)
        }
        let target = cells.indices.first { $0 != focusedCell && cells[$0] == nil } ?? (focusedCell + 1) % cells.count
        cells[target] = tabId
        focusedCell = target
    }

    /// ⌘1…⌘9。
    mutating func selectTab(at index: Int) {
        guard tabs.indices.contains(index) else { return }
        show(tabs[index].id)
        requestKeyboardFocus()
    }

    /// 按桌面布局分屏：前 4 个会话依次进格，格数取 1 / 2 / 4。
    mutating func mirror(_ items: [DeckItem]) {
        var ids: [UUID] = []
        for item in items.prefix(4) { ids.append(upsert(item)) }
        guard !ids.isEmpty else { return }
        keyboardFocusRequest = nil
        split = ids.count == 1 ? .one : ids.count == 2 ? .two : .four
        cells = (0..<split.rawValue).map { $0 < ids.count ? ids[$0] : nil }
        focusedCell = 0
    }

    // MARK: - 关闭

    /// 关闭标签：显示它的那一格由相邻、且没在别处显示的标签补位（先右后左），没有就留空。
    mutating func closeTab(_ tabId: UUID) {
        guard let index = tabs.firstIndex(where: { $0.id == tabId }) else { return }
        tabs.remove(at: index)
        guard let slot = cell(of: tabId) else { return }
        let candidates = Array(tabs[index...]) + tabs[..<index].reversed()
        cells[slot] = candidates.first { !cells.contains($0.id) }?.id
        keyboardFocusRequest = nil
    }

    /// ⌘W：关闭聚焦格里的标签。
    mutating func closeFocusedTab() {
        if let id = cells[focusedCell] { closeTab(id) }
    }

    /// 关闭其他标签（桌面「关闭其他标签」）。
    mutating func closeOtherTabs(keeping tabId: UUID) {
        guard tabs.contains(where: { $0.id == tabId }) else { return }
        for tab in tabs where tab.id != tabId { closeTab(tab.id) }
        show(tabId)
    }

    /// 关闭左侧 / 右侧的标签（桌面「关闭左侧 / 右侧标签」）。
    mutating func closeTabs(besides tabId: UUID, toLeft: Bool) {
        guard let index = tabs.firstIndex(where: { $0.id == tabId }) else { return }
        let doomed = toLeft ? tabs[..<index] : tabs[(index + 1)...]
        for tab in doomed { closeTab(tab.id) }
    }

    /// 目标已不存在（本机对话被删）。
    mutating func remove(_ item: DeckItem) {
        if let tab = tabs.first(where: { $0.item.sameTarget(as: item) }) { closeTab(tab.id) }
    }

    // MARK: - 重命名

    /// 重命名标签：去首尾空白后为空 = 恢复跟随会话标题；过长截断到 `maxTitleLength`。
    mutating func rename(_ tabId: UUID, to title: String) {
        guard let index = tabs.firstIndex(where: { $0.id == tabId }) else { return }
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        tabs[index].customTitle = trimmed.isEmpty ? nil : String(trimmed.prefix(Self.maxTitleLength))
    }

    static let maxTitleLength = 80

    // MARK: - 分屏 / 焦点

    /// 改格数：变多时用还没显示的标签依次补进新格；变少时保住聚焦格的内容。
    mutating func setSplit(_ next: SplitLayout) {
        guard next != split else { return }
        keyboardFocusRequest = nil
        let count = next.rawValue
        if count > cells.count {
            var pool = tabs.map(\.id).filter { !cells.contains($0) }
            while cells.count < count { cells.append(pool.isEmpty ? nil : pool.removeFirst()) }
        } else {
            let focusedId = cells[focusedCell]
            cells = Array(cells.prefix(count))
            if focusedCell >= count {
                cells[count - 1] = focusedId
                focusedCell = count - 1
            }
        }
        split = next
    }

    /// 点按获焦：不请求键盘，并作废尚未消费的请求。
    mutating func focus(cell index: Int) {
        guard cells.indices.contains(index) else { return }
        focusedCell = index
        keyboardFocusRequest = nil
    }

    mutating func focusNext() { moveFocus(by: 1) }
    mutating func focusPrevious() { moveFocus(by: -1) }

    private mutating func moveFocus(by delta: Int) {
        guard cells.count > 1 else { return }
        focusedCell = (focusedCell + delta + cells.count) % cells.count
        requestKeyboardFocus()
    }

    /// 命中的终端接住键盘后调用：序号对得上才清（期间又发了新请求就保留新的）。
    mutating func consumeKeyboardFocus(serial: Int) {
        if keyboardFocusRequest?.serial == serial { keyboardFocusRequest = nil }
    }

    private mutating func requestKeyboardFocus() {
        keyboardSerial += 1
        keyboardFocusRequest = KeyboardFocusRequest(cell: focusedCell, serial: keyboardSerial)
    }

    // MARK: - 侧栏面板

    /// 活动栏点图标（桌面 `toggleView`）：点当前已展开的视图 = 收起面板；否则切到该视图并展开。
    mutating func toggleSidebarView(_ view: SidebarView) {
        if sidebarVisible, sidebarPanelOpen, sidebarView == view {
            sidebarPanelOpen = false
        } else {
            showSidebarView(view)
        }
    }

    /// 拖动分隔线越过下限 / 双击分隔线：收起面板（活动栏保留）。
    mutating func collapseSidebarPanel() {
        sidebarPanelOpen = false
    }

    /// 跳转入口（「管理电脑」、Bot 详情等）：切到该视图并保证侧栏与面板都展开。
    mutating func showSidebarView(_ view: SidebarView) {
        sidebarView = view
        sidebarPanelOpen = true
        sidebarVisible = true
    }

    // MARK: - 命令

    /// 执行命令；返回需要界面出面的请求。
    @discardableResult
    mutating func perform(_ command: WorkbenchCommand) -> WorkbenchRequest? {
        switch command {
        case .selectTab(let index): selectTab(at: index)
        case .previousCell: focusPrevious()
        case .nextCell: focusNext()
        case .closeTab: closeFocusedTab()
        case .toggleSidebar: sidebarVisible.toggle()
        case .split(let layout): setSplit(layout)
        case .newSession: return .newSession
        case .commandPalette: return .palette
        }
        return nil
    }

    /// 能否执行（菜单置灰）。
    func canPerform(_ command: WorkbenchCommand) -> Bool {
        switch command {
        case .selectTab(let index): tabs.indices.contains(index)
        case .previousCell, .nextCell: cells.count > 1
        case .closeTab: activeTab != nil
        case .split(let layout): layout != split
        case .newSession, .toggleSidebar, .commandPalette: true
        }
    }

    // MARK: - 内部

    /// 加入或更新同目标的标签，返回标签 id。
    private mutating func upsert(_ item: DeckItem) -> UUID {
        if let index = tabs.firstIndex(where: { $0.item.sameTarget(as: item) }) {
            tabs[index].item = Self.merged(tabs[index].item, item)
            return tabs[index].id
        }
        let tab = WorkbenchTab(item: item)
        tabs.append(tab)
        return tab.id
    }

    /// 已开的条目补上电脑 / 标题（调试路由先只知道 id）。
    private static func merged(_ old: DeckItem, _ new: DeckItem) -> DeckItem {
        var old = old
        if old.computerId.isEmpty { old.computerId = new.computerId }
        if !new.title.isEmpty { old.title = new.title }
        if old.engineId.isEmpty { old.engineId = new.engineId }
        return old
    }

    /// 解码后修正不变式：格数 = 分屏数、格里只放存在的标签且不重复、焦点在范围内。
    private mutating func normalize() {
        var seenTabs = Set<UUID>()
        tabs = tabs.filter { seenTabs.insert($0.id).inserted }
        let count = split.rawValue
        cells = Array(cells.prefix(count)) + Array(repeating: nil, count: max(0, count - cells.count))
        var seenCells = Set<UUID>()
        cells = cells.map { id in
            guard let id, seenTabs.contains(id), seenCells.insert(id).inserted else { return nil }
            return id
        }
        focusedCell = min(max(0, focusedCell), count - 1)
    }

    // MARK: - SceneStorage

    var encoded: String {
        guard let data = try? JSONEncoder().encode(self) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

    static func decode(_ raw: String) -> WorkbenchState? {
        guard !raw.isEmpty else { return nil }
        return try? JSONDecoder().decode(WorkbenchState.self, from: Data(raw.utf8))
    }
}

/// 一条快捷键：按键字符 + ⌘（只注册带 ⌘ 的组合：Ctrl / Esc / 方向键一律不注册，终端获焦时原样直通 PTY）。
struct WorkbenchKeyBinding: Equatable, Sendable {
    var title: String
    var key: Character
    var command: WorkbenchCommand

    static let all: [WorkbenchKeyBinding] = [
        WorkbenchKeyBinding(title: "新建会话", key: "t", command: .newSession),
        WorkbenchKeyBinding(title: "关闭标签", key: "w", command: .closeTab),
        WorkbenchKeyBinding(title: "上一个分屏", key: "[", command: .previousCell),
        WorkbenchKeyBinding(title: "下一个分屏", key: "]", command: .nextCell),
        WorkbenchKeyBinding(title: "显示 / 隐藏侧栏", key: "\\", command: .toggleSidebar),
        WorkbenchKeyBinding(title: "命令面板", key: "k", command: .commandPalette),
    ] + (1...9).map { n in
        WorkbenchKeyBinding(title: "标签 \(n)", key: Character(String(n)), command: .selectTab(n - 1))
    }

    static func binding(for command: WorkbenchCommand) -> WorkbenchKeyBinding? { all.first { $0.command == command } }

    /// 硬件键盘：⌘ + 字符 → 命令（菜单栏与 UI 测试按同一张表）。
    static func command(forKey key: Character) -> WorkbenchCommand? {
        all.first { $0.key == key }?.command
    }
}
