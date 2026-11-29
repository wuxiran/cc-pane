import SwiftUI

/// 主区分屏：1 / 2 / 4 格，每格一个会话（终端 / 对话，各自带紧凑导航栏与「对话 / 终端」切换）。
/// 点哪格哪格聚焦（高亮描边）；按键栏只出现在聚焦的终端分屏底部，宽度与分屏一致。
/// 格按「下标 → 矩形」摆放而不是递归视图：切分屏时已在显示的会话身份不变，终端不重连。
struct WorkbenchGrid: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let onNewSession: () -> Void

    private static let spacing: CGFloat = 6

    var body: some View {
        let multi = bench.split != .one
        GeometryReader { geo in
            let frames = bench.split.frames(in: CGRect(origin: .zero, size: geo.size), spacing: Self.spacing)
            ZStack(alignment: .topLeading) {
                ForEach(Array(bench.cells.indices), id: \.self) { index in
                    let frame = frames.indices.contains(index) ? frames[index] : .zero
                    cell(index, multi: multi)
                        .frame(width: max(0, frame.width), height: max(0, frame.height))
                        .position(x: frame.midX, y: frame.midY)
                }
            }
            .frame(width: geo.size.width, height: geo.size.height)
        }
        .padding(multi ? Self.spacing : 0)
        .background(Color(uiColor: .systemGroupedBackground))
    }

    private func cell(_ index: Int, multi: Bool) -> some View {
        let tab = bench.tab(inCell: index)
        let focused = bench.focusedCell == index
        return NavigationStack {
            if let tab {
                DeckPaneContent(item: titled(tab.item), hub: hub,
                                focusRequest: bench.keyboardFocusSerial(forCell: index),
                                onFocusConsumed: { bench.consumeKeyboardFocus(serial: $0) },
                                onTouch: { focus(index) },
                                onGone: { bench.closeTab(tab.id) })
            } else {
                WorkbenchEmptyCell(hub: hub, bench: $bench, index: index, onNewSession: onNewSession)
            }
        }
        .id(tab?.id)
        .environment(\.sessionModeInToolbar, true)
        .environment(\.terminalKeyBarPlacement, .inline(visible: focused))
        .clipShape(RoundedRectangle(cornerRadius: multi ? 12 : 0, style: .continuous))
        .overlay {
            if multi {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(focused ? Color.accentColor : Color.secondary.opacity(0.2),
                                  lineWidth: focused ? 2.5 : 1)
                    .allowsHitTesting(false)
            }
        }
        // 对话 / 空格：点按获焦（终端由 TerminalHost.onTouch 报告，不和 SwiftTerm 抢手势）
        .simultaneousGesture(TapGesture().onEnded { focus(index) })
        .accessibilityElement(children: .contain)
        .accessibilityLabel("分屏 \(index + 1)\(focused ? "，当前" : "")")
    }

    /// 分屏导航栏标题与标签栏同源（调试路由只带 id 时也显示会话名）。
    private func titled(_ item: DeckItem) -> DeckItem {
        var item = item
        item.title = hub.title(for: item)
        return item
    }

    private func focus(_ index: Int) {
        guard bench.focusedCell != index else { return }
        bench.focus(cell: index)
    }
}

/// 空分屏：列出还没显示的标签（点按放进这格）+ 新建。
private struct WorkbenchEmptyCell: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let index: Int
    let onNewSession: () -> Void

    private var hidden: [WorkbenchTab] { bench.tabs.filter { bench.cell(of: $0.id) == nil } }

    var body: some View {
        ContentUnavailableView {
            Label(bench.tabs.isEmpty ? "打开一个会话" : "空白分屏", systemImage: "rectangle.dashed")
        } description: {
            Text(bench.tabs.isEmpty
                 ? "在左侧点按会话，或在项目上点「+」新建。⌘K 可搜索会话、项目和命令。"
                 : "点按下面的标签放进这一格，或在左侧点按会话。")
        } actions: {
            ForEach(hidden.prefix(4)) { tab in
                Button {
                    bench.focus(cell: index)
                    bench.show(tab.id)
                } label: {
                    Label(hub.title(for: tab.item), systemImage: hub.symbol(for: tab.item))
                }
                .buttonStyle(.bordered)
            }
            Button("新建会话", systemImage: "plus") {
                bench.focus(cell: index)
                onNewSession()
            }
            .buttonStyle(.borderedProminent)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(uiColor: .systemBackground))
        .contentShape(Rectangle())
        .navigationTitle(bench.split == .one ? "" : "分屏 \(index + 1)")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(bench.split == .one ? .hidden : .automatic, for: .navigationBar)
    }
}
