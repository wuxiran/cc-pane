import UIKit

/// GET /api/agent-transcript 的一条消息（Claude / Codex 对话记录，扁平化）。
struct TranscriptMessage: Codable, Sendable, Equatable {
    var id: String
    var role: String
    var text: String
    var toolName: String?
    var timestampMs: Int64?
}

struct TranscriptPage: Decodable, Sendable {
    var messages: [TranscriptMessage]
    var hasEarlier: Bool?
    var nextBeforeMessageId: String?
    var errorCode: String?
    var errorMessage: String?
}

/// 阅读排版「下拉加载更早的对话」：从电脑读 Claude / Codex 的对话记录，接在终端画面上方。
/// 加载过的存在手机上（`TranscriptStore`）：再打开先直接显示缓存，只向电脑要新增的；下拉从缓存最早一条接着往前取。
/// 只在手机上翻，不给程序发任何按键（电脑上的画面不受影响）。
@MainActor
final class TranscriptPager {
    enum Status: Equatable {
        /// 还有更早的，下拉继续加载
        case more
        case loading
        /// 已经到对话开头
        case end
        /// 加载不了（原因给用户看）
        case unavailable(String)
    }

    /// 一次取多少条（最新一页 / 往前一页）。
    static let pageSize = 100

    private(set) var status: Status = .more {
        didSet { if status != oldValue { onStatus?(status) } }
    }
    var onStatus: ((Status) -> Void)?
    /// 整段对话（时间正序）重新给出：首次显示缓存、与电脑合并出新消息后。
    var onReplace: (([ReflowLine]) -> Void)?
    /// 更早的一页（时间正序），接到已有对话上方。
    var onPrepend: (([ReflowLine]) -> Void)?
    /// 会话信息（CLI、续接 id、目录），由终端页随启动记录补齐后更新。
    var meta = SessionShareMeta()

    private let api: APIClient
    private let store: TranscriptStore
    private var key: String?
    private var cache = TranscriptCache(messages: [], before: nil, hasEarlier: false)
    private var started = false
    private var busy = false
    private var nextId = -1

    init(api: APIClient, store: TranscriptStore = .shared) {
        self.api = api
        self.store = store
    }

    /// 会话信息齐了就开始：先显示缓存，再向电脑要最新一页合并。只做一次。
    func start() async {
        guard !started, !busy, let (cli, resumeId) = target() else { return }
        started = true
        busy = true
        defer { busy = false }
        let key = TranscriptStore.key(cli: cli, resumeId: resumeId)
        self.key = key
        if let cached = store.load(key), !cached.messages.isEmpty {
            cache = cached
            onReplace?(render(cache.messages, divider: true))
            status = cache.hasEarlier && cache.before != nil ? .more : .end
        } else {
            status = .loading
        }
        do {
            let page = try await api.agentTranscript(cliTool: cli, resumeId: resumeId, cwd: meta.cwd,
                                                     limit: Self.pageSize, before: nil)
            if let code = page.errorCode {
                if cache.messages.isEmpty { status = .unavailable(Self.reason(code, page.errorMessage)) }
                return
            }
            if cache.mergeLatest(page.messages, pageHasEarlier: page.hasEarlier == true,
                                 pageBefore: page.nextBeforeMessageId) {
                store.save(key, cache)
                onReplace?(render(cache.messages, divider: true))
            }
            status = cache.hasEarlier && cache.before != nil ? .more : .end
        } catch APIError.http(404, _) {
            if cache.messages.isEmpty { status = .unavailable("电脑端版本太旧，更新后才能在这里看更早的对话") }
        } catch {
            // 连不上时有缓存就先看缓存；没有就允许稍后重试
            if cache.messages.isEmpty { started = false; status = .more }
        }
    }

