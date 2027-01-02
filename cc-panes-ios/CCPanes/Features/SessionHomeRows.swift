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
                .background(state == .failed ? Color.red : Color.orange, in: Capsule())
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

// MARK: - 平铺行（iPhone 首页）

/// 首页的一行，不带卡片和图标：状态色点 + 标题（一行）+ 右侧时间；需要你处理的右侧是橙色实底的词。
/// 第二行灰字：所在位置 · 最近一句话。
struct FlatSessionRow: View {
    enum Trailing: Equatable {
        case time(String?)
        case pill(String)
        case busy
    }

    var dot: Color
    /// 非 nil 时用这个图标代替色点（团队的 leader 是皇冠）。
    var symbol: String? = nil
    var title: String
    var line: String
    var trailing: Trailing
    var pinned = false
    var favorite = false
    var schedules = 0
    var dimmed = false

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Group {
                if let symbol {
                    Image(systemName: symbol).font(.system(size: 10, weight: .bold)).foregroundStyle(dot)
                        .frame(width: 8, height: 8)
                } else {
                    Circle().fill(dot).frame(width: 8, height: 8)
                }
            }
            .padding(.top, 7)
            .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(title).font(.body.weight(.medium)).lineLimit(1)
                        .foregroundStyle(dimmed ? Color.secondary : Color.primary)
                    if pinned {
                        Image(systemName: "pin.fill").font(.caption2).foregroundStyle(.secondary).accessibilityLabel("已置顶")
                    }
                    if favorite {
                        Image(systemName: "star.fill").font(.caption2).foregroundStyle(.yellow).accessibilityLabel("已收藏")
                    }
                    TabScheduleMark(count: schedules)
                    Spacer(minLength: 8)
                    switch trailing {
                    case .time(let text):
                        if let text { Text(text).font(.caption).foregroundStyle(.secondary).fixedSize() }
                    case .pill(let text):
                        Text(text)
                            .font(.caption2.weight(.bold))
                            .foregroundStyle(.black.opacity(0.85))
                            .padding(.horizontal, 9)
                            .padding(.vertical, 3)
                            .background(.orange, in: Capsule())
                            .fixedSize()
                    case .busy:
                        ProgressView().controlSize(.small)
                    }
                }
                if !line.isEmpty {
                    Text(line).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                }
            }
        }
        .padding(.vertical, 5)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

extension FlatSessionRow {
    /// 在跑的会话。`inWorkspace` = 首页已经只看一个工作空间：位置换成用的 CLI 和环境。
    init(_ session: HomeSession, computer: String?, schedules: Int, inWorkspace: Bool) {
        let place: String? = inWorkspace
            ? [session.tool.flatMap(nonEmpty).map(cliDisplayName), session.environment].compactMap { $0 }.joined(separator: " · ")
            : session.project
        let said = session.leaderTitle.map { "\($0) 的 worker" + (session.detail.isEmpty ? "" : " · " + session.detail) }
            ?? session.subtitle
        self.init(dot: session.state.color, title: session.title,
                  line: [computer, place.flatMap(nonEmpty), nonEmpty(said)].compactMap { $0 }.joined(separator: " · "),
                  trailing: session.state.needsYou ? .pill(session.state.label) : .time(shortRelative(session.updatedAt)),
                  pinned: session.pinned, schedules: schedules)
    }

    /// 团队的 leader：皇冠 + 它名下 worker 的汇总。leader 已结束时标题变灰。
    init(_ team: HomeTeam, computer: String?, schedules: Int) {
        let leader = team.leader
        self.init(dot: .purple, symbol: "crown.fill", title: team.title,
                  line: [computer, team.summary].compactMap { $0 }.joined(separator: " · "),
                  trailing: leader.map { $0.state.needsYou ? .pill($0.state.label) : .time(shortRelative($0.updatedAt)) }
                      ?? .time("已结束"),
                  pinned: leader?.pinned ?? false, schedules: schedules, dimmed: leader == nil)
    }

    /// 已经结束、可以接着聊的终端会话。
    init(_ row: SessionRow, computer: String?, busy: Bool, favorite: Bool, inWorkspace: Bool) {
        let place = inWorkspace
            ? [cliDisplayName(row.entry.cliTool), row.environment ?? ""].filter { !$0.isEmpty }.joined(separator: " · ")
            : row.place
        self.init(dot: Color.secondary.opacity(0.5), title: row.title,
                  line: [computer, nonEmpty(place), nonEmpty(row.subtitle)].compactMap { $0 }.joined(separator: " · "),
                  trailing: busy ? .busy : .time(row.time > 0 ? shortRelative(dateFromMillis(row.time)) : nil),
                  favorite: favorite, dimmed: true)
    }

    /// 已经结束的 Agent 对话。
    init(_ entry: AcpHistoryEntry, computer: String?, busy: Bool) {
        self.init(dot: Color.secondary.opacity(0.5), title: nonEmpty(entry.title) ?? pathBasename(entry.cwd),
                  line: [computer, AcpEngineStyle.label(entry.engineId) + " 对话", nonEmpty(pathBasename(entry.cwd))]
                      .compactMap { $0 }.joined(separator: " · "),
                  trailing: busy ? .busy : .time(shortRelative(entry.updatedDate)), dimmed: true)
    }
}

/// 平铺列表的分组标题：一行小灰字，右边是个数。
struct FlatSectionHeader: View {
    let title: String
    var count: Int?

    var body: some View {
        HStack {
            Text(title)
            Spacer()
            if let count { Text("\(count)").monospacedDigit() }
        }
        .font(.footnote)
        .foregroundStyle(.secondary)
        .textCase(nil)
        .padding(.top, 6)
    }
}

/// 右下角的「新会话」按钮。
struct NewSessionFab<Items: View>: View {
    @ViewBuilder var items: Items

    var body: some View {
        Menu {
            items
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "square.and.pencil")
                Text("新会话")
            }
            .font(.body.weight(.semibold))
            .foregroundStyle(.white)
            .padding(.horizontal, 20)
            .frame(height: 52)
            .background(Color.accentColor, in: Capsule())
            .shadow(color: .black.opacity(0.35), radius: 10, y: 4)
        }
        .accessibilityIdentifier("new-session")
    }
}
