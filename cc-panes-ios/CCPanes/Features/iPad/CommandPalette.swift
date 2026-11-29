import SwiftUI

/// ⌘K 命令面板：搜索会话 / 项目 / 对话 / Bot（统一搜索）+ 已打开的标签 + 命令。
/// ⌘T 打开「新建」模式：选项目新建终端会话，或新建 Agent 对话。↑↓ 选择、回车执行、Esc 关闭。
struct CommandPalette: View {
    enum Mode: Equatable { case all, newSession }

    let hub: ConnectionHub
    let bench: WorkbenchState
    let mode: Mode
    let onAction: (PaletteAction) -> Void
    let onDismiss: () -> Void
    @State private var query = UserDefaults.standard.string(forKey: "ipadPaletteQuery") ?? ""
    @State private var selected = 0
    @FocusState private var fieldFocused: Bool

    var body: some View {
        let rows = PaletteRow.build(query: query, mode: mode, hub: hub, bench: bench)
        ZStack(alignment: .top) {
            Color.black.opacity(0.25)
                .ignoresSafeArea()
                .onTapGesture(perform: onDismiss)
                .accessibilityHidden(true)
            VStack(spacing: 0) {
                field(rows)
                Divider()
                list(rows)
            }
            .frame(maxWidth: 620)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(.separator, lineWidth: 0.5))
            .shadow(color: .black.opacity(0.25), radius: 24, y: 10)
            .padding(.horizontal, 24)
            .padding(.top, 70)
            .accessibilityElement(children: .contain)
            .accessibilityLabel("命令面板")
        }
        .onAppear { fieldFocused = true }
        .onChange(of: query) { _, _ in selected = 0 }
    }

    private func field(_ rows: [PaletteRow]) -> some View {
        HStack(spacing: 10) {
            Image(systemName: mode == .newSession ? "plus.square.on.square" : "magnifyingglass")
                .foregroundStyle(.secondary)
            TextField(mode == .newSession ? "选择项目新建会话…" : "搜索会话、项目、命令…", text: $query)
                .textFieldStyle(.plain)
                .font(.title3)
                .focused($fieldFocused)
                .accessibilityIdentifier(mode == .newSession ? "palette-new-field" : "palette-field")
                .submitLabel(.go)
                .onSubmit { activate(rows) }
                .onKeyPress(.downArrow) {
                    selected = min(selected + 1, max(0, rows.count - 1))
                    return .handled
                }
                .onKeyPress(.upArrow) {
                    selected = max(0, selected - 1)
                    return .handled
                }
                .onKeyPress(.escape) {
                    onDismiss()
                    return .handled
                }
            Button("关闭", systemImage: "xmark.circle.fill", action: onDismiss)
                .labelStyle(.iconOnly)
                .foregroundStyle(.secondary)
                .buttonStyle(.borderless)
        }
        .padding(.horizontal, 16)
        .frame(height: 56)
    }

    private func list(_ rows: [PaletteRow]) -> some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                        VStack(alignment: .leading, spacing: 2) {
                            if row.startsSection, let section = row.section {
                                Text(section)
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(Color(uiColor: .secondaryLabel))
                                    .padding(.horizontal, 12)
                                    .padding(.top, index == 0 ? 4 : 12)
                                    .accessibilityAddTraits(.isHeader)
                            }
                            Button { onAction(row.action) } label: {
                                PaletteRowView(row: row, highlighted: index == selected)
                            }
                            .buttonStyle(.plain)
                            .onHover { if $0 { selected = index } }
                        }
                        .id(row.id)
                    }
                    if rows.isEmpty {
                        Text(query.isEmpty ? "没有可显示的内容" : "没有匹配「\(query)」的结果")
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 28)
                    }
                }
                .padding(8)
            }
            .frame(maxHeight: 460)
            .fixedSize(horizontal: false, vertical: true)
            .onChange(of: selected) { _, index in
                guard rows.indices.contains(index) else { return }
                proxy.scrollTo(rows[index].id)
            }
        }
    }

    private func activate(_ rows: [PaletteRow]) {
        guard rows.indices.contains(selected) else { return }
        onAction(rows[selected].action)
    }
}

