import SwiftUI

/// 活动栏（桌面 ActivityBar.tsx 的 iPad 版）。顺序同桌面，只保留 iPad 有对应能力的入口：
/// 顶：收起侧栏（桌面在标题栏）；中：工作空间 / 联系人 / 设备（切换侧栏面板视图）；底：布局 / 定时任务 / 设置。
/// 选中态：左缘 accent 竖条 + 图标底色；徽章在右上角。
struct IPadActivityBar: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let link: ComputerLink?
    @Environment(HomeRouter.self) private var router
    @State private var showLayouts = false
    @AppStorage(LayoutBarPrefs.modeKey) private var layoutBarMode = LayoutBarMode.topbar.rawValue
    /// 定时任务（桌面 CalendarClock → AutomationsDialog）：大尺寸 sheet，左列表右详情。
    @State private var showAutomations = UserDefaults.standard.bool(forKey: "openAutomations")

    var body: some View {
        VStack(spacing: 6) {
            ActivityIcon(symbol: "sidebar.left", label: "隐藏侧栏（⌘\\）", active: false) {
                withAnimation(.snappy(duration: 0.25)) { bench.sidebarVisible = false }
            }
            Rectangle().fill(Color(uiColor: .separator)).frame(width: 24, height: 1).padding(.vertical, 4)
            viewIcon(.explorer, symbol: "folder", label: "工作空间")
            viewIcon(.contacts, symbol: "person.crop.square", label: "联系人")
            viewIcon(.devices, symbol: "macbook.and.iphone", label: deviceLabel, dot: dotColor)
            Spacer(minLength: 8)
            // 同桌面：布局条在顶部时活动栏不再放布局入口；收起布局条后才出现
            if layoutBarMode == LayoutBarMode.corner.rawValue { layouts }
            ActivityIcon(symbol: "calendar.badge.clock", label: "定时任务", active: showAutomations) { showAutomations = true }
            ActivityIcon(symbol: "gearshape", label: "设置", active: false) { router.sheet = .settings }
        }
        .padding(.top, 8)
        .padding(.bottom, 12)
        .frame(width: SidebarStyle.activityWidth)
        .frame(maxHeight: .infinity)
        .sheet(isPresented: $showAutomations) {
            AutomationsWorkspaceView(link: link, computerName: link.map { hub.name($0.id) } ?? "未连接")
                .presentationSizing(.page)
        }
    }

    // MARK: - 侧栏视图（工作空间 / 联系人 / 设备：切换侧栏面板，点当前视图 = 收起）

    private func viewIcon(_ view: SidebarView, symbol: String, label: String, dot: Color? = nil) -> some View {
        let active = bench.sidebarPanelOpen && bench.sidebarView == view
        return ActivityIcon(symbol: symbol, label: label, active: active, dot: dot) {
            withAnimation(.snappy(duration: 0.22)) { bench.toggleSidebarView(view) }
        }
    }

    private var deviceLabel: String {
        "设备：\(link.map { hub.name($0.id) } ?? "无")，\(link?.status.label ?? "未连接")"
    }

    private var dotColor: Color {
        switch link?.status {
        case .online: link?.hostDown == true || link?.linkFailing == true ? .orange : .green
        case .connecting, .offline, nil: .gray
        default: .orange
        }
    }

    // MARK: - 布局（桌面活动栏底部的 Layers：徽章 = 布局数，点开布局切换面板；仅布局条收起时）

    private var layoutGroups: [MirrorGroup] {
        (link?.mirror?.state.groups ?? []).filter { $0.kind == .layout }
    }

    private var layouts: some View {
        Button { showLayouts = true } label: {
            ActivityGlyph(symbol: "square.3.layers.3d", active: showLayouts, emphasized: true,
                          badge: layoutGroups.count > 99 ? "99+" : "\(layoutGroups.count)")
        }
        .buttonStyle(.plain)
        .accessibilityLabel("布局，共 \(layoutGroups.count) 个")
        .hoverEffect(.highlight)
        .popover(isPresented: $showLayouts, arrowEdge: .leading) {
            IPadLayoutPanel(groups: layoutGroups, onMoveToTop: {
                showLayouts = false
                withAnimation(.snappy(duration: 0.25)) { layoutBarMode = LayoutBarMode.topbar.rawValue }
            }) { group in
                showLayouts = false
                guard let link else { return }
                withAnimation(.snappy) { bench.mirror(PaletteRow.mirrorItems(group, computerId: link.id)) }
            }
        }
    }
}

/// 活动栏按钮：36×36 圆角 8，选中时左缘 3×20 accent 竖条。
private struct ActivityIcon: View {
    let symbol: String
    let label: String
    let active: Bool
    var dot: Color?
    let action: () -> Void

    var body: some View {
        Button(action: action) { ActivityGlyph(symbol: symbol, active: active, dot: dot) }
            .buttonStyle(.plain)
            .accessibilityLabel(label)
            .accessibilityIdentifier("activity." + symbol)
            .accessibilityAddTraits(active ? .isSelected : [])
            .hoverEffect(.highlight)
    }
}

struct ActivityGlyph: View {
    let symbol: String
    let active: Bool
    var emphasized = false
    /// 右上角数字徽章（accent 底白字）。
    var badge: String?
    /// 右下角状态点（设备在线状态）。
    var dot: Color?

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 18, weight: .regular))
            .foregroundStyle(active || emphasized ? Color.accentColor : .secondary)
            .frame(width: 36, height: 36)
            .background(active ? Color.accentColor.opacity(0.14) : .clear,
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(alignment: .topTrailing) {
                if let badge {
                    Text(badge)
                        .font(.system(size: 9, weight: .bold)).monospacedDigit()
                        .foregroundStyle(.white)
                        .padding(.horizontal, 3)
                        .frame(minWidth: 15, minHeight: 15)
                        .background(Color.accentColor, in: Capsule())
                        .offset(x: 3, y: -3)
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if let dot {
                    Circle().fill(dot).frame(width: 8, height: 8)
                        .overlay(Circle().strokeBorder(Color(uiColor: .secondarySystemBackground), lineWidth: 1.5))
                        .offset(x: 1, y: 1)
                }
            }
            .frame(width: SidebarStyle.activityWidth)
            .overlay(alignment: .leading) {
                if active {
                    UnevenRoundedRectangle(topLeadingRadius: 0, bottomLeadingRadius: 0, bottomTrailingRadius: 2,
                                           topTrailingRadius: 2)
                        .fill(Color.accentColor).frame(width: 3, height: 20)
                }
            }
            .contentShape(Rectangle())
    }
}
