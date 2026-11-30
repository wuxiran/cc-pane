import SwiftUI

/// 工作台顶部的布局条（桌面 `web/components/layoutbar/LayoutTopBar.tsx` 的 iPad 版）。
///
/// 位置同桌面：会话标签栏（桌面 pane 的 TabBar = iPad `WorkbenchTabBar`）上方一层，水平列出电脑上的全部布局。
/// 从左到右：布局卡片（横向滚动；同一工作空间 ≥2 个布局按组排，组头可折叠）│ 全部布局 · 视图 · 分屏预设。
/// - 卡片：舒适档两行（名称 + 状态桁 / 工作空间绑定 + 类型计数桁），紧凑档单行（名称 + 总数 + 状态桁）；
///   状态桁是形状 + 颜色 + 数字三重编码（docs/75），零值不显示。
/// - 高亮 = iPad 眼前这屏就是该布局（`LayoutBar.isShowing`）；电脑上当前打开的布局另标一个电脑小图标。
/// - 点卡片 = 按该布局在 iPad 分屏打开（镜像，不会切换电脑上的当前布局）；没有活会话的布局只展示不能打开。
/// - 收起（视图菜单 / ⌘⌥L）= 桌面的「移到左下角」：布局条消失，活动栏底部出现「布局」图标与弹出面板。
/// 桌面的新建 / 重命名 / 拖拽排序 / 删除 / 绑定工作空间 / 固定都是写电脑上的布局，web 端没有对应接口，这里不做。
struct LayoutTopBarHost: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    @AppStorage(LayoutBarPrefs.modeKey) private var mode = LayoutBarMode.topbar.rawValue

    private var link: ComputerLink? {
        hub.links.first { $0.id == bench.computerId } ?? hub.links.first
    }

    private var visible: Bool { mode != LayoutBarMode.corner.rawValue }

    var body: some View {
        let items = link.map { LayoutBar.items($0.mirror?.state ?? MirrorState(), computerId: $0.id) } ?? []
        VStack(spacing: 0) {
            if visible {
                LayoutTopBar(items: items, connected: link?.mirror?.loaded == true,
                             workspaces: link?.workspaces?.workspaces ?? [], bench: $bench,
                             onSelect: open, onCollapse: { setVisible(false) })
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .focusedSceneValue(\.layoutBarCommands, LayoutBarCommandSink(
            titles: items.prefix(LayoutBarPrefs.shortcutCount).map { $0.canOpen ? $0.title : nil },
            barVisible: visible,
            select: { number in if let item = LayoutBar.shortcutTarget(items, number: number) { open(item) } },
            toggleBar: { setVisible(!visible) }))
    }

    private func open(_ item: LayoutBarItem) {
        guard item.canOpen else { return }
        withAnimation(.snappy(duration: 0.2)) { bench.mirror(item.deckItems) }
    }

    private func setVisible(_ next: Bool) {
        withAnimation(.snappy(duration: 0.25)) {
            mode = (next ? LayoutBarMode.topbar : .corner).rawValue
        }
    }
}

struct LayoutTopBar: View {
    let items: [LayoutBarItem]
    /// 镜像拉到过数据（区分「还在加载」与「电脑上没有布局」）。
    let connected: Bool
    let workspaces: [Workspace]
    @Binding var bench: WorkbenchState
    let onSelect: (LayoutBarItem) -> Void
    let onCollapse: () -> Void
    @AppStorage(LayoutBarPrefs.densityKey) private var densityRaw = LayoutBarDensity.comfortable.rawValue
    @AppStorage(LayoutBarPrefs.collapsedGroupsKey) private var collapsedRaw = ""

    private var density: LayoutBarDensity { LayoutBarDensity(rawValue: densityRaw) ?? .comfortable }
    private var collapsed: Set<String> { LayoutBarPrefs.decodeGroups(collapsedRaw) }

    var body: some View {
        let showing = LayoutBar.showingId(items, in: bench)
        HStack(spacing: 6) {
            strip(LayoutBar.entries(items, collapsed: collapsed, showingId: showing), showing: showing)
            Rectangle().fill(Color(uiColor: .separator)).frame(width: 1, height: 18)
            allMenu(showing: showing)
            viewMenu
            presetMenu
        }
        .padding(.horizontal, 12)
        .frame(height: density == .comfortable ? 60 : 42)
        .background(.bar, ignoresSafeAreaEdges: .top)
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("layout-top-bar")
    }

    // MARK: - 卡片区

    private func strip(_ entries: [LayoutBarEntry], showing: String?) -> some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    ForEach(entries) { entry in
                        switch entry {
                        case .group(let group):
                            LayoutGroupChip(group: group, color: groupColor(group.key), density: density,
                                            showingId: showing, onToggle: { setCollapsed(group.key, $0) },
                                            onSelect: onSelect)
                        case .layout(let item, let groupKey):
                            LayoutCard(item: item, selected: item.id == showing, density: density,
                                       groupColor: groupKey.map(groupColor),
                                       onSelect: { onSelect(item) },
                                       onCollapseGroup: groupKey.map { key in { setCollapsed(key, true) } },
                                       onToggleDensity: toggleDensity)
                                .id(entry.id)
                        }
                    }
                    if items.isEmpty {
                        Text(connected ? "电脑上还没有布局" : "正在读取电脑上的布局…")
                            .font(.subheadline).foregroundStyle(.secondary).padding(.horizontal, 8)
                    }
                }
                .padding(.vertical, 4)
            }
            .onChange(of: showing, initial: true) { _, id in
                guard let id else { return }
                withAnimation(.snappy) { proxy.scrollTo("layout:" + id) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // MARK: - 右端工具组

    /// 全部布局（桌面 LayoutAllMenu）：按工作空间分段，正在显示的打勾。
    private func allMenu(showing: String?) -> some View {
        Menu {
            ForEach(Array(LayoutBar.sections(items).enumerated()), id: \.offset) { _, section in
                Section(section.key ?? "未绑定工作空间") {
                    ForEach(section.members) { item in
                        Button { onSelect(item) } label: {
                            if item.id == showing {
                                Label(item.title, systemImage: "checkmark")
                            } else {
                                Text(item.canOpen ? item.title : item.title + "（无会话）")
                            }
                        }
                        .disabled(!item.canOpen)
                    }
                }
            }
        } label: {
            toolIcon("square.stack")
        }
        .accessibilityLabel("全部布局，共 \(items.count) 个")
        .hoverEffect(.highlight)
    }

    /// 视图（桌面 LayoutViewMenu）：收起到活动栏、切换密度。桌面的画布开关 iPad 没有。
    private var viewMenu: some View {
        Menu {
            Button("收起布局条（移到活动栏）", systemImage: "arrow.down.left") { onCollapse() }
            Button(density == .comfortable ? "紧凑显示" : "舒适显示",
                   systemImage: density == .comfortable ? "rectangle.compress.vertical" : "rectangle.expand.vertical") {
                toggleDensity()
            }
        } label: {
            toolIcon("slider.horizontal.3")
        }
        .accessibilityLabel("布局视图")
        .accessibilityIdentifier("layout-view-menu")
        .hoverEffect(.highlight)
    }

    /// 分屏预设（桌面 LayoutPresetPicker）：iPad 工作台只有 1 / 2 / 4 格。
    private var presetMenu: some View {
        Menu {
            ForEach(SplitLayout.allCases) { layout in
                Button { withAnimation(.snappy(duration: 0.25)) { bench.setSplit(layout) } } label: {
                    Label(layout.title, systemImage: bench.split == layout ? "checkmark" : layout.symbol)
                }
            }
        } label: {
            toolIcon(bench.split.symbol)
        }
        .accessibilityLabel("分屏预设：\(bench.split.title)")
        .hoverEffect(.highlight)
    }

    private func toolIcon(_ symbol: String) -> some View {
        Image(systemName: symbol)
            .font(.system(size: 15))
            .foregroundStyle(.secondary)
            .frame(width: 32, height: 32)
            .contentShape(Rectangle())
    }

    // MARK: - 偏好

    private func setCollapsed(_ key: String, _ value: Bool) {
        var next = collapsed
        if value { next.insert(key) } else { next.remove(key) }
        withAnimation(.snappy(duration: 0.2)) { collapsedRaw = LayoutBarPrefs.encodeGroups(next) }
    }

    private func toggleDensity() {
        withAnimation(.snappy(duration: 0.2)) {
            densityRaw = (density == .comfortable ? LayoutBarDensity.compact : .comfortable).rawValue
        }
    }

    /// 组色 = 工作空间设置的颜色，没设按名字稳定取色（桌面 useWorkspaceAppearance）。
    private func groupColor(_ key: String) -> Color {
        if let color = workspaces.first(where: { $0.name == key })?.color { return SidebarStyle.workspaceColor(color) }
        return SidebarStyle.color(ProjectAvatar.tint(key))
    }
}

// MARK: - 布局卡片（桌面 SortableLayoutTab）

private struct LayoutCard: View {
    let item: LayoutBarItem
    let selected: Bool
    let density: LayoutBarDensity
    let groupColor: Color?
    let onSelect: () -> Void
    let onCollapseGroup: (() -> Void)?
    let onToggleDensity: () -> Void

    var body: some View {
        Button(action: onSelect) {
            Group {
                if density == .comfortable { comfortable } else { compact }
            }
            .padding(.horizontal, 10)
            // 选中态是中性浮起面（桌面：accent 蓝只表示「运行中」）
            .background(selected ? Color.primary.opacity(0.11) : .clear,
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .strokeBorder(selected ? Color(uiColor: .separator) : .clear, lineWidth: 1)
            }
            .overlay(alignment: .bottom) {
                if let groupColor {
                    Capsule().fill(groupColor).frame(height: 2).padding(.horizontal, 8).offset(y: 3)
                }
            }
            .opacity(item.canOpen ? 1 : 0.6)
            .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain)
        .hoverEffect(.highlight)
        .contextMenu { menu }
        .accessibilityLabel(accessibilityText)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("layout-card." + item.id)
    }

    /// 两行：①名称 + 状态桁 ②工作空间绑定 + 类型计数桁。
    private var comfortable: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                name
                Spacer(minLength: 8)
                statusOrIdle
            }
            HStack(spacing: 6) {
                bindingLabel
                Spacer(minLength: 8)
                LayoutTypeCountCells(counts: item.info.typeCounts)
            }
        }
        .frame(minWidth: 160, maxWidth: 250, minHeight: 48, maxHeight: 48)
    }

    private var compact: some View {
        HStack(spacing: 6) {
            name.frame(maxWidth: 150, alignment: .leading)
            if item.info.typeCounts.total > 0 {
                Text("\(item.info.typeCounts.total)")
                    .font(.caption).monospacedDigit().foregroundStyle(selected ? .primary : .tertiary)
            }
            if let status = item.status { LayoutStatusCells(summary: status) }
        }
        .frame(height: 32)
    }

    private var name: some View {
        HStack(spacing: 4) {
            Text(item.title)
                .font(.subheadline.weight(selected ? .semibold : .medium))
                .foregroundStyle(selected ? .primary : .secondary)
                .lineLimit(1)
            if item.info.isCurrent {
                Image(systemName: "desktopcomputer")
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
            }
        }
    }

    @ViewBuilder private var statusOrIdle: some View {
        if let status = item.status {
            LayoutStatusCells(summary: status)
        } else {
            Text("无会话").font(.caption).foregroundStyle(.tertiary)
        }
    }

    /// 手动绑定亮；按终端推导的暗 + 问号（桌面 LayoutBindingLabel）。
    @ViewBuilder private var bindingLabel: some View {
        if let binding = item.info.workspace {
            Text(binding.name + (binding.manual ? "" : "?"))
                .font(.caption)
                .foregroundStyle(binding.manual ? .secondary : .tertiary)
                .lineLimit(1)
        }
    }

    @ViewBuilder private var menu: some View {
        if item.canOpen {
            Button("按此布局分屏", systemImage: "rectangle.split.2x2", action: onSelect)
        }
        if let onCollapseGroup, let key = item.groupKey {
            Button("折叠分组「\(key)」", systemImage: "arrow.right.and.line.vertical.and.arrow.left",
                   action: onCollapseGroup)
        }
        Button(density == .comfortable ? "紧凑显示" : "舒适显示",
               systemImage: density == .comfortable ? "rectangle.compress.vertical" : "rectangle.expand.vertical",
               action: onToggleDensity)
    }

    private var accessibilityText: String {
        var parts = ["布局 \(item.title)"]
        if selected { parts.append("正在显示") }
        if item.info.isCurrent { parts.append("电脑当前布局") }
        if let binding = item.info.workspace { parts.append("工作空间 \(binding.name)") }
        if !item.canOpen { parts.append("无会话") }
        return parts.joined(separator: "，")
    }
}