    /// 下拉：从缓存最早一条接着往前取一页。
    func loadEarlier() async {
        if !started { await start(); return }
        guard status == .more, !busy, let key, let before = cache.before,
              let (cli, resumeId) = target() else { return }
        busy = true
        defer { busy = false }
        status = .loading
        do {
            let page = try await api.agentTranscript(cliTool: cli, resumeId: resumeId, cwd: meta.cwd,
                                                     limit: Self.pageSize, before: before)
            if let code = page.errorCode {
                status = .unavailable(Self.reason(code, page.errorMessage))
                return
            }
            let older = cache.prependEarlier(page.messages, hasEarlier: page.hasEarlier == true,
                                             before: page.nextBeforeMessageId)
            store.save(key, cache)
            if !older.isEmpty { onPrepend?(render(older, divider: false)) }
            status = cache.hasEarlier && cache.before != nil ? .more : .end
        } catch {
            status = .more
        }
    }

    /// 能加载的会话：已知是 Claude / Codex 且续接 id 齐了。还不知道时返回 nil（稍后再试），不是这两种时标为不可用。
    private func target() -> (String, String)? {
        guard let cli = meta.cliTool else { return nil }
        guard cli == "claude" || cli == "codex" else {
            status = .unavailable("这个会话没有对话记录可加载")
            return nil
        }
        guard let resumeId = SessionShare.shareableResumeId(meta.resumeId) else { return nil }
        return (cli, resumeId)
    }

    private static func reason(_ code: String, _ message: String?) -> String {
        code == "notFound" ? "电脑上找不到这个会话的对话记录" : (message ?? "对话记录读取失败")
    }

    /// 消息 → 列表行。末尾加一条分隔线：下面是终端当前画面（与最近几条对话可能重复）。
    private func render(_ messages: [TranscriptMessage], divider: Bool) -> [ReflowLine] {
        var rows: [ReflowLine] = []
        func add(_ text: NSAttributedString) {
            rows.append(ReflowLine(id: nextId, text: text, isRule: false))
            nextId -= 1
        }
        for message in messages {
            if let text = TranscriptRender.text(message) {
                add(text)
                add(NSAttributedString())
            }
        }
        if divider, !rows.isEmpty { add(TranscriptRender.divider) }
        return rows
    }
}

enum TranscriptRender {
    static let toolLineLimit = 100

    static func text(_ message: TranscriptMessage) -> NSAttributedString? {
        let body = message.text.trimmingCharacters(in: .whitespacesAndNewlines)
        switch message.role {
        case "user":
            guard !body.isEmpty else { return nil }
            return NSAttributedString(string: "› " + body, attributes: [
                .font: UIFont.systemFont(ofSize: 15, weight: .semibold),
                .foregroundColor: UIColor(red: 0.45, green: 0.8, blue: 1, alpha: 1),
            ])
        case "assistant":
            guard !body.isEmpty else { return nil }
            return NSAttributedString(string: body, attributes: [
                .font: UIFont.systemFont(ofSize: 15),
                .foregroundColor: UIColor(white: 0.9, alpha: 1),
            ])
        case "tool":
            let firstLine = body.split(separator: "\n", maxSplits: 1).first.map(String.init) ?? ""
            let summary = firstLine.count > toolLineLimit ? String(firstLine.prefix(toolLineLimit)) + "…" : firstLine
            let name = message.toolName.flatMap { $0.isEmpty ? nil : $0 } ?? "工具"
            return NSAttributedString(string: "⎿ \(name)  \(summary)", attributes: [
                .font: UIFont.monospacedSystemFont(ofSize: 12, weight: .regular),
                .foregroundColor: UIColor(white: 0.55, alpha: 1),
            ])
        default:
            return nil
        }
    }

    static var divider: NSAttributedString { NSAttributedString(string: "────── 以下是终端当前画面 ──────", attributes: [
        .font: UIFont.systemFont(ofSize: 12),
        .foregroundColor: UIColor(white: 0.45, alpha: 1),
    ]) }
}
