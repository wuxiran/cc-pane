import SwiftUI

extension HomeSessionState {
    var color: Color {
        switch self {
        case .approval, .waiting: .orange
        case .failed: .red
        case .running: .blue
        case .unread: .teal
        case .idle: .green
        case .offline: .gray
        }
    }
}

/// 行尾的状态词：需要你处理的用实底，其余只是文字。
private struct StateWord: View {
    let state: HomeSessionState

    var body: some View {
        if state.needsYou {
            Text(state.label)
                .font(.caption.weight(.bold))
                .foregroundStyle(.white)
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(.orange, in: Capsule())
                .fixedSize()
        } else {
            Text(state.label).font(.footnote.weight(.medium)).foregroundStyle(state.color).fixedSize()
        }
    }
}

/// 首页一行：图标 + 标题 + 状态词；第二行你最后说的话（没有就是最近进展）；第三行类型 · 项目 · 时间。
struct HomeSessionRow: View {
    let session: HomeSession
    var computer: String?
    /// 还会触发的定时条数。
    var schedules = 0

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            HomeSessionIcon(session: session, size: 34)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(session.title).font(.body.weight(.semibold)).lineLimit(1)
                    if session.pinned {
                        Image(systemName: "pin.fill").font(.caption2).foregroundStyle(.secondary).accessibilityLabel("已置顶")
                    }
                    TabScheduleMark(count: schedules)
                    Spacer(minLength: 6)
                    StateWord(state: session.state)
                }
                if let leader = session.leaderTitle {
                    HStack(spacing: 4) {
                        Image(systemName: "arrow.turn.down.right")
                        Text("\(leader) 的 worker")
                    }
                        .font(.caption.weight(.medium)).foregroundStyle(.purple).lineLimit(1)
                }
                if !session.subtitle.isEmpty {
                    Text(session.subtitle).font(.footnote).foregroundStyle(.secondary)
                        .lineLimit(session.subtitle == session.detail ? 2 : 1)
                }
                Text(homeMeta(session, computer: computer)).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        .padding(.vertical, 2)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// 类型 · 项目 · 时间。
private func homeMeta(_ session: HomeSession, computer: String?) -> String {
    var parts = [computer].compactMap { $0 }
    switch session.kind {
    case .card(let card) where !card.isAgentChat:
        parts.append(session.tool.flatMap { $0.isEmpty || $0 == "none" ? nil : cliDisplayName($0) } ?? "Shell")
        parts.append("终端")
    case .card, .chat:
        parts.append(session.tool.flatMap(nonEmpty).map { AcpEngineStyle.label($0) } ?? "未选引擎")
        parts.append("对话")
    case .local:
        parts.append("对话")
    }
    if let project = session.project, !project.isEmpty, project != session.title { parts.append(project) }
    if let ago = shortRelative(session.updatedAt) { parts.append(ago) }
    return parts.joined(separator: " · ")
}

/// 会话图标：CLI 图标；Agent 对话右上角带气泡，和终端区分。
private struct HomeSessionIcon: View {
    let session: HomeSession
    let size: CGFloat

    var body: some View {
        if case .local = session.kind {
            LocalChatIcon(size: size)
        } else {
            CLIGlyph(tool: session.tool, size: size)
                .overlay(alignment: .topTrailing) {
                    if !session.isTerminal {
                        Image(systemName: "bubble.left.fill")
                            .font(.system(size: 8, weight: .bold))
                            .foregroundStyle(.white)
                            .frame(width: 15, height: 15)
                            .background(Color.accentColor, in: Circle())
                            .overlay(Circle().strokeBorder(DK.card, lineWidth: 1.5))
                            .offset(x: 5, y: -5)
                            .accessibilityHidden(true)
                    }
                }
        }
    }
}

/// 团队的 leader 行：皇冠、「LEADER」标签、淡紫底，一眼和 worker 分开。
struct HomeLeaderRow: View {
    let team: HomeTeam
    var computer: String?
    var schedules = 0

    static var background: some View { DK.card.overlay(Color.purple.opacity(0.10)) }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            icon
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(team.title).font(.body.weight(.bold)).lineLimit(1)
                    TabScheduleMark(count: schedules)
                    Spacer(minLength: 4)
                    if let leader = team.leader { StateWord(state: leader.state) }
                }
                HStack(spacing: 6) {
                    Text(team.leader == nil ? "已结束" : "LEADER")
                        .font(.system(size: 10, weight: .heavy))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 2)
                        .background(team.leader == nil ? Color.gray : Color.purple, in: Capsule())
                        .fixedSize()
                    Text(team.summary)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(team.group.counts.waiting > 0 ? Color.orange : Color.secondary)
                        .lineLimit(1)
                }
                if let prompt = team.leader?.lastPrompt {
                    Text(prompt).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                }
                if let leader = team.leader {
                    Text(homeMeta(leader, computer: computer)).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
        }
        .padding(.vertical, 4)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityHint(team.leader == nil ? "展开 worker" : "打开 leader")
    }

    @ViewBuilder private var icon: some View {
        Group {
            if let leader = team.leader {
                HomeSessionIcon(session: leader, size: 38)
            } else {
                Image(systemName: "person.crop.circle.badge.xmark")
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .frame(width: 38, height: 38)
                    .background(DK.inset, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
        }
        .overlay(alignment: .bottomTrailing) {
            Image(systemName: "crown.fill")
                .font(.system(size: 8, weight: .bold))
                .foregroundStyle(.white)
                .frame(width: 17, height: 17)
                .background(team.leader == nil ? Color.gray : Color.purple, in: Circle())
                .overlay(Circle().strokeBorder(DK.card, lineWidth: 1.5))
                .offset(x: 5, y: 5)
                .accessibilityHidden(true)
        }
    }
}

/// leader 下面缩进的一条 worker。
struct HomeWorkerRow: View {
    static let indent: CGFloat = 20
    let worker: OrchestrationWorker
    let title: String
    let unread: Bool
    var schedules = 0

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "arrow.turn.down.right")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.purple.opacity(0.6))
                .frame(width: Self.indent, alignment: .trailing)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.subheadline).lineLimit(1)
                Text([worker.card?.cliTool.map(cliDisplayName), shortRelative(worker.binding.updatedDate)]
                    .compactMap { $0 }.joined(separator: " · "))
                    .font(.caption2).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 6)
            TabScheduleMark(count: schedules)
            if unread { UnreadDot(size: 7) }
            Text(worker.state.label).font(.footnote.weight(.medium)).foregroundStyle(worker.state.color).fixedSize()
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityLabel("worker，\(title)，\(worker.state.label)" + (schedules > 0 ? "，\(schedules) 条定时任务" : ""))
    }
}

