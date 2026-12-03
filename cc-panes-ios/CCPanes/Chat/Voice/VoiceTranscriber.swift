import Foundation
import Observation

/// 识别后端事件（已在主线程投递，文字已从系统对象里取出，可跨线程传递）。
enum SpeechEvent: Sendable, Equatable {
    /// 实时识别中的全文（每次是到目前为止的整段，不是增量）。
    case partial(String)
    /// 最终结果（停止后或系统判定说完）。
    case final(String)
    /// 安静结束：没听到说话 / 被取消，不提示。
    case ended
    /// 出错，带给用户看的原因。
    case failed(String)
}

/// 权限 / 可用性检查结果。
enum SpeechAuthorization: Sendable, Equatable {
    case granted
    case speechDenied
    case micDenied
    case restricted
    case unavailable

    /// 拒绝时给用户看的说明；granted 为 nil。
    var message: String? {
        switch self {
        case .granted: nil
        case .speechDenied: "未获得「语音识别」权限。请到「设置 → CC-Panes」中打开「语音识别」后再试。"
        case .micDenied: "未获得「麦克风」权限。请到「设置 → CC-Panes」中打开「麦克风」后再试。"
        case .restricted: "此设备限制了语音识别（屏幕使用时间或描述文件）。"
        case .unavailable: "语音识别当前不可用：可能需要联网，或在系统「设置 → 通用 → 键盘 → 听写」中启用听写。"
        }
    }

    /// 是否值得给「打开设置」按钮（用户可以自己去改）。
    var canOpenSettings: Bool { self == .speechDenied || self == .micDenied }
}

/// 语音识别后端：系统实现见 `SystemSpeechBackend`，测试用假实现。
@MainActor
protocol SpeechBackend: AnyObject {
    func authorize() async -> SpeechAuthorization
    /// 开始录音 + 识别；事件在主线程回调。
    func start(onEvent: @escaping @MainActor @Sendable (SpeechEvent) -> Void) throws
    /// 停止录音，等最终结果（之后仍可能来 `.final`）。
    func finish()
    /// 立即停止并释放（音频会话、识别任务），幂等。
    func cancel()
}

/// 语音转录（输入框麦克风）：点一下开始、再点停止，识别出的文字经 `onCommit` 追加进草稿，不自动发送。
/// 状态机与后端分离，便于用假后端测试；视图只读 `phase` / `partial` / `alert`。
@MainActor @Observable
final class VoiceTranscriber {
    enum Phase: Equatable {
        case idle
        /// 正在请求权限。
        case authorizing
        /// 录音中（`partial` 实时更新）。
        case recording
        /// 已停止录音，等最终结果。
        case finishing
    }

    struct Alert: Equatable {
        var message: String
        var canOpenSettings: Bool
    }

    private(set) var phase: Phase = .idle
    /// 录音中实时识别的文字（尚未写进草稿）。
    private(set) var partial = ""
    var alert: Alert?

    var isActive: Bool { phase != .idle }

    @ObservationIgnored private let backend: SpeechBackend
    @ObservationIgnored private let finishGrace: Duration
    @ObservationIgnored private var onCommit: ((String) -> Void)?
    /// 每次开始 +1；迟到的旧事件 / 超时直接丢弃。
    @ObservationIgnored private var generation = 0

    /// - Parameter finishGrace: 停止后等最终结果的上限，超时就用最后一次的实时结果。
    init(backend: SpeechBackend? = nil, finishGrace: Duration = .milliseconds(1500)) {
        self.backend = backend ?? SystemSpeechBackend()
        self.finishGrace = finishGrace
    }

    /// 麦克风按钮：空闲 → 开始；录音中 → 停止；请求权限 / 收尾中忽略。
    func toggle(onCommit: @escaping (String) -> Void) {
        switch phase {
        case .idle: Task { await start(onCommit: onCommit) }
        case .recording: stop()
        case .authorizing, .finishing: break
        }
    }

    func start(onCommit: @escaping (String) -> Void) async {
        guard phase == .idle else { return }
        generation += 1
        let gen = generation
        phase = .authorizing
        partial = ""
        let auth = await backend.authorize()
        guard gen == generation, phase == .authorizing else { return } // 期间被 cancel
        if let message = auth.message {
            phase = .idle
            alert = Alert(message: message, canOpenSettings: auth.canOpenSettings)
            return
        }
        self.onCommit = onCommit
        do {
            try backend.start { [weak self] event in self?.handle(event, generation: gen) }
            phase = .recording
        } catch {
            backend.cancel()
            self.onCommit = nil
            phase = .idle
            alert = Alert(message: "无法开始录音：\(error.localizedDescription)", canOpenSettings: false)
        }
    }

    /// 停止录音并等最终结果（最多 `finishGrace`），之后把文字交给 `onCommit`。
    func stop() {
        guard phase == .recording else { return }
        phase = .finishing
        backend.finish()
        let gen = generation
        let grace = finishGrace
        Task { [weak self] in
            try? await Task.sleep(for: grace)
            guard let self, gen == self.generation, self.phase == .finishing else { return }
            self.complete(with: self.partial)
        }
    }

    /// 立即结束（视图消失 / 切后台）：已识别的实时文字照样写进草稿，不丢。
    func cancel() {
        switch phase {
        case .idle: return
        case .authorizing:
            generation += 1
            phase = .idle
        case .recording, .finishing:
            complete(with: partial)
        }
    }

    private func handle(_ event: SpeechEvent, generation gen: Int) {
        guard gen == generation, phase == .recording || phase == .finishing else { return }
        switch event {
        case .partial(let text):
            partial = text
        case .final(let text):
            complete(with: text.isEmpty ? partial : text)
        case .ended:
            complete(with: partial)
        case .failed(let message):
            let pending = partial
            complete(with: pending)
            alert = Alert(message: message, canOpenSettings: false)
        }
    }

    /// 收尾：释放后端、提交文字、回空闲。只会执行一次（generation 前移让迟到事件失效）。
    private func complete(with text: String) {
        generation += 1
        backend.cancel()
        let commit = onCommit
        onCommit = nil
        partial = ""
        phase = .idle
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { commit?(trimmed) }
    }
}

/// 识别文字并入草稿：追加在末尾（不覆盖已有内容）；中英文交界才补空格。
enum VoiceDraft {
    static func append(_ text: String, to draft: String) -> String {
        let piece = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !piece.isEmpty else { return draft }
        guard let last = draft.last, let first = piece.first else { return draft + piece }
        if last.isWhitespace || isCJK(last) || isCJK(first) || isClosingPunctuation(first) { return draft + piece }
        return draft + " " + piece
    }

    /// 录音中的实时预览 / 最终结果：接在开始录音前的内容 `base` 后面（每次从 base 重算，不会越叠越长）。
    static func live(_ text: String, after base: String) -> String {
        text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? base : append(text, to: base)
    }

        private static func isCJK(_ c: Character) -> Bool {
        c.unicodeScalars.contains { scalar in
            switch scalar.value {
            case 0x3000...0x303F, 0x3040...0x30FF, 0x3400...0x4DBF, 0x4E00...0x9FFF, 0xF900...0xFAFF, 0xFF00...0xFFEF:
                true
            default:
                false
            }
        }
    }

    private static func isClosingPunctuation(_ c: Character) -> Bool { ".,!?;:)".contains(c) }
}
