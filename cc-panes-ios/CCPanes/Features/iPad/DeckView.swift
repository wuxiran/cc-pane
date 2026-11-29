import SwiftUI

/// iPad 详情区：1~4 个窗格同屏（终端 / 对话任意组合），点哪格哪格获焦；⌘[ / ⌘] 切换、⌘W 关闭、⌘D 新增。
/// 各格共用详情列的一条导航栏（只有获焦格发布标题 / 工具栏，见 `paneView`），多格时每格顶上另有一条小标题；
/// 窗格按 `DeckShape.frames` 摆放——增删窗格时其余窗格身份不变，已开的终端不会重连。
struct DeckView: View {
    let hub: ConnectionHub
    @Binding var deck: DeckState
    @Environment(\.supportsMultipleWindows) private var supportsMultipleWindows
    @Environment(\.openWindow) private var openWindow

    private static let spacing: CGFloat = 8

    var body: some View {
        GeometryReader { geo in
            let shape = deck.shape(for: geo.size)
            let frames = shape.frames(in: CGRect(origin: .zero, size: geo.size), spacing: Self.spacing)
            ZStack(alignment: .topLeading) {
                ForEach(Array(deck.panes.enumerated()), id: \.element.id) { index, pane in
                    let frame = frames[index] ?? .zero
                    paneView(pane, index: index)
                        .frame(width: max(0, frame.width), height: max(0, frame.height))
                        .position(x: frame.midX, y: frame.midY)
                }
            }
            .frame(width: geo.size.width, height: geo.size.height)
            .animation(.snappy(duration: 0.25), value: shape)
        }
        .padding(deck.panes.count > 1 ? Self.spacing : 0)
        .background(deck.panes.count > 1 ? DK.canvas : Color.clear)
        .toolbar { deckToolbar }
    }

    // MARK: - 窗格

    /// 多格时每格顶上一条小标题（图标 + 标题 + 关闭），单格时不要（详情列导航栏就是它的栏）。
    /// 各格共用详情列那一条系统导航栏：只有获焦格发布标题与工具栏（`paneChromeSuppressed`），
    /// 和 iPadOS 上「工具栏跟随焦点」的习惯一致。不给每格套 NavigationStack——实测并排的栈会全部认领同一条栏。
    private func paneView(_ pane: DeckState.Pane, index: Int) -> some View {
        let focused = deck.focused == index
        let multi = deck.panes.count > 1
        return VStack(spacing: 0) {
            if multi { paneHeader(pane, index: index, focused: focused) }
            Group {
                if let item = pane.item {
                    DeckPaneContent(item: item, hub: hub,
                                    focusRequest: deck.keyboardFocusSerial(for: pane.id),
                                    onFocusConsumed: { deck.consumeKeyboardFocus(serial: $0) },
                                    onTouch: { focus(index) },
                                    onGone: { deck.remove(item) })
                        .id(item.id)
                } else {
                    emptyPane(index: index)
                }
            }
            .environment(\.paneChromeSuppressed, multi && !focused)
        }
        .background(DK.canvas)
        .clipShape(RoundedRectangle(cornerRadius: multi ? 14 : 0, style: .continuous))
        .overlay {
            if multi {
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(focused ? Color.accentColor : Color.secondary.opacity(0.25),
                                  lineWidth: focused ? 2.5 : 1)
                    .allowsHitTesting(false)
            }
        }
        // 对话 / 空窗格：点按获焦（终端由 TerminalHost.onTouch 报告，不和 SwiftTerm 抢手势）
        .simultaneousGesture(TapGesture().onEnded { focus(index) })
        .accessibilityElement(children: .contain)
        .accessibilityLabel("窗格 \(index + 1)\(focused ? "，当前" : "")")
    }

    private func paneHeader(_ pane: DeckState.Pane, index: Int, focused: Bool) -> some View {
        PaneHeader(symbol: pane.item?.symbol ?? "rectangle.dashed",
                   title: pane.item.map { headerTitle($0) } ?? "空窗格",
                   index: index, focused: focused,
                   onFocus: { focus(index) }, onClose: { deck.close(at: index) })
    }

    private func headerTitle(_ item: DeckItem) -> String {
        if item.kind == .bot { return hub.contacts.contact(item.targetId)?.name ?? item.title }
        if item.kind == .chat, let live = hub.links.lazy.compactMap({ $0.chats?.chats.first { $0.chatId == item.targetId } }).first {
            return live.displayTitle
        }
        let computer = item.computerId.isEmpty || item.computerId == LocalChatListItem.computerId
            || hub.links.count < 2 ? nil : hub.name(item.computerId)
        return [item.title, computer].compactMap { $0 }.joined(separator: " · ")
    }

