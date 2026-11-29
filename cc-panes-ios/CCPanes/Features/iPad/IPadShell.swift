import Foundation
import SwiftUI

// iPad 外壳的纯逻辑（无视图依赖，`IPadShellTests` 覆盖）：何时走三栏、侧栏分区、快捷键表与命令分发。

/// 首页形态：iPhone / 窄窗口（Slide Over、窄分屏）= 底部 tab；iPad 宽窗口 = 三栏分栏。
enum HomeLayout: Equatable {
    case tabs, split

    /// 只在 iPad 的 regular 宽度下分栏。iPhone Pro Max 横屏也是 regular，但保持 iPhone 现状不动。
    static func resolve(isPad: Bool, horizontal: UserInterfaceSizeClass?) -> HomeLayout {
        isPad && horizontal == .regular ? .split : .tabs
    }
}

/// 侧栏分区（⌘1…⌘5 依次对应前五个；⌘K = 搜索）。
enum IPadSection: String, CaseIterable, Identifiable, Hashable, Codable, Sendable {
    case chat, contacts, terminal, workspace, local, search

    var id: String { rawValue }

    var title: String {
        switch self {
        case .chat: "对话"
        case .contacts: "通讯录"
        case .terminal: "终端"
        case .workspace: "工作区"
        case .local: "本机会话"
        case .search: "搜索"
        }
    }

    var symbol: String {
        switch self {
        case .chat: "bubble.left.and.bubble.right"
        case .contacts: "person.2"
        case .terminal: "apple.terminal"
        case .workspace: "folder"
        case .local: "iphone"
        case .search: "magnifyingglass"
        }
    }

    /// 数据刷新与跨 tab 跳转沿用 HomeTab：本机会话没有远程数据，按「对话」算。
    var homeTab: HomeTab {
        switch self {
        case .chat, .local: .chat
        case .contacts: .contacts
        case .terminal: .terminal
        case .workspace: .workspace
        case .search: .search
        }
    }

    /// 快捷键数字（1-based）；搜索走 ⌘K。
    var shortcutDigit: Int? {
        guard let index = Self.numbered.firstIndex(of: self) else { return nil }
        return index + 1
    }

    static let numbered: [IPadSection] = [.chat, .contacts, .terminal, .workspace, .local]

    /// 路由切到某个 HomeTab（统一搜索 / 状态条跳转）时侧栏跟着走；已在同一 HomeTab 下（本机会话 ↔ 对话）不动。
    static func from(_ tab: HomeTab, current: IPadSection) -> IPadSection {
        if current.homeTab == tab { return current }
        switch tab {
        case .chat: return .chat
        case .contacts: return .contacts
        case .terminal: return .terminal
        case .workspace: return .workspace
        case .search: return .search
        }
    }
}

/// 硬件键盘命令。全部带 ⌘：Ctrl / Esc / 方向键等不注册任何快捷键，终端获焦时原样直通。
enum IPadCommand: Equatable, Hashable, Sendable {
    case section(IPadSection)
    case search
    case newSession
    case previousPane
    case nextPane
    case closePane
    case splitPane
}

/// 一条快捷键：按键字符 + 修饰键（只用 ⌘ / ⌘⇧ / ⌘⌥）。
struct IPadKeyBinding: Equatable, Sendable {
    var title: String
    var key: Character
    var shift = false
    var command: IPadCommand

    static let all: [IPadKeyBinding] = IPadSection.numbered.map { section in
        IPadKeyBinding(title: section.title, key: Character(String(section.shortcutDigit ?? 0)), command: .section(section))
    } + [
        IPadKeyBinding(title: "搜索", key: "k", command: .search),
        IPadKeyBinding(title: "新建对话", key: "n", command: .newSession),
        IPadKeyBinding(title: "上一个窗格", key: "[", command: .previousPane),
        IPadKeyBinding(title: "下一个窗格", key: "]", command: .nextPane),
        IPadKeyBinding(title: "关闭当前窗格", key: "w", command: .closePane),
        IPadKeyBinding(title: "新增窗格", key: "d", command: .splitPane),
    ]

    static func binding(for command: IPadCommand) -> IPadKeyBinding? { all.first { $0.command == command } }
}

/// 一个 iPad 窗口（scene）的外壳状态：侧栏分区 + 详情窗格 + 「新建对话」sheet + 搜索框聚焦请求。
struct IPadShellState: Equatable, Codable {
    var section: IPadSection = .chat
    var deck = DeckState()
    var showNewChat = false
    /// 每次 +1 请求聚焦搜索框（⌘K）。
    var searchFocusRequest = 0

    enum CodingKeys: String, CodingKey { case section, deck }

    init(section: IPadSection = .chat, deck: DeckState = DeckState()) {
        self.section = section
        self.deck = deck
    }

    mutating func perform(_ command: IPadCommand) {
        switch command {
        case .section(let next): section = next
        case .search:
            section = .search
            searchFocusRequest += 1
        case .newSession: showNewChat = true
        case .previousPane: deck.focusPrevious()
        case .nextPane: deck.focusNext()
        case .closePane: deck.closeFocused()
        case .splitPane: deck.addPane()
        }
    }

    /// 能否执行（菜单置灰）：窗格切换要至少两格；关闭要有内容或多格。
    func canPerform(_ command: IPadCommand) -> Bool {
        switch command {
        case .previousPane, .nextPane: deck.panes.count > 1
        case .closePane: deck.panes.count > 1 || deck.panes.first?.item != nil
        case .splitPane: deck.panes.count < DeckState.maxPanes
        default: true
        }
    }

    // MARK: - SceneStorage 持久化（每个窗口各自一份）

    var encoded: String {
        guard let data = try? JSONEncoder().encode(self) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

    static func decode(_ raw: String) -> IPadShellState? {
        guard !raw.isEmpty else { return nil }
        return try? JSONDecoder().decode(IPadShellState.self, from: Data(raw.utf8))
    }
}
