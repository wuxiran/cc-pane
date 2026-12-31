import Foundation

/// 续接一条已结束的会话（「会话」首页与「工作空间」共用）。
struct SessionResumeError: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

extension ConnectionHub {
    /// 在原目录里用原来的 CLI 续接；这个对话还有终端活着时直接返回那一个。
    func resume(_ row: SessionRow) async throws -> TerminalRoute {
        guard let link = link(row.computerId), let mirror = link.mirror else {
            throw SessionResumeError("这台电脑现在不在线。")
        }
        guard let tool = row.resumableTool else {
            throw SessionResumeError("这个会话用的是 \(cliDisplayName(row.entry.cliTool))，手机上还不能直接续接。")
        }
        guard link.canWrite else {
            throw SessionResumeError("远程只读模式：电脑端未允许远程写入，无法续接会话。")
        }
        let workspace = (link.workspaces?.workspaces ?? []).first { WorkspaceHome.belongs(row, to: $0) }
        let request = LaunchRequest(cwd: row.entry.cwd, workspaceName: workspace?.name ?? row.entry.workspaceName,
                                    workspacePath: workspace?.trimmedPath, title: row.title)
        do {
            // mirror.launch 续接前会再问一次电脑：这个对话只要还有终端活着（含没有桌面标签的）就打开它，
            // 不再续接一份（同一个对话开多个终端会各自往下聊、分叉）
            let id = try await mirror.launch(request, tool: tool, resumeId: row.entry.sessionId)
            return TerminalRoute(sessionId: id, title: row.title, computerId: row.computerId)
        } catch APIError.forbidden {
            throw SessionResumeError("远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。")
        }
    }

    /// 一台电脑的会话行（索引 + 是否还活着）。
    func sessionRows(_ link: ComputerLink) -> [SessionRow] {
        guard let model = link.workspaces else { return [] }
        return WorkspaceHome.rows(computerId: link.id, index: model.index, history: model.history,
                                  cards: link.mirror?.liveCards ?? [], profiles: model.profiles)
    }

    /// 首页与「全部历史」共用的原始数据。`cards` 由调用方给（可能是离线时记下的那份）。
    func homeSource(_ link: ComputerLink, cards: [MirrorCard],
                    orchestration: OrchestrationIndex = .empty) -> SessionHome.Source {
        SessionHome.Source(computerId: link.id, online: link.status.isOnline, cards: cards,
                           chats: link.chats?.chats ?? [], chatHistory: link.chats?.visibleHistory ?? [],
                           rows: sessionRows(link), orchestration: orchestration)
    }

    /// 关掉一个终端会话；失败时返回给用户看的原因。
    func kill(_ session: HomeSession) async -> String? {
        guard let mirror = link(session.computerId)?.mirror else { return "这台电脑现在不在线。" }
        do {
            try await mirror.kill(session.sessionId)
            await link(session.computerId)?.tabSchedules?.reload()
            return nil
        } catch APIError.forbidden {
            return "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
        } catch {
            return error.localizedDescription
        }
    }
}
