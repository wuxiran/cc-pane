import SwiftUI

/// 主区顶部：会话标签栏（可关闭）+ 新建 + 分屏切换（1 / 2 / 4）。侧栏收起时最左侧出现侧栏按钮。
/// 高亮的标签 = 聚焦分屏里的会话；在其他分屏里显示的标签带格号。
struct WorkbenchTabBar: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let onNewSession: () -> Void
    let onNewChat: () -> Void
    @Environment(\.supportsMultipleWindows) private var supportsMultipleWindows
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        HStack(spacing: 6) {
            if !bench.sidebarVisible {
                Button { withAnimation(.snappy) { bench.sidebarVisible = true } } label: {
                    Image(systemName: "sidebar.left").frame(width: 34, height: 34)
                }
                .accessibilityLabel("显示侧栏（⌘\\）")
                .hoverEffect(.highlight)
            }
            tabs
            newMenu
            splitPicker
        }
        .font(.body.weight(.medium))
        // 左右 12：首个标签与下方终端文字（TerminalPadding 左 12）对齐
        .padding(.horizontal, 12)
        .frame(height: 46)
        .background(.bar, ignoresSafeAreaEdges: .top)
        .overlay(alignment: .bottom) { Divider() }
    }

    // MARK: - 标签

    private var tabs: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    ForEach(Array(bench.tabs.enumerated()), id: \.element.id) { index, tab in
                        chip(tab, index: index).id(tab.id)
                    }
                    if bench.tabs.isEmpty {
                        Text("没有打开的会话 · 从左侧选择或 ⌘T 新建")
                            .font(.subheadline).foregroundStyle(.secondary)
                            .padding(.horizontal, 8)
                    }
                }
                .padding(.vertical, 6)
            }
            .onChange(of: bench.activeTab?.id) { _, id in
                guard let id else { return }
                withAnimation(.snappy) { proxy.scrollTo(id) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func chip(_ tab: WorkbenchTab, index: Int) -> some View {
        let active = bench.activeTab?.id == tab.id
        let cell = bench.split == .one ? nil : bench.cell(of: tab.id)
        let title = hub.title(for: tab.item)
        let label = chipLabel(tab, title: title, active: active, cell: cell)
        return label
            .font(.subheadline.weight(active ? .semibold : .regular))
            .padding(.leading, 10)
            .padding(.trailing, 6)
            .frame(height: 32)
            .background { ChipBackground(active: active, shown: cell != nil) }
            .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
            .onTapGesture { bench.show(tab.id) }
            .hoverEffect(.highlight)
            .accessibilityElement(children: .contain)
            .accessibilityLabel("标签 \(index + 1)：\(title)\(active ? "，当前" : "")")
            .accessibilityAddTraits(active ? [.isButton, .isSelected] : .isButton)
            .contextMenu { chipMenu(tab) }
    }

    private func chipLabel(_ tab: WorkbenchTab, title: String, active: Bool, cell: Int?) -> some View {
        HStack(spacing: 6) {
            Image(systemName: hub.symbol(for: tab.item))
                .imageScale(.small)
                .foregroundStyle(active ? Color.accentColor : .secondary)
            Text(title).lineLimit(1).frame(maxWidth: 180, alignment: .leading)
            WorkbenchPhaseDot(phase: hub.phase(for: tab.item))
            if let cell {
                Text("\(cell + 1)")
                    .font(.caption2.weight(.bold)).monospacedDigit()
                    .foregroundStyle(active ? Color.accentColor : .secondary)
                    .frame(width: 16, height: 16)
                    .background(.quaternary, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                    .accessibilityLabel("分屏 \(cell + 1)")
            }
            Button { withAnimation(.snappy) { bench.closeTab(tab.id) } } label: {
                Image(systemName: "xmark").font(.caption2.weight(.bold)).frame(width: 18, height: 18)
            }
            .buttonStyle(.borderless)
            .foregroundStyle(.secondary)
            .accessibilityLabel("关闭 \(title)")
        }
    }

    @ViewBuilder private func chipMenu(_ tab: WorkbenchTab) -> some View {
        Button("在旁边的分屏打开", systemImage: "rectangle.split.2x1") { bench.showBeside(tab.id) }
        if supportsMultipleWindows {
            Button("在新窗口打开", systemImage: "macwindow.badge.plus") {
                openWindow(id: CCPanesWindow.session, value: tab.item)
                bench.closeTab(tab.id)
            }
        }
        Divider()
        Button("关闭标签", systemImage: "xmark", role: .destructive) { bench.closeTab(tab.id) }
    }

    // MARK: - 新建 / 分屏

    private var newMenu: some View {
        Menu {
            Button("新建会话…", systemImage: "terminal", action: onNewSession)
            Button("新建 Agent 对话", systemImage: "bubble.left.and.text.bubble.right", action: onNewChat)
        } label: {
            Image(systemName: "plus").frame(width: 34, height: 34)
        } primaryAction: {
            onNewSession()
        }
        .accessibilityLabel("新建会话（⌘T）")
        .hoverEffect(.highlight)
    }

    private var splitPicker: some View {
        Picker("分屏", selection: Binding(get: { bench.split }, set: { next in
            withAnimation(.snappy(duration: 0.25)) { bench.setSplit(next) }
        })) {
            ForEach(SplitLayout.allCases) { layout in
                Image(systemName: layout.symbol).tag(layout).accessibilityLabel(layout.title)
            }
        }
        .pickerStyle(.segmented)
        .frame(width: 132)
    }
}

/// 标签底：当前 = 浮起的白 / 深灰块；在其他分屏显示中 = 浅填充；其余透明。
private struct ChipBackground: View {
    let active: Bool
    let shown: Bool

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 9, style: .continuous)
        if active {
            shape.fill(Color(uiColor: .tertiarySystemBackground)).shadow(color: .black.opacity(0.12), radius: 2, y: 1)
        } else if shown {
            shape.fill(.quaternary)
        }
    }
}