/// 命令面板里一行的去处。
enum PaletteAction {
    case command(WorkbenchCommand)
    case showTab(UUID)
    case destination(HomeDestination)
    case launch(LaunchTarget)
    case mirror([DeckItem])
    case panel(IPadPanel)
    case newChat
    case settings
}

struct PaletteRow: Identifiable {
    var id: String
    var title: String
    var subtitle: String?
    var symbol: String
    var shortcut: String?
    var section: String?
    var startsSection = false
    var hit: UnifiedSearch.Hit?
    var action: PaletteAction

    @MainActor
    static func build(query: String, mode: CommandPalette.Mode, hub: ConnectionHub, bench: WorkbenchState) -> [PaletteRow] {
        let q = query.trimmingCharacters(in: .whitespaces)
        func matches(_ text: String) -> Bool { q.isEmpty || text.localizedStandardContains(q) }
        var groups: [(String, [PaletteRow])] = []
        switch mode {
        case .newSession:
            groups.append(("新建", [
                PaletteRow(id: "new-chat", title: "新建 Agent 对话", subtitle: "Claude / Codex / Gemini … 结构化对话",
                           symbol: "bubble.left.and.text.bubble.right", action: .newChat),
            ].filter { matches($0.title) }))
            // 与桌面一致：默认在工作空间上启动，项目作为可选落点
            groups.append(("在工作空间中新建会话", workspaces(hub).filter { matches($0.title) || matches($0.subtitle ?? "") }))
            groups.append(("在项目中新建会话", projects(hub).filter { matches($0.title) || matches($0.subtitle ?? "") }))
        case .all:
            groups.append(("已打开的标签", bench.tabs.enumerated().compactMap { index, tab in
                let title = hub.title(for: tab.item)
                guard matches(title) else { return nil }
                return PaletteRow(id: "tab:" + tab.id.uuidString, title: title, subtitle: nil,
                                  symbol: hub.symbol(for: tab.item), shortcut: index < 9 ? "⌘\(index + 1)" : nil,
                                  action: .showTab(tab.id))
            }))
            let corpus = SearchCorpus.build(hub)
            let sections = q.isEmpty ? UnifiedSearch.suggestions(corpus) : UnifiedSearch.results(q, in: corpus, limit: 8)
            for section in sections {
                groups.append((section.kind.title, section.hits.map { hit in
                    PaletteRow(id: "hit:" + hit.id, title: "", symbol: "", hit: hit, action: .destination(hit.destination))
                }))
            }
            groups.append(("命令", commands(hub: hub, bench: bench).filter { matches($0.title) }))
        }
        var rows: [PaletteRow] = []
        for (title, group) in groups where !group.isEmpty {
            for (i, row) in group.enumerated() {
                var row = row
                row.section = title
                row.startsSection = i == 0
                rows.append(row)
            }
        }
        return rows
    }

    @MainActor
    private static func workspaces(_ hub: ConnectionHub) -> [PaletteRow] {
        hub.links.filter { $0.status.isOnline && $0.canWrite }.flatMap { link in
            (link.workspaces?.workspaces ?? []).compactMap { ws -> PaletteRow? in
                let target = LaunchTarget(computerId: link.id, workspace: ws)
                guard let request = target.request, ws.archivedAt == nil, !ws.isAgentChat else { return nil }
                return PaletteRow(id: "workspace:\(link.id)/\(ws.id)", title: ws.displayName,
                                  subtitle: [hub.links.count > 1 ? hub.name(link.id) : nil, "工作空间",
                                             abbreviatePath(request.cwd)].compactMap { $0 }.joined(separator: " · "),
                                  symbol: "square.stack.3d.up", action: .launch(target))
            }
        }
    }

