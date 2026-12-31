import SwiftUI

/// 「只看这个工作空间」的选择：哪台电脑的哪个工作空间。存在手机上，下次打开还是它。
struct WorkspaceScope: Hashable, Sendable {
    var computerId: String
    var workspaceId: String

    static let storageKey = "ccpanes.home.workspaceScope"

    init(computerId: String, workspaceId: String) {
        self.computerId = computerId
        self.workspaceId = workspaceId
    }

    /// `电脑 id|工作空间 id`；读不出为 nil。
    init?(raw: String) {
        guard let cut = raw.firstIndex(of: "|") else { return nil }
        let computer = String(raw[..<cut]), workspace = String(raw[raw.index(after: cut)...])
        guard !computer.isEmpty, !workspace.isEmpty else { return nil }
        self.init(computerId: computer, workspaceId: workspace)
    }

    var raw: String { computerId + "|" + workspaceId }
}

/// 切换菜单里的一项：工作空间 + 它此刻的活会话汇总（「1 等你」/「2 在跑」，没有为空）。
struct WorkspaceChoice: Identifiable, Equatable {
    var computerId: String
    var workspace: Workspace
    var summary: String
    /// 活会话里最要紧的相位（等你 > 在跑 > 空闲）；没有活会话为 nil。
    var top: SessionPhase? = nil

    var scope: WorkspaceScope { WorkspaceScope(computerId: computerId, workspaceId: workspace.id) }
    var id: String { scope.raw }
}

extension WorkspaceHome {
    /// 能列出来的工作空间：有项目或有自己的目录。
    static func listable(_ workspaces: [Workspace]) -> [Workspace] {
        workspaces.filter { !$0.projects.isEmpty || $0.trimmedPath != nil }
    }

    /// 活会话卡属于某工作空间：目录在它之下，或手机启动时记下的就是它。
    static func belongs(_ card: MirrorCard, to workspace: Workspace) -> Bool {
        if let path = card.projectPath.flatMap(nonEmpty), contains(workspace, cwd: path) { return true }
        return nonEmpty(card.workspaceName) == workspace.name
    }

    /// 切换菜单的内容：置顶在前，其余按最近使用。
    static func choices(computerId: String, workspaces: [Workspace], rows: [SessionRow], history: [LaunchRecord],
                        cards: [MirrorCard]) -> [WorkspaceChoice] {
        let visible = listable(workspaces)
        let used = lastUsed(visible, rows: rows, history: history)
        let alive = cards.filter { $0.phase != .exited }
        return ordered(visible, lastUsed: used, sort: .recent).map { workspace in
            let phases = alive.filter { belongs($0, to: workspace) }.map(\.phase)
            return WorkspaceChoice(computerId: computerId, workspace: workspace, summary: liveSummary(phases),
                                   top: phases.max())
        }
    }
}

extension SessionHome.Source {
    /// 只留某个工作空间里的会话、对话和历史。
    func scoped(to workspace: Workspace) -> Self {
        var out = self
        out.rows = rows.filter { WorkspaceHome.belongs($0, to: workspace) }
        let liveRows = Set(out.rows.compactMap { $0.live?.sessionId })
        out.cards = cards.filter { WorkspaceHome.belongs($0, to: workspace) || liveRows.contains($0.sessionId) }
        out.chats = chats.filter { chat in chat.cwd.map { WorkspaceHome.contains(workspace, cwd: $0) } ?? false }
        out.chatHistory = chatHistory.filter { WorkspaceHome.contains(workspace, cwd: $0.cwd) }
        return out
    }
}

extension ConnectionHub {
    func workspaceChoices(_ link: ComputerLink) -> [WorkspaceChoice] {
        guard let model = link.workspaces else { return [] }
        return WorkspaceHome.choices(computerId: link.id, workspaces: model.workspaces, rows: sessionRows(link),
                                     history: model.history, cards: link.mirror?.liveCards ?? [])
    }

    /// 各台电脑的切换菜单内容；没有工作空间的电脑不列。
    var workspaceChoiceGroups: [WorkspaceChoiceGroup] {
        links.compactMap { link in
            let choices = workspaceChoices(link)
            return choices.isEmpty ? nil : WorkspaceChoiceGroup(computerId: link.id, name: name(link.id), choices: choices)
        }
    }

    func workspace(_ scope: WorkspaceScope) -> Workspace? {
        link(scope.computerId)?.workspaces?.workspaces.first { $0.id == scope.workspaceId }
    }
}

struct WorkspaceChoiceGroup: Identifiable {
    var computerId: String
    var name: String
    var choices: [WorkspaceChoice]
    var id: String { computerId }
}

/// 菜单里的工作空间列表：当前那个打勾，右侧小字是活会话汇总。多台电脑时按电脑分段。
struct WorkspaceMenuItems: View {
    let groups: [WorkspaceChoiceGroup]
    let selected: WorkspaceScope?
    let pick: (WorkspaceScope) -> Void

    var body: some View {
        ForEach(groups) { group in
            if groups.count > 1 {
                Section(group.name) { items(group.choices) }
            } else {
                items(group.choices)
            }
        }
    }

    private func items(_ choices: [WorkspaceChoice]) -> some View {
        ForEach(choices) { choice in
            Button { pick(choice.scope) } label: {
                if choice.scope == selected {
                    Label(choice.workspace.displayName, systemImage: "checkmark")
                } else {
                    Text(choice.workspace.displayName)
                }
                if !choice.summary.isEmpty { Text(choice.summary) }
            }
        }
    }
}

/// 首页顶上的一排工作空间标签：「全部」+ 各工作空间（置顶、最近用的在前），横向滑动，点一下就切过去，
/// 再点一下当前的回到全部。有活会话的带一个相位颜色的小点。
struct WorkspaceChipBar: View {
    let groups: [WorkspaceChoiceGroup]
    let selected: WorkspaceScope?
    /// nil = 全部。
    let pick: (WorkspaceScope?) -> Void

    private static let allId = "all"

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    chip("全部", top: nil, on: selected == nil) { pick(nil) }
                        .id(Self.allId)
                    ForEach(groups.flatMap(\.choices)) { choice in
                        let on = choice.scope == selected
                        chip(choice.workspace.displayName, top: choice.top, on: on) { pick(on ? nil : choice.scope) }
                            .id(choice.id)
                            .accessibilityValue(choice.summary)
                    }
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 2)
            }
            .onChange(of: selected, initial: true) { _, now in
                withAnimation(.snappy) { proxy.scrollTo(now?.raw ?? Self.allId, anchor: .center) }
            }
        }
        .accessibilityIdentifier("workspace-chips")
    }

    private func chip(_ title: String, top: SessionPhase?, on: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 6) {
                if let top {
                    Circle().fill(on ? Color.white : top.color).frame(width: 7, height: 7)
                }
                Text(title).font(.subheadline.weight(on ? .semibold : .regular)).lineLimit(1)
            }
            .padding(.horizontal, 13)
            .padding(.vertical, 7)
            .foregroundStyle(on ? Color.white : Color.primary)
            .background(on ? Color.accentColor : DK.card, in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}