/// 类型计数桁（桌面 LayoutTypeCounts）：终端 / 网页 / 文件 / 工具，零值不显示。
private struct LayoutTypeCountCells: View {
    let counts: LayoutTypeCounts

    var body: some View {
        HStack(spacing: 6) {
            ForEach(LayoutTypeCounts.Group.allCases, id: \.self) { group in
                let count = counts.count(group)
                if count > 0 {
                    HStack(spacing: 2) {
                        Image(systemName: symbol(group)).font(.system(size: 9))
                        Text("\(count)").font(.caption2).monospacedDigit()
                    }
                    .foregroundStyle(.tertiary)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("\(label(group)) \(count)")
                }
            }
        }
        .fixedSize()
    }

    private func symbol(_ group: LayoutTypeCounts.Group) -> String {
        switch group {
        case .terminal: "terminal"
        case .browser: "globe"
        case .files: "doc.text"
        case .tools: "gearshape"
        }
    }

    private func label(_ group: LayoutTypeCounts.Group) -> String {
        switch group {
        case .terminal: "终端"
        case .browser: "网页"
        case .files: "文件"
        case .tools: "工具"
        }
    }
}

// MARK: - 工作空间分组头（桌面 LayoutGroupChip）

private struct LayoutGroupChip: View {
    let group: LayoutBarGroup
    let color: Color
    let density: LayoutBarDensity
    let showingId: String?
    let onToggle: (Bool) -> Void
    let onSelect: (LayoutBarItem) -> Void

