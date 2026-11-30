import SwiftUI
import UIKit

/// 「空间」模式下半：「最近」（桌面 RecentSessionsSection.tsx + RecentSessionRow.tsx）。
/// 终端里跑过的 CLI 会话（会话索引）+ Agent 对话历史，按时间倒序，最多 30 条；点按 = 恢复。
struct SidebarRecentSection: View {
    let data: SidebarDataModel
    let workspaces: [Workspace]
    let context: SidebarContext
    @AppStorage("ipad.sidebar.recentCollapsed") private var collapsed = false

    private var sessions: [RecentSession] { RecentSession.merge(index: data.index, chats: data.chatHistory) }

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            header
            if !collapsed {
                let sessions = sessions
                if sessions.isEmpty {
                    Text("还没有会话。聊过的终端会话和 Agent 对话会出现在这里。")
                        .font(.caption).foregroundStyle(.tertiary)
                        .padding(.horizontal, 8).padding(.vertical, 10)
                } else {
                    ForEach(sessions) { session in row(session) }
                }
            }
        }
    }

    private var header: some View {
        HStack(spacing: 4) {
            Button { withAnimation(.snappy(duration: 0.2)) { collapsed.toggle() } } label: {
                HStack(spacing: 4) {
                    SidebarSectionTitle(text: "最近")
                    Image(systemName: collapsed ? "chevron.right" : "chevron.down")
                        .font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                    Spacer()
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("最近")
            .accessibilityValue(collapsed ? "已收起" : "已展开")
            Button { context.actions.newChat(nil) } label: {
                Image(systemName: "square.and.pencil").font(.footnote.weight(.medium)).foregroundStyle(.tertiary)
                    .frame(width: 30, height: 26)
            }
            .buttonStyle(.plain)
            .hoverEffect(.highlight)
            .accessibilityLabel("新建 Agent 对话")
        }
        .padding(.leading, 8)
        .padding(.trailing, 2)
        .padding(.top, 12)
        .padding(.bottom, 2)
    }

    private func row(_ session: RecentSession) -> some View {
        Button { open(session) } label: {
            HStack(spacing: 8) {
                Image(systemName: session.isCli ? "terminal" : "bubble.left.and.bubble.right")
                    .font(.system(size: 12)).foregroundStyle(.tertiary).frame(width: 16)
                Text(session.title).font(.subheadline).foregroundStyle(canOpen(session) ? .primary : .secondary)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 8)
            .frame(minHeight: 32)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .hoverEffect(.highlight)
        .contextMenu {
            Button("恢复", systemImage: "play") { open(session) }.disabled(!canOpen(session))
            Divider()
            Menu {
                Button("标题") { copy(session.title) }
                Button("会话 ID") { copy(session.sessionId) }
                Button("工作目录") { copy(session.cwd) }
                if let command = session.resumeCommand { Button("恢复命令") { copy(command) } }
            } label: {
                Label("复制", systemImage: "doc.on.doc")
            }
        }
    }

    /// 终端会话只有 claude / codex 能从 iPad 恢复（启动接口的 CLI 范围），且需要写权限；对话总能续接。
    private func canOpen(_ session: RecentSession) -> Bool {
        session.isCli ? (session.resumableTool != nil && context.canWrite) : true
    }

    private func open(_ session: RecentSession) {
        switch session.source {
        case .chat(let entry):
            context.resumeChat(entry)
        case .cli(let entry):
            guard let tool = session.resumableTool, context.canWrite else { return }
            let key = normalizeProjectPath(entry.cwd)
            let owner = workspaces.first { ws in ws.projects.contains { normalizeProjectPath($0.path) == key } }
            let project = owner?.projects.first { normalizeProjectPath($0.path) == key }
                ?? WorkspaceProject(id: "cwd:" + entry.cwd, path: entry.cwd,
                                    alias: nonEmpty(entry.projectName) ?? pathBasename(entry.cwd))
            let request = LaunchRequest(project: project, workspaceName: owner?.name ?? entry.workspaceName,
                                        workspacePath: owner?.trimmedPath)
            Task { await context.launch(request, tool, entry.sessionId) }
        }
    }

    private func copy(_ text: String) { UIPasteboard.general.string = text }
}
