import SwiftUI

/// 主区顶部：会话标签栏（可关闭）+ 新建 + 分屏切换（1 / 2 / 4）。侧栏收起时最左侧出现侧栏按钮。
/// 高亮的标签 = 聚焦分屏里的会话；在其他分屏里显示的标签带格号。
struct WorkbenchTabBar: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let onNewSession: () -> Void
    let onNewChat: () -> Void
    /// 正在内联重命名的标签。
    @State private var renaming: UUID?
    @State private var draft = ""
    @FocusState private var fieldFocused: Bool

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
        let title = hub.title(for: tab)
        let editing = renaming == tab.id
        let label = chipLabel(tab, title: title, active: active, cell: cell, editing: editing)
        return label
            .font(.subheadline.weight(active ? .semibold : .regular))
            .padding(.leading, 10)
            .padding(.trailing, 6)
            .frame(height: 32)
            .background { ChipBackground(active: active || editing, shown: cell != nil) }
            .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
            .onTapGesture { if !editing { bench.show(tab.id) } }
            // 桌面：双击标签名重命名（单击照常立即切换，不等双击判定）
            .simultaneousGesture(TapGesture(count: 2).onEnded { if !editing { startRename(tab) } })
            .hoverEffect(.highlight)
            .accessibilityElement(children: .contain)
            .accessibilityLabel("标签 \(index + 1)：\(title)\(active ? "，当前" : "")")
            .accessibilityAddTraits(active ? [.isButton, .isSelected] : .isButton)
            .accessibilityAction(named: "重命名") { startRename(tab) }
            .contextMenu { if !editing { menu(tab) } }
    }

    private func chipLabel(_ tab: WorkbenchTab, title: String, active: Bool, cell: Int?, editing: Bool) -> some View {
        HStack(spacing: 6) {
            Image(systemName: hub.symbol(for: tab.item))
                .imageScale(.small)
                .foregroundStyle(active ? Color.accentColor : .secondary)
            if editing {
                renameField(tab, placeholder: hub.title(for: tab.item))
            } else {
                Text(title).lineLimit(1).frame(maxWidth: 180, alignment: .leading)
            }
            WorkbenchPhaseDot(phase: hub.phase(for: tab.item))
            if let cell {
                Text("\(cell + 1)")
                    .font(.caption2.weight(.bold)).monospacedDigit()
                    .foregroundStyle(active ? Color.accentColor : .secondary)
                    .frame(width: 16, height: 16)
                    .background(.quaternary, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                    .accessibilityLabel("分屏 \(cell + 1)")
            }
            if active && !editing {
                Menu { menu(tab) } label: {
                    Image(systemName: "ellipsis").font(.caption.weight(.bold)).frame(width: 18, height: 18)
                }
                .menuStyle(.button)
                .buttonStyle(.borderless)
                .foregroundStyle(.secondary)
                .accessibilityLabel("\(title) 的更多操作")
            }
            Button { withAnimation(.snappy) { bench.closeTab(tab.id) } } label: {
                Image(systemName: "xmark").font(.caption2.weight(.bold)).frame(width: 18, height: 18)
            }
            .buttonStyle(.borderless)
            .foregroundStyle(.secondary)
            .accessibilityLabel("关闭 \(title)")
        }
    }

    private func menu(_ tab: WorkbenchTab) -> some View {
        WorkbenchTabMenu(hub: hub, bench: $bench, tab: tab, onRename: { startRename(tab) })
    }

    // MARK: - 重命名（桌面 InlineRename：回车确认、Esc 取消、失焦确认；清空 = 恢复会话标题）

    private func renameField(_ tab: WorkbenchTab, placeholder: String) -> some View {
        TextField(placeholder, text: $draft)
            .textFieldStyle(.plain)
            .autocorrectionDisabled()
            .textInputAutocapitalization(.never)
            .submitLabel(.done)
            .focused($fieldFocused)
            .frame(width: 160)
            .onSubmit { commitRename(tab.id) }
            .onKeyPress(.escape) {
                cancelRename()
                return .handled
            }
            .onChange(of: fieldFocused) { _, focused in if !focused { commitRename(tab.id) } }
            .accessibilityLabel("重命名标签")
    }

    private func startRename(_ tab: WorkbenchTab) {
        draft = hub.title(for: tab)
        renaming = tab.id
        // 菜单收起后再拿焦点，否则键盘被菜单的消失动画顶掉
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) { fieldFocused = true }
    }

    private func commitRename(_ id: UUID) {
        guard renaming == id else { return }
        if let tab = bench.tabs.first(where: { $0.id == id }) {
            // 改回原样（含会话标题）不落自定义标题，后续仍跟随会话改名
            if draft.trimmingCharacters(in: .whitespacesAndNewlines) == hub.title(for: tab.item) {
                bench.rename(id, to: "")
            } else if draft != hub.title(for: tab) {
                bench.rename(id, to: draft)
            }
        }
        renaming = nil
        fieldFocused = false
    }

    private func cancelRename() {
        renaming = nil
        fieldFocused = false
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
