import CoreGraphics
import Foundation

// iPad 详情区「窗格组」的纯逻辑：1~4 个窗格、哪格获焦、怎么排（按窗格数自动排 / 照搬桌面布局几何）。
// 无视图依赖，`IPadShellTests` 覆盖。

/// 窗格里放的东西：终端会话 / 远程或本机对话 / Bot 对话。可编码（SceneStorage、`openWindow(value:)` 用）。
struct DeckItem: Hashable, Codable, Sendable, Identifiable {
    enum Kind: String, Codable, Sendable { case terminal, chat, bot }

    var kind: Kind
    /// terminal = sessionId；chat = chatId；bot = `电脑id/botId`。
    var targetId: String
    var title: String
    /// 所在电脑（空 = 打开时按会话 / 对话反查）。
    var computerId: String = ""
    var engineId: String = ""

    var id: String { "\(kind.rawValue):\(computerId):\(targetId)" }

    /// 同一目标只开一格（两格接同一会话会建两条 WS、两份输入）。电脑 id 为空时只比目标。
    func sameTarget(as other: DeckItem) -> Bool {
        kind == other.kind && targetId == other.targetId
            && (computerId.isEmpty || other.computerId.isEmpty || computerId == other.computerId)
    }

    init(kind: Kind, targetId: String, title: String, computerId: String = "", engineId: String = "") {
        self.kind = kind
        self.targetId = targetId
        self.title = title
        self.computerId = computerId
        self.engineId = engineId
    }

    init(terminal route: TerminalRoute) {
        self.init(kind: .terminal, targetId: route.sessionId, title: route.title, computerId: route.computerId)
    }

    init(chat route: ChatRoute) {
        self.init(kind: .chat, targetId: route.chatId, title: route.title, computerId: route.computerId,
                  engineId: route.engineId)
    }

    static func bot(_ id: String, title: String = "Bot") -> DeckItem {
        DeckItem(kind: .bot, targetId: id, title: title)
    }

    var terminalRoute: TerminalRoute { TerminalRoute(sessionId: targetId, title: title, computerId: computerId) }
    var chatRoute: ChatRoute { ChatRoute(chatId: targetId, title: title, engineId: engineId, computerId: computerId) }

    var symbol: String {
        switch kind {
        case .terminal: "apple.terminal"
        case .chat: computerId == LocalChatListItem.computerId ? "iphone" : "bubble.left.and.bubble.right"
        case .bot: "person.crop.circle"
        }
    }
}

/// 窗格排布几何：叶子 = 窗格下标（0-based），split 按权重切分。由桌面 `LayoutShape` 转来或按窗格数自动生成。
indirect enum DeckShape: Equatable, Codable, Sendable {
    case pane(Int)
    case split(horizontal: Bool, children: [DeckShape], weights: [Double])

    var paneIndexes: [Int] {
        switch self {
        case .pane(let i): [i]
        case .split(_, let children, _): children.flatMap(\.paneIndexes)
        }
    }

    /// 桌面布局几何（pane 序号 1-based）→ 窗格下标。
    init(_ shape: LayoutShape) {
        switch shape {
        case .pane(let ordinal): self = .pane(ordinal - 1)
        case .split(let horizontal, let children, let weights):
            self = .split(horizontal: horizontal, children: children.map(DeckShape.init), weights: weights)
        }
    }

    /// 窄 / 竖向区域的排法：2 = 上下；3 = 上 1 下 2；4 = 田字。
    static func compact(count: Int) -> DeckShape {
        switch count {
        case ...1: return .pane(0)
        case 2: return .split(horizontal: false, children: [.pane(0), .pane(1)], weights: [1, 1])
        case 3:
            return .split(horizontal: false, children: [
                .pane(0), .split(horizontal: true, children: [.pane(1), .pane(2)], weights: [1, 1]),
            ], weights: [1, 1])
        default: return automatic(count: count)
        }
    }

    /// 按窗格数自动排（宽区域）：1 = 整块；2 = 左右（stacked 时上下）；3 = 左一右二；4 = 田字。
    static func automatic(count: Int, stacked: Bool = false) -> DeckShape {
        switch count {
        case ...1: return .pane(0)
        case 2: return .split(horizontal: !stacked, children: [.pane(0), .pane(1)], weights: [1, 1])
        case 3:
            return .split(horizontal: true, children: [
                .pane(0), .split(horizontal: false, children: [.pane(1), .pane(2)], weights: [1, 1]),
            ], weights: [1, 1])
        default:
            return .split(horizontal: false, children: [
                .split(horizontal: true, children: [.pane(0), .pane(1)], weights: [1, 1]),
                .split(horizontal: true, children: [.pane(2), .pane(3)], weights: [1, 1]),
            ], weights: [1, 1])
        }
    }

    /// 各窗格的矩形（窗格间留 spacing）。用「下标 → 矩形」而不是递归视图，窗格增减时其余窗格身份不变、终端不重连。
    func frames(in rect: CGRect, spacing: CGFloat) -> [Int: CGRect] {
        switch self {
        case .pane(let i):
            return [i: rect]
        case .split(let horizontal, let children, let weights):
            guard !children.isEmpty else { return [:] }
            let valid = weights.count == children.count && weights.allSatisfy { $0 > 0 }
            let w = valid ? weights : Array(repeating: 1, count: children.count)
            let total = w.reduce(0, +)
            let length = (horizontal ? rect.width : rect.height) - spacing * CGFloat(children.count - 1)
            var offset = horizontal ? rect.minX : rect.minY
            var result: [Int: CGRect] = [:]
            for (child, weight) in zip(children, w) {
                let size = max(0, length * CGFloat(weight / total))
                let sub = horizontal
                    ? CGRect(x: offset, y: rect.minY, width: size, height: rect.height)
                    : CGRect(x: rect.minX, y: offset, width: rect.width, height: size)
                result.merge(child.frames(in: sub, spacing: spacing)) { a, _ in a }
                offset += size + spacing
            }
            return result
        }
    }
}