/// 首页行的左右滑与长按菜单。
struct HomeSessionActions: ViewModifier {
    let session: HomeSession
    let marks: SessionMarks
    var onKill: (() -> Void)?
    var onSwitch: (() -> Void)?
    var onDelete: (() -> Void)?
    /// 打开定时任务；nil = 这台电脑不支持 / 不是标签里的会话。
    var onSchedule: (() -> Void)?
    var schedules = 0
    /// 非 nil 时多给一个「收藏」（历史页）。
    var favorite: FavoriteConversation?

    private var computerId: String { session.computerId }
    private var id: String { session.sessionId }
    private var unread: Bool { marks.isUnread(computerId, id) }
    /// 历史页里归档的会话仍然列着，所以要能取消。
    private var archived: Bool { marks.book.mark(marks.key(computerId, id))?.archived == true }

    func body(content: Content) -> some View {
        if let onDelete {
            content.swipeActions { Button("删除", systemImage: "trash", role: .destructive, action: onDelete) }
        } else if session.card == nil {
            // 标记（置顶 / 归档 / 稍后）跟着桌面会话卡存；没有卡的对话归档后会找不回来，所以不提供
            content.contextMenu { TabScheduleMenuItem(count: schedules, action: onSchedule) }
        } else {
            content
                .swipeActions(edge: .leading) {
                    Button(unread ? "已读" : "未读", systemImage: unread ? "envelope.open" : "envelope.badge", action: toggleUnread)
                        .tint(.blue)
                    Button(session.pinned ? "取消置顶" : "置顶", systemImage: session.pinned ? "pin.slash" : "pin", action: togglePin)
                        .tint(.orange)
                    if let favorite { FavoriteButton(item: favorite) }
                }
                .swipeActions(edge: .trailing) {
                    if let onKill { Button("关闭", systemImage: "xmark", role: .destructive, action: onKill) }
                    archiveButton.tint(.gray)
                    Button("稍后", systemImage: "clock") { snooze(.oneHour) }.tint(.indigo)
                }
                .contextMenu { menu }
        }
    }

    private var archiveButton: some View {
        Button(archived ? "取消归档" : "归档", systemImage: archived ? "tray.and.arrow.up" : "archivebox", action: archive)
    }

    @ViewBuilder private var menu: some View {
        Button(session.pinned ? "取消置顶" : "置顶", systemImage: session.pinned ? "pin.slash" : "pin", action: togglePin)
        Button(unread ? "标记已读" : "标记未读", systemImage: unread ? "envelope.open" : "envelope.badge", action: toggleUnread)
        Menu("稍后提醒", systemImage: "clock") {
            ForEach(SnoozeOption.allCases) { option in Button(option.label) { snooze(option) } }
        }
        if let onSwitch {
            Button("切换配置（账号 / 供应商）", systemImage: "arrow.left.arrow.right", action: onSwitch)
        }
        TabScheduleMenuItem(count: schedules, action: onSchedule)
        archiveButton
        if let favorite { FavoriteButton(item: favorite) }
        if let card = session.card, session.isTerminal {
            Section {
                if let tab = card.shareMeta.tabId {
                    Button("复制 CCP ID", systemImage: "number") { UIPasteboard.general.string = tab }
                }
                Button("复制会话 ID", systemImage: "number.square") { UIPasteboard.general.string = card.sessionId }
                if let command = SessionShare.resumeCommand(card.shareMeta) {
                    Button("复制恢复命令", systemImage: "terminal") { UIPasteboard.general.string = command }
                }
                OfflineSyncMenu(sessionId: card.sessionId)
            }
        }
        if let onKill { Button("关闭会话", systemImage: "xmark.circle", role: .destructive, action: onKill) }
    }

    private func toggleUnread() { marks.setUnread(computerId, id, !unread) }
    private func togglePin() { withAnimation(.snappy) { marks.setPinned(computerId, id, !session.pinned) } }
    private func archive() { withAnimation(.snappy) { marks.setArchived(computerId, id, !archived) } }
    private func snooze(_ option: SnoozeOption) {
        withAnimation(.snappy) { marks.snooze(computerId, id, until: option.date(from: .now)) }
    }
}
