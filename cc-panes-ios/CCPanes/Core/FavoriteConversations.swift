import Foundation
import Observation

/// 收藏的对话：按 CLI 的对话 id（续接 id）记，不按终端 PTY——终端结束、电脑重启后照样在，点一下能续接回去。
/// 与 `SessionMarks` 的「置顶」不同：置顶只管「终端」tab 里活会话卡的排序，会话消失一小时后跟着清掉；
/// 收藏是长期书签，只在手机本地（UserDefaults），存一份标题快照，电脑上的会话索引没了也能显示。
struct FavoriteConversation: Codable, Equatable, Identifiable, Sendable {
    var cliTool: String
    /// CLI 的对话 id（claude --resume / codex resume 用的那个）。
    var resumeId: String
    /// 收藏时会话所在的电脑（ConnectionHub 的 link id）。
    var computerId: String
    /// 续接用的目录。
    var cwd: String
    /// 收藏时的标题快照。
    var title: String
    var projectName: String?
    var workspaceName: String?
    var addedAt: Date

    var id: String { FavoriteBook.key(cliTool: cliTool, resumeId: resumeId) }
}

extension FavoriteConversation {
    /// 会话列表里的一行（工作区首页「继续」、工作空间内、全部历史）。索引的 sessionId 就是续接 id。
    init?(row: SessionRow, now: Date = .now) {
        guard let resumeId = SessionShare.shareableResumeId(row.entry.sessionId),
              let cli = nonEmpty(row.entry.cliTool), cli != "none" else { return nil }
        self.init(cliTool: cli, resumeId: resumeId, computerId: row.computerId, cwd: row.entry.cwd,
                  title: row.title, projectName: nonEmpty(row.entry.projectName),
                  workspaceName: nonEmpty(row.entry.workspaceName), addedAt: now)
    }

    /// 终端页（⋯ 菜单）：需要已知 CLI + 续接 id + 目录。
    init?(meta: SessionShareMeta, computerId: String, title: String, now: Date = .now) {
        guard let resumeId = SessionShare.shareableResumeId(meta.resumeId),
              let cli = nonEmpty(meta.cliTool), cli != "none",
              let cwd = nonEmpty(meta.cwd) ?? nonEmpty(meta.projectPath) else { return nil }
        self.init(cliTool: cli, resumeId: resumeId, computerId: computerId, cwd: cwd,
                  title: nonEmpty(title) ?? pathBasename(cwd),
                  projectName: nonEmpty(meta.projectPath).map(pathBasename),
                  workspaceName: nonEmpty(meta.workspaceName), addedAt: now)
    }

    /// 打开用的会话行：电脑的会话索引里有就用那一条（标题 / 进展是最新的），没有就按快照拼一条；
    /// 活着的终端（`live`：续接 id → 会话卡）挂上去，点开时直接进去而不是再续接一份。
    func row(indexed: SessionRow?, live: MirrorCard?) -> SessionRow {
        if var row = indexed {
            row.live = live ?? row.live
            return row
        }
        let entry = SessionIndexEntry(sessionId: resumeId, cliTool: cliTool, cwd: cwd,
                                      projectName: projectName ?? pathBasename(cwd), workspaceName: workspaceName,
                                      title: title, mtimeMs: Int64(addedAt.timeIntervalSince1970 * 1000))
        return SessionRow(computerId: computerId, entry: entry, title: title, live: live)
    }
}

/// 全部收藏（纯值，便于测试）。新收藏在前。
struct FavoriteBook: Codable, Equatable, Sendable {
    var items: [FavoriteConversation] = []

    static func key(cliTool: String, resumeId: String) -> String { cliTool.lowercased() + "|" + resumeId }

    func contains(_ id: String) -> Bool { items.contains { $0.id == id } }

    /// 收藏；已收藏的只更新信息（标题、电脑、目录），不改顺序与收藏时间。
    mutating func add(_ favorite: FavoriteConversation) {
        if let index = items.firstIndex(where: { $0.id == favorite.id }) {
            var updated = favorite
            updated.addedAt = items[index].addedAt
            items[index] = updated
        } else {
            items.insert(favorite, at: 0)
        }
    }

    mutating func remove(_ id: String) { items.removeAll { $0.id == id } }

    /// 切换：返回切换后是否已收藏。
    @discardableResult
    mutating func toggle(_ favorite: FavoriteConversation) -> Bool {
        if contains(favorite.id) {
            remove(favorite.id)
            return false
        }
        add(favorite)
        return true
    }
}

/// 收藏的存储（UserDefaults，与发送队列同一做法）。视图直接读 `shared`。
@MainActor
@Observable
final class FavoriteStore {
    static let shared = FavoriteStore()
    static let defaultsKey = "ccpanes.favoriteConversations.v1"

    private(set) var book: FavoriteBook
    @ObservationIgnored private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        book = defaults.data(forKey: Self.defaultsKey)
            .flatMap { try? JSONDecoder().decode(FavoriteBook.self, from: $0) } ?? FavoriteBook()
    }

    var items: [FavoriteConversation] { book.items }

    func contains(_ id: String) -> Bool { book.contains(id) }

    func isFavorite(_ row: SessionRow) -> Bool {
        FavoriteConversation(row: row).map { book.contains($0.id) } ?? false
    }

    func add(_ favorite: FavoriteConversation) { update { $0.add(favorite) } }

    func remove(_ id: String) { update { $0.remove(id) } }

    @discardableResult
    func toggle(_ favorite: FavoriteConversation) -> Bool {
        var result = false
        update { result = $0.toggle(favorite) }
        return result
    }

    private func update(_ body: (inout FavoriteBook) -> Void) {
        var next = book
        body(&next)
        guard next != book else { return }
        book = next
        if let data = try? JSONEncoder().encode(next) { defaults.set(data, forKey: Self.defaultsKey) }
    }
}

extension WorkspaceHome {
    /// 收藏 → 会话行（收藏顺序）。`rows` = 全部电脑的会话行（索引里有的用它），
    /// `liveByComputer` = 电脑 id → (续接 id → 活会话卡)，与续接前的复核用的是同一个 `liveCardsByResume`。
    static func favoriteRows(_ favorites: [FavoriteConversation], rows: [SessionRow],
                             liveByComputer: [String: [String: MirrorCard]]) -> [SessionRow] {
        var indexed: [String: SessionRow] = [:]
        for row in rows {
            let key = row.computerId + "|" + row.entry.sessionId
            if indexed[key] == nil { indexed[key] = row }
        }
        return favorites.map { favorite in
            favorite.row(indexed: indexed[favorite.computerId + "|" + favorite.resumeId],
                         live: liveByComputer[favorite.computerId]?[favorite.resumeId])
        }
    }
}