/// 详情区窗格组。
struct DeckState: Equatable, Codable, Sendable {
    struct Pane: Equatable, Codable, Identifiable, Sendable {
        var id = UUID()
        var item: DeckItem?
    }

    static let maxPanes = 4

    var panes: [Pane] = [Pane()]
    var focused = 0
    /// 照搬桌面布局时的几何；窗格数变化即失效回到自动排。
    var mirrorShape: DeckShape?
    /// 两格时上下排（默认左右）。
    var stacked = false
    /// 一次性的「让某格接住键盘」请求：只有键盘切窗格（⌘[ / ⌘]）会发，命中的那一格的终端消费后清掉。
    /// 点按获焦不发、并清掉未消费的请求——触屏点按窗格时不该弹出软键盘。
    /// 运行期状态：不进 `CodingKeys`，不随 SceneStorage 持久化（否则恢复窗口时会凭空抢焦点）。
    struct KeyboardFocusRequest: Equatable, Sendable {
        var paneId: UUID
        /// 单调递增序号：同一格连续两次请求也能区分。
        var serial: Int
    }

    private(set) var keyboardFocusRequest: KeyboardFocusRequest?
    private var keyboardFocusSerial = 0

    private enum CodingKeys: String, CodingKey { case panes, focused, mirrorShape, stacked }

    init() {}

    /// 某格当前应消费的请求序号；0 = 没有发给这一格的请求。
    func keyboardFocusSerial(for paneId: UUID) -> Int {
        keyboardFocusRequest?.paneId == paneId ? keyboardFocusRequest?.serial ?? 0 : 0
    }

    /// 命中的终端接住键盘后调用：序号对得上才清（期间又发了新请求就保留新的）。
    mutating func consumeKeyboardFocus(serial: Int) {
        if keyboardFocusRequest?.serial == serial { keyboardFocusRequest = nil }
    }

    private mutating func requestKeyboardFocus() {
        guard panes.indices.contains(focused) else { return }
        keyboardFocusSerial += 1
        keyboardFocusRequest = KeyboardFocusRequest(paneId: panes[focused].id, serial: keyboardFocusSerial)
    }

    var focusedItem: DeckItem? { panes.indices.contains(focused) ? panes[focused].item : nil }

    /// 宽区域（横屏）下的排布：照搬的桌面几何优先，否则按格数自动排。
    var shape: DeckShape {
        if let mirrorShape, Set(mirrorShape.paneIndexes) == Set(panes.indices) { return mirrorShape }
        return .automatic(count: panes.count, stacked: stacked)
    }

    /// 详情区宽度低于此值视为窄区域（iPad Pro 13 竖屏的详情区约 700~1000pt）。
    static let compactWidth: CGFloat = 900

    /// 区域是否窄 / 竖向：窄时不照搬桌面比例、不左右排（4 格横排每格只剩 ~170pt，终端字小到看不清）。
    static func isCompact(_ size: CGSize) -> Bool {
        size.width < compactWidth || size.height > size.width
    }

    /// 按详情区实际宽高选排布：宽且横向 → `shape`（桌面比例 / 自动排）；窄或竖向 → `DeckShape.compact`。
    func shape(for size: CGSize) -> DeckShape {
        Self.isCompact(size) ? .compact(count: panes.count) : shape
    }