    @MainActor
    private static func projects(_ hub: ConnectionHub) -> [PaletteRow] {
        hub.links.filter { $0.status.isOnline && $0.canWrite }.flatMap { link in
            (link.workspaces?.workspaces ?? []).flatMap { ws in
                ws.projects.map { project in
                    PaletteRow(id: "project:\(link.id)/\(ws.id)/\(project.id)", title: project.displayName,
                               subtitle: [hub.links.count > 1 ? hub.name(link.id) : nil, ws.displayName,
                                          abbreviatePath(project.path)].compactMap { $0 }.joined(separator: " · "),
                               symbol: "folder",
                               action: .launch(LaunchTarget(computerId: link.id, workspace: ws, project: project)))
                }
            }
        }
    }

    @MainActor
    private static func commands(hub: ConnectionHub, bench: WorkbenchState) -> [PaletteRow] {
        func command(_ id: String, _ title: String, _ symbol: String, _ cmd: WorkbenchCommand) -> PaletteRow {
            let key = WorkbenchKeyBinding.binding(for: cmd).map { "⌘" + String($0.key).uppercased() }
            return PaletteRow(id: "cmd:" + id, title: title, symbol: symbol, shortcut: key, action: .command(cmd))
        }
        var rows = [
            command("new", "新建会话…", "plus", .newSession),
            PaletteRow(id: "cmd:new-chat", title: "新建 Agent 对话", symbol: "bubble.left.and.text.bubble.right",
                       action: .newChat),
            command("sidebar", bench.sidebarVisible ? "隐藏侧栏" : "显示侧栏", "sidebar.left", .toggleSidebar),
        ]
        rows += SplitLayout.allCases.filter { $0 != bench.split }.map {
            command("split\($0.rawValue)", "切换为\($0.title)", $0.symbol, .split($0))
        }
        if bench.activeTab != nil { rows.append(command("close", "关闭当前标签", "xmark", .closeTab)) }
        rows += IPadPanel.allCases.map {
            PaletteRow(id: "panel:" + $0.rawValue, title: "打开" + $0.title, symbol: $0.symbol, action: .panel($0))
        }
        // 桌面布局：一键按布局分屏（取各 pane 当前的会话，最多 4 格）
        for link in hub.links {
            for group in link.mirror?.state.groups ?? [] where group.kind == .layout {
                let items = mirrorItems(group, computerId: link.id)
                guard items.count > 1 else { continue }
                rows.append(PaletteRow(id: "layout:\(link.id)/\(group.id)", title: "按桌面布局分屏：\(group.title)",
                                       subtitle: hub.links.count > 1 ? hub.name(link.id) : nil,
                                       symbol: "rectangle.split.2x2", action: .mirror(items)))
            }
        }
        rows.append(PaletteRow(id: "cmd:settings", title: "设置与电脑管理", symbol: "gearshape", action: .settings))
        return rows
    }

    /// 桌面布局 → 每个 pane 一个会话（pane 当前聚焦的那个，否则第一个）。
    static func mirrorItems(_ group: MirrorGroup, computerId: String) -> [DeckItem] {
        let ordinals = Set(group.cards.compactMap(\.paneOrdinal)).sorted()
        if ordinals.isEmpty { return group.cards.prefix(4).map { $0.deckItem(computerId: computerId) } }
        return ordinals.prefix(4).compactMap { ordinal in
            let cards = group.cards.filter { $0.paneOrdinal == ordinal }
            return (cards.first(where: \.isActiveLeaf) ?? cards.first)?.deckItem(computerId: computerId)
        }
    }
}

private struct PaletteRowView: View {
    let row: PaletteRow
    let highlighted: Bool

    var body: some View {
        Group {
            if let hit = row.hit {
                SearchHitRow(hit: hit, showComputer: false)
            } else {
                HStack(spacing: 12) {
                    Image(systemName: row.symbol)
                        .frame(width: 30, height: 30)
                        .background(.quaternary, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    VStack(alignment: .leading, spacing: 1) {
                        Text(row.title).lineLimit(1)
                        if let subtitle = row.subtitle {
                            Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                    Spacer(minLength: 8)
                    if let shortcut = row.shortcut {
                        Text(shortcut).font(.caption.monospaced()).foregroundStyle(.secondary)
                    }
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(highlighted ? Color.accentColor.opacity(0.16) : .clear,
                    in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .contentShape(Rectangle())
    }
}
