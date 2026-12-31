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
///
/// 每一种「这次没取到」都要落到用户看得见的状态（`.failed` 带原因、可点重试）：
/// 以前网络错误 / 会话信息不全都悄悄退回初始的「下拉加载」，点了、拉了都没有任何反应。
@MainActor
final class TranscriptPager {
    enum Status: Equatable {
        /// 还没取过（会话信息可能还没齐）：点 / 下拉会去取
        case idle
        /// 还有更早的，下拉继续加载
        case more
        case loading
        /// 已经到对话开头
        case end
        /// 这次没取到（网络、电脑出错、还没拿到对话 id）：原因给用户看，点一下重试
        case failed(String)
        /// 加载不了（不是 Claude / Codex、电脑端太旧）
        case unavailable(String)

        var isFailure: Bool { if case .failed = self { true } else { false } }

        /// 点顶部胶囊 / 下拉时是否该去取。
        var actionable: Bool {
            switch self {
            case .idle, .more, .failed: true
            case .loading, .end, .unavailable: false
            }
        }
    }

    /// 一次取多少条（最新一页 / 往前一页）。
    static let pageSize = 100

    private(set) var status: Status = .idle {
        didSet { if status != oldValue { onStatus?(status) } }
    }
    var onStatus: ((Status) -> Void)?
    /// 整段对话（时间正序）重新给出：首次显示缓存、与电脑合并出新消息后。
    var onReplace: (([ReflowLine]) -> Void)?
    /// 更早的一页（时间正序），接到已有对话上方。
    var onPrepend: (([ReflowLine]) -> Void)?
    /// 会话信息（CLI、续接 id、目录），由终端页随启动记录补齐后更新（用 `update(meta:)` 合并，不丢自己补到的）。
    private(set) var meta = SessionShareMeta()

    private let api: APIClient
    private let store: TranscriptStore
    /// 终端的 PTY 会话 id：会话信息不全时按它查启动记录（CLI 刚启动时续接 id 由钩子稍后写入）。
    private let ptySessionId: String?
    private var key: String?
    private var cache = TranscriptCache(messages: [], before: nil, hasEarlier: false)
    /// 已拿到最新一页（或缓存）：之后下拉走「往前翻」。
    private var started = false
    /// 自动加载（打开页面 / 会话信息补齐时）只发一次请求；失败后靠用户点「重试」。
    private var autoTried = false
    private var busy = false
    /// 上次补取最新记录的时刻（限频）。
    private var refreshedAt: Date?
    static let refreshInterval: TimeInterval = 4
    /// 新增的超过一页时，最多连续往前取这么多页去接上缓存（再多就从最新一页重来）。
    static let maxCatchUpPages = 5
    private var nextId = -1

    init(api: APIClient, store: TranscriptStore = .shared, ptySessionId: String? = nil) {
        self.api = api
        self.store = store
        self.ptySessionId = ptySessionId
    }

    /// 合并新的会话信息：新值有的字段为准，没有的保留已知的（自己查启动记录补到的不被冲掉）。
    func update(meta next: SessionShareMeta) {
        meta = next.filling(meta)
    }

    /// 点顶部胶囊 / 下拉 / 划到顶：没取过（或上次失败）就取最新一页，取过了就往前翻一页。
    func requestEarlier() async {
        guard status.actionable else { return }
        if started { await loadEarlier() } else { await start(userInitiated: true) }
    }