    /// 在获焦窗格打开；该目标已在别的窗格里就只切焦点。
    mutating func open(_ item: DeckItem) {
        keyboardFocusRequest = nil
        if let existing = index(of: item) {
            focused = existing
            panes[existing].item = merged(panes[existing].item, item)
            return
        }
        if !panes.indices.contains(focused) { focused = 0 }
        panes[focused].item = item
    }

    /// 新开一格放进去（已满则替换获焦窗格）。用于「终端 + 对话」并排。
    mutating func openInNewPane(_ item: DeckItem) {
        keyboardFocusRequest = nil
        if let existing = index(of: item) {
            focused = existing
            panes[existing].item = merged(panes[existing].item, item)
            return
        }
        // 只有一格且是空的：直接放
        if panes.count == 1, panes[0].item == nil {
            panes[0].item = item
            focused = 0
            return
        }
        guard panes.count < Self.maxPanes else { return open(item) }
        panes.append(Pane(item: item))
        focused = panes.count - 1
        mirrorShape = nil
    }

    /// 新增空窗格并获焦（下一次打开就落进去）。
    mutating func addPane() {
        guard panes.count < Self.maxPanes else { return }
        panes.append(Pane())
        focused = panes.count - 1
        mirrorShape = nil
    }

    /// 点按获焦：不请求键盘，并作废尚未消费的键盘请求。
    mutating func focus(_ index: Int) {
        guard panes.indices.contains(index) else { return }
        focused = index
        keyboardFocusRequest = nil
    }

    mutating func focusNext() {
        guard !panes.isEmpty else { return }
        focused = (focused + 1) % panes.count
        requestKeyboardFocus()
    }

    mutating func focusPrevious() {
        guard !panes.isEmpty else { return }
        focused = (focused - 1 + panes.count) % panes.count
        requestKeyboardFocus()
    }

    /// ⌘W：多格时关掉获焦窗格；只剩一格时清空它。
    mutating func closeFocused() { close(at: focused) }

    mutating func close(at index: Int) {
        guard panes.indices.contains(index) else { return }
        if panes.count == 1 {
            panes[0].item = nil
            return
        }
        panes.remove(at: index)
        mirrorShape = nil
        if focused >= panes.count { focused = panes.count - 1 } else if focused > index { focused -= 1 }
    }

    /// 某目标被删除（本机对话删掉了）：清掉对应窗格。
    mutating func remove(_ item: DeckItem) {
        if let i = index(of: item) { close(at: i) }
    }

    /// 照搬桌面布局：每个桌面 pane 一格（取该 pane 聚焦的终端 / 当前的对话标签，否则第一个），几何沿用桌面比例。
    /// Agent 对话卡开成对话窗格（同一个 chatId）。
    /// 超过 4 个 pane 时取前 4 个有会话的 pane、自动排。
    mutating func mirror(_ group: MirrorGroup) {
        keyboardFocusRequest = nil
        let byPane = Dictionary(grouping: group.cards.filter { $0.paneOrdinal != nil }, by: { $0.paneOrdinal ?? 0 })
        func item(_ ordinal: Int) -> DeckItem? {
            let cards = byPane[ordinal] ?? []
            guard let card = cards.first(where: \.isActiveLeaf) ?? cards.first else { return nil }
            return card.deckItem(computerId: group.computerId)
        }
        if let layout = group.shape, layout.paneCount <= Self.maxPanes, !byPane.isEmpty {
            panes = (1...layout.paneCount).map { Pane(item: item($0)) }
            mirrorShape = DeckShape(layout)
        } else {
            let ordinals = byPane.keys.sorted()
            var items = ordinals.compactMap(item)
            if items.isEmpty {
                // 无 pane 归属（孤儿 / 手机远程会话组）：按卡片顺序取
                items = group.cards.map { $0.deckItem(computerId: group.computerId) }
            }
            items = Array(items.prefix(Self.maxPanes))
            panes = items.isEmpty ? [Pane()] : items.map { Pane(item: $0) }
            mirrorShape = nil
        }
        focused = panes.firstIndex { $0.item != nil } ?? 0
    }

    private func index(of item: DeckItem) -> Int? {
        panes.firstIndex { $0.item?.sameTarget(as: item) == true }
    }

    /// 已开的条目补上电脑 / 标题（调试路由先只知道 id）。
    private func merged(_ old: DeckItem?, _ new: DeckItem) -> DeckItem {
        guard var old else { return new }
        if old.computerId.isEmpty { old.computerId = new.computerId }
        if !new.title.isEmpty { old.title = new.title }
        if old.engineId.isEmpty { old.engineId = new.engineId }
        return old
    }
}