    var body: some View {
        if group.collapsed { collapsedDeck } else { expandedChip }
    }

    /// 展开态：一枚带工作空间颜色的小标签，点一下把整组收起。
    private var expandedChip: some View {
        Button { onToggle(true) } label: {
            Text(group.key)
                .font(.caption.weight(.semibold))
                .lineLimit(1)
                .foregroundStyle(color)
                .padding(.horizontal, 9)
                .frame(maxWidth: 130, minHeight: 24)
                .background(color.opacity(0.14), in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .hoverEffect(.highlight)
        .contextMenu {
            Button("折叠分组「\(group.key)」", systemImage: "arrow.right.and.line.vertical.and.arrow.left") { onToggle(true) }
        }
        .accessibilityLabel("折叠分组 \(group.key)")
        .accessibilityIdentifier("layout-group." + group.key)
    }

    /// 折叠态：一叠错开的卡片（组名 + 数量 + 组内最紧急状态），点开列出组内布局。
    private var collapsedDeck: some View {
        Menu {
            Section(group.key) {
                ForEach(group.members) { item in
                    Button { onSelect(item) } label: {
                        if item.id == showingId {
                            Label(item.title, systemImage: "checkmark")
                        } else {
                            Text(item.canOpen ? item.title : item.title + "（无会话）")
                        }
                    }
                    .disabled(!item.canOpen)
                }
            }
            Button("展开分组", systemImage: "arrow.left.and.line.vertical.and.arrow.right") { onToggle(false) }
        } label: {
            HStack(spacing: 6) {
                Text(group.key).font(.caption.weight(.semibold)).foregroundStyle(color).lineLimit(1)
                Text("\(group.members.count)").font(.caption2).monospacedDigit().foregroundStyle(.secondary)
                if let urgent = group.urgent {
                    SidebarStatusGlyph(status: urgent.status, label: "\(urgent.count)")
                }
            }
            .padding(.horizontal, 10)
            .frame(height: density == .comfortable ? 42 : 28)
            .background { deck }
            .padding(.top, 5)
            .padding(.trailing, 5)
            .contentShape(Rectangle())
        }
        .hoverEffect(.highlight)
        .accessibilityLabel("分组 \(group.key)，已折叠，\(group.members.count) 个布局")
        .accessibilityIdentifier("layout-group." + group.key)
    }

    private var deck: some View {
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        return ZStack {
            ForEach([(5.0, 0.55), (2.5, 0.8), (0.0, 1.0)], id: \.0) { offset, opacity in
                shape.fill(Color(uiColor: .secondarySystemBackground))
                    .overlay(shape.strokeBorder(color.opacity(0.4), lineWidth: 1))
                    .offset(x: offset, y: -offset)
                    .opacity(opacity)
            }
        }
    }
}