    /// 取最新一页（先显示缓存，再与电脑合并）。自动调用（`userInitiated == false`）只在会话信息齐了时发一次请求；
    /// 用户点的会先按 PTY 查一次启动记录补会话信息，仍然不齐就把原因显示出来。
    func start(userInitiated: Bool = false) async {
        guard !started, !busy else { return }
        if !userInitiated, autoTried { return }
        busy = true
        defer { busy = false }
        var target = resolveTarget()
        if case .missing = target, userInitiated, let pty = ptySessionId {
            status = .loading
            if let record = try? await api.launchRecord(ptySessionId: pty) { meta = meta.filled(from: record) }
            target = resolveTarget()
        }
        let cli: String, resumeId: String
        switch target {
        case .unsupported:
            status = .unavailable("这个会话没有对话记录可加载")
            return
        case .missing(let reason):
            // 自动调用时信息还没齐：保持初始状态，等终端页补齐后再来
            status = userInitiated ? .failed(reason) : .idle
            return
        case .ready(let c, let r):
            cli = c
            resumeId = r
        }
        autoTried = true
        let key = TranscriptStore.key(cli: cli, resumeId: resumeId)
        self.key = key
        if let cached = store.load(key), !cached.messages.isEmpty {
            cache = cached
            started = true
            onReplace?(render(cache.messages, divider: true))
            status = cacheStatus
        } else {
            status = .loading
        }
        do {
            let page = try await fetchLatest(cli: cli, resumeId: resumeId)
            if let code = page.errorCode {
                // 有缓存就先看缓存（下拉照常从缓存往前翻）；没有就把原因显示出来，可点重试
                if cache.messages.isEmpty { status = Self.failure(code, page.errorMessage) }
                return
            }
            if cache.mergeLatest(page.messages, pageHasEarlier: page.hasEarlier == true,
                                 pageBefore: page.nextBeforeMessageId) {
                store.save(key, cache)
                onReplace?(render(cache.messages, divider: true))
            }
            started = true
            status = cacheStatus
        } catch APIError.http(404, _) {
            if cache.messages.isEmpty { status = .unavailable("电脑端版本太旧，更新后才能在这里看更早的对话") }
        } catch {
            if cache.messages.isEmpty { status = .failed(Self.describe(error)) }
        }
    }

    /// 页面开着时补上新出的对话。全屏程序的终端只有当前一屏，打开页面之后滚出屏幕的内容只在记录里有，
    /// 不补就会在「终端当前画面」上方缺一段。用户往上翻时调用，几秒内只取一次；失败不改状态，下次再翻时重试。
    func refreshLatest(now: Date = .now) async {
        guard started, !busy, case .ready(let cli, let resumeId) = resolveTarget() else { return }
        guard TranscriptStore.key(cli: cli, resumeId: resumeId) == key else {
            // 同一个终端里换了对话（/clear 等）：按新对话重来
            cache = TranscriptCache(messages: [], before: nil, hasEarlier: false)
            started = false
            autoTried = false
            onReplace?([])
            await start()
            return
        }
        if let last = refreshedAt, now.timeIntervalSince(last) < Self.refreshInterval { return }
        busy = true
        refreshedAt = now
        defer { busy = false }
        guard let page = try? await fetchLatest(cli: cli, resumeId: resumeId),
              page.errorCode == nil, let key,
              cache.mergeLatest(page.messages, pageHasEarlier: page.hasEarlier == true,
                                pageBefore: page.nextBeforeMessageId) else { return }
        store.save(key, cache)
        onReplace?(render(cache.messages, divider: true))
        status = cacheStatus
    }

    /// 最新的一段：和缓存接不上就继续往前取，直到接上、到头或取满 `maxCatchUpPages` 页。
    /// 中途失败整个抛出，缓存原样留着，下次再补（只拿到一半就合并会把旧的全换掉）。
    private func fetchLatest(cli: String, resumeId: String) async throws -> TranscriptPage {
        var latest = try await api.agentTranscript(cliTool: cli, resumeId: resumeId, cwd: meta.cwd,
                                                   limit: Self.pageSize, before: nil)
        var pages = 1
        while latest.errorCode == nil, !cache.touches(latest.messages), latest.hasEarlier == true,
              let before = latest.nextBeforeMessageId, pages < Self.maxCatchUpPages {
            let older = try await api.agentTranscript(cliTool: cli, resumeId: resumeId, cwd: meta.cwd,
                                                      limit: Self.pageSize, before: before)
            // 记录刚被压缩 / 改写，接不上了：按已取到的重来
            if older.errorCode != nil || older.messages.isEmpty { break }
            let known = Set(latest.messages.map(\.id))
            latest.messages = older.messages.filter { !known.contains($0.id) } + latest.messages
            latest.hasEarlier = older.hasEarlier
            latest.nextBeforeMessageId = older.nextBeforeMessageId
            pages += 1
        }
        return latest
    }

