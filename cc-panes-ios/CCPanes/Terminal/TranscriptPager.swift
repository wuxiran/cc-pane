import UIKit

/// GET /api/agent-transcript 的一条消息（Claude / Codex 对话记录，扁平化）。
struct TranscriptMessage: Decodable, Sendable, Equatable {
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

/// 阅读排版「往上划到顶自动加载更早的对话」：从电脑读 Claude / Codex 的对话记录，一页一页往前取，
/// 接在终端画面上方。只在手机上翻，不给程序发任何按键（电脑上的画面不受影响）。
/// 全屏程序（新版 Claude Code）终端里只有当前一屏，更早的对话只在对话记录里。
@MainActor
final class TranscriptPager {
    enum Status: Equatable {
        /// 还有更早的，往上划会继续加载
        case more
        case loading
        /// 已经到对话开头
        case end
        /// 加载不了（原因给用户看）；顶部退回终端输出的「加载更早的输出」
        case unavailable(String)
    }

    static let pageSize = 30

    private(set) var status: Status = .more {
        didSet { if status != oldValue { onStatus?(status) } }
    }
    var onStatus: ((Status) -> Void)?
    /// 新取到的一页（时间正序），由列表接到已有对话的上方。
    var onPrepend: (([ReflowLine]) -> Void)?
    /// 复制用的会话信息（CLI、续接 id、目录），由终端页随启动记录补齐后更新。
    var meta = SessionShareMeta()

    private let api: APIClient
    private var before: String?
    private var loadedAny = false
    private var nextId = -1

    init(api: APIClient) {
        self.api = api
    }

    func loadEarlier() async {
        guard status == .more else { return }
        // CLI 还没从启动记录补上：先不下结论，下次（补齐后 / 再划到顶）再试
        guard let cli = meta.cliTool else { return }
        guard cli == "claude" || cli == "codex" else {
            status = .unavailable("这个会话没有对话记录可加载")
            return
        }
        guard let resumeId = SessionShare.shareableResumeId(meta.resumeId) else {
            // 续接 id 可能还在按启动记录补，稍后再试
            return
        }
        status = .loading
        do {
            let page = try await api.agentTranscript(cliTool: cli, resumeId: resumeId, cwd: meta.cwd,
                                                     limit: Self.pageSize, before: before)
            if let code = page.errorCode {
                status = .unavailable(code == "notFound" ? "电脑上找不到这个会话的对话记录" : (page.errorMessage ?? "对话记录读取失败"))
                return
            }
            let rows = renderRows(page.messages, first: !loadedAny)
            loadedAny = true
            before = page.nextBeforeMessageId
            if !rows.isEmpty { onPrepend?(rows) }
            status = page.hasEarlier == true && before != nil ? .more : .end
        } catch APIError.http(404, _) {
            status = .unavailable("电脑端版本太旧，更新后才能在这里看更早的对话")
        } catch {
            status = .more
        }
    }

    /// 消息 → 列表行。你的输入用青色「›」，回复正常显示，工具调用压成一行灰字，推理不显示。
    /// 第一页末尾加一条分隔线：下面是终端当前画面（与最近几条对话可能重复）。
    private func renderRows(_ messages: [TranscriptMessage], first: Bool) -> [ReflowLine] {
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
        if first {
            add(TranscriptRender.divider)
        }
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