    private func focus(_ index: Int) {
        guard deck.focused != index else { return }
        deck.focus(index)
    }

    /// 详情列导航栏左侧：窗格菜单（作用于获焦格）。
    @ToolbarContentBuilder
    private var deckToolbar: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            Menu {
                if deck.panes.count < DeckState.maxPanes {
                    Button("新增窗格", systemImage: "rectangle.split.2x1") { deck.addPane() }
                }
                if deck.panes.count == 2 {
                    Button(deck.stacked ? "改为左右并排" : "改为上下排列",
                           systemImage: deck.stacked ? "rectangle.split.2x1" : "rectangle.split.1x2") {
                        deck.stacked.toggle()
                        deck.mirrorShape = nil
                    }
                }
                if let item = deck.focusedItem, supportsMultipleWindows {
                    Button("在新窗口打开", systemImage: "macwindow.badge.plus") {
                        openWindow(id: CCPanesWindow.session, value: item)
                        deck.closeFocused()
                    }
                }
                if deck.panes.count > 1 || deck.focusedItem != nil {
                    Divider()
                    Button(deck.panes.count > 1 ? "关闭当前窗格" : "清空窗格", systemImage: "xmark", role: .destructive) {
                        deck.closeFocused()
                    }
                }
            } label: {
                Label("窗格", systemImage: deck.panes.count > 1 ? "square.grid.2x2" : "rectangle")
            }
            .hoverEffect(.highlight)
        }
    }

    private func emptyPane(index: Int) -> some View {
        ContentUnavailableView {
            Label(deck.panes.count > 1 ? "空窗格" : "选择一个会话", systemImage: "rectangle.dashed")
        } description: {
            Text(deck.panes.count > 1
                 ? "获焦后在左侧点按终端或对话，就会在这一格打开"
                 : "在左侧点按终端会话或对话即可在这里打开。长按条目可「在新窗格打开」，最多同屏 4 格。")
        } actions: {
            if deck.panes.count < DeckState.maxPanes {
                Button("新增窗格", systemImage: "rectangle.split.2x1") { deck.addPane() }
                    .hoverEffect(.highlight)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(DK.canvas)
        .contentShape(Rectangle())
        .navigationTitle(deck.panes.count > 1 ? "窗格 \(index + 1)" : "")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// 多格时每格顶上的小标题。窄格优先保标题：先隐藏格号、再隐藏图标，标题至少留约 6 个汉字宽。
private struct PaneHeader: View {
    let symbol: String
    let title: String
    let index: Int
    let focused: Bool
    let onFocus: () -> Void
    let onClose: () -> Void
    @State private var width: CGFloat = 400

    var body: some View {
        let chrome = PaneHeaderChrome.visible(width: width)
        HStack(spacing: 6) {
            if chrome.icon { Image(systemName: symbol).imageScale(.small) }
            Text(title)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(minWidth: min(PaneHeaderChrome.minTitleWidth, max(0, width - 44)), alignment: .leading)
                .layoutPriority(1)
            Spacer(minLength: 0)
            if chrome.index { Text("\(index + 1)").monospacedDigit().foregroundStyle(.tertiary) }
            Button(action: onClose) {
                Image(systemName: "xmark").imageScale(.small).frame(width: 22, height: 22)
            }
            .buttonStyle(.plain)
            .hoverEffect(.highlight)
            .accessibilityLabel("关闭窗格 \(index + 1)")
        }
        .font(.caption.weight(.semibold))
        .foregroundStyle(focused ? Color.accentColor : Color.secondary)
        .padding(.horizontal, 10)
        .frame(height: 28)
        .frame(maxWidth: .infinity)
        .background(focused ? Color.accentColor.opacity(0.12) : DK.inset)
        .contentShape(Rectangle())
        .onTapGesture(perform: onFocus)
        .hoverEffect(.highlight)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }
}

/// 标题条按宽度取舍（纯函数，单测覆盖）。
enum PaneHeaderChrome {
    /// caption 半粗约 12pt / 汉字：6 个字。
    static let minTitleWidth: CGFloat = 76

    static func visible(width: CGFloat) -> (icon: Bool, index: Bool) {
        // 内边距 20 + 关闭 22 + 间距 ≈ 48；图标 ≈ 18；格号 ≈ 18
        let room = width - 48 - minTitleWidth
        return (icon: room >= 18, index: room >= 18 + 24)
    }
}