    /// 往前翻：从缓存最早一条接着往前取一页。
    func loadEarlier() async {
        if !started { await start(userInitiated: true); return }
        guard status == .more || status.isFailure, !busy, let key,
              let before = cache.before, case .ready(let cli, let resumeId) = resolveTarget() else { return }
        busy = true
        status = .loading
        var restart = false
        do {
            let page = try await api.agentTranscript(cliTool: cli, resumeId: resumeId, cwd: meta.cwd,
                                                     limit: Self.pageSize, before: before)
            if page.errorCode == "cursorExpired" {
                // 电脑上的记录变了（被压缩 / 改写），缓存的游标对不上：丢掉缓存重新取最新一页
                cache = TranscriptCache(messages: [], before: nil, hasEarlier: false)
                store.save(key, cache)
                onReplace?([])
                started = false
                restart = true
            } else if let code = page.errorCode {
                status = Self.failure(code, page.errorMessage)
            } else {
                let older = cache.prependEarlier(page.messages, hasEarlier: page.hasEarlier == true,
                                                 before: page.nextBeforeMessageId)
                store.save(key, cache)
                if !older.isEmpty { onPrepend?(render(older, divider: false)) }
                status = cacheStatus
            }
        } catch {
            status = .failed(Self.describe(error))
        }
        busy = false
        if restart { await start(userInitiated: true) }
    }

    private var cacheStatus: Status { cache.hasEarlier && cache.before != nil ? .more : .end }

    enum Target: Equatable {
        case ready(cli: String, resumeId: String)
        /// 不是 Claude / Codex
        case unsupported
        /// 还缺信息（原因给用户看）
        case missing(String)
    }

    /// 能加载的会话：已知是 Claude / Codex 且续接 id 齐了。
    func resolveTarget() -> Target {
        guard let cli = meta.cliTool else { return .missing("还不知道这个会话用的是哪个 CLI，稍后再试") }
        guard cli == "claude" || cli == "codex" else { return .unsupported }
        guard let resumeId = SessionShare.shareableResumeId(meta.resumeId) else {
            return .missing("还没拿到这个会话的对话 id（CLI 刚启动时要等它发出第一条消息），稍后再试")
        }
        return .ready(cli: cli, resumeId: resumeId)
    }

    static func failure(_ code: String, _ message: String?) -> Status {
        switch code {
        case "notFound": .failed("电脑上没找到这个会话的对话记录（刚开的会话要等发出第一条消息）")
        case "unsupportedCli": .unavailable("这个会话没有对话记录可加载")
        default: .failed(message.flatMap { $0.isEmpty ? nil : $0 } ?? "对话记录读取失败")
        }
    }

    static func describe(_ error: Error) -> String {
        if let api = error as? APIError, case .network = api { return "连不上电脑，检查网络后再试" }
        return (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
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
    /// Claude Code 压缩上下文后，以「用户消息」写进记录的英文摘要的开头。不是用户说的话，也不铺开全文。
    static let compactSummaryPrefix = "This session is being continued from a previous conversation that ran out of context"

    static func text(_ message: TranscriptMessage) -> NSAttributedString? {
        let body = message.text.trimmingCharacters(in: .whitespacesAndNewlines)
        switch message.role {
        case "user":
            guard !body.isEmpty else { return nil }
            if body.hasPrefix(compactSummaryPrefix) { return note("────── 上下文已压缩 ──────") }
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

    static var divider: NSAttributedString { note("────── 以下是终端当前画面 ──────") }

    private static func note(_ text: String) -> NSAttributedString {
        NSAttributedString(string: text, attributes: [
            .font: UIFont.systemFont(ofSize: 12),
            .foregroundColor: UIColor(white: 0.45, alpha: 1),
        ])
    }
}
