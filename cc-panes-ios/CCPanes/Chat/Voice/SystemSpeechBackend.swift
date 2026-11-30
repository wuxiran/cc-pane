import AVFoundation
import Foundation
import Speech

enum SpeechBackendError: LocalizedError {
    case recognizerUnavailable
    case noMicrophone

    var errorDescription: String? {
        switch self {
        case .recognizerUnavailable: "语音识别当前不可用（可能需要联网或在系统设置中启用听写）"
        case .noMicrophone: "没有可用的麦克风输入"
        }
    }
}

/// 系统语音识别：`SFSpeechRecognizer`（zh-CN，不支持则回落当前语言）+ `AVAudioEngine` 麦克风。
/// 支持本机识别时强制本机（`requiresOnDeviceRecognition`），音频不出设备。
/// 系统回调都在后台线程：回调闭包放在 nonisolated 静态函数里构造，取出文字后再切回主线程。
@MainActor
final class SystemSpeechBackend: SpeechBackend {
    private var recognizer: SFSpeechRecognizer?
    private var engine: AVAudioEngine?
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?

    /// 首选简体中文；该语言不可用时回落当前系统语言。
    static func makeRecognizer() -> SFSpeechRecognizer? {
        for locale in [Locale(identifier: "zh-CN"), Locale.current] {
            if let recognizer = SFSpeechRecognizer(locale: locale), recognizer.isAvailable { return recognizer }
        }
        return nil
    }

    func authorize() async -> SpeechAuthorization {
        switch await Self.requestSpeechAuthorization() {
        case .authorized: break
        case .denied: return .speechDenied
        case .restricted: return .restricted
        default: return .speechDenied
        }
        guard await AVAudioApplication.requestRecordPermission() else { return .micDenied }
        return Self.makeRecognizer() == nil ? .unavailable : .granted
    }

    func start(onEvent: @escaping @MainActor @Sendable (SpeechEvent) -> Void) throws {
        cancel()
        guard let recognizer = Self.makeRecognizer() else { throw SpeechBackendError.recognizerUnavailable }

        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.record, mode: .measurement, options: .duckOthers)
        try session.setActive(true, options: .notifyOthersOnDeactivation)

        let request = SFSpeechAudioBufferRecognitionRequest()
        request.shouldReportPartialResults = true
        request.addsPunctuation = true
        if recognizer.supportsOnDeviceRecognition { request.requiresOnDeviceRecognition = true }

        let engine = AVAudioEngine()
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else {
            try? session.setActive(false, options: .notifyOthersOnDeactivation)
            throw SpeechBackendError.noMicrophone
        }
        Self.installTap(on: input, format: format, request: request)
        engine.prepare()
        do {
            try engine.start()
        } catch {
            input.removeTap(onBus: 0)
            try? session.setActive(false, options: .notifyOthersOnDeactivation)
            throw error
        }

        self.recognizer = recognizer
        self.engine = engine
        self.request = request
        task = Self.recognize(recognizer, request: request, onEvent: onEvent)
    }

    func finish() {
        stopAudio()
        request?.endAudio()
    }

    func cancel() {
        stopAudio()
        request?.endAudio()
        task?.cancel()
        task = nil
        request = nil
        recognizer = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    private func stopAudio() {
        guard let engine else { return }
        engine.stop()
        engine.inputNode.removeTap(onBus: 0)
        self.engine = nil
    }

    // MARK: - 后台线程回调（不能继承主 actor 隔离，否则 Swift 6 运行时断言崩溃）

    nonisolated private static func requestSpeechAuthorization() async -> SFSpeechRecognizerAuthorizationStatus {
        await withCheckedContinuation { continuation in
            SFSpeechRecognizer.requestAuthorization { continuation.resume(returning: $0) }
        }
    }

    nonisolated private static func installTap(on node: AVAudioInputNode, format: AVAudioFormat,
                                               request: SFSpeechAudioBufferRecognitionRequest) {
        node.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
            request.append(buffer)
        }
    }

    nonisolated private static func recognize(_ recognizer: SFSpeechRecognizer,
                                              request: SFSpeechAudioBufferRecognitionRequest,
                                              onEvent: @escaping @MainActor @Sendable (SpeechEvent) -> Void)
        -> SFSpeechRecognitionTask {
        recognizer.recognitionTask(with: request) { result, error in
            let event: SpeechEvent
            if let result {
                let text = result.bestTranscription.formattedString
                event = result.isFinal ? .final(text) : .partial(text)
            } else if let error {
                event = Self.event(for: error as NSError)
            } else {
                return
            }
            // 主队列 FIFO，保证 partial / final 顺序
            DispatchQueue.main.async { MainActor.assumeIsolated { onEvent(event) } }
        }
    }

    /// 没听到说话 / 被取消 → 安静结束；其余给出原因。
    nonisolated static func event(for error: NSError) -> SpeechEvent {
        let quietCodes: Set<Int> = [203, 216, 301, 1110]
        if error.domain == "kAFAssistantErrorDomain", quietCodes.contains(error.code) { return .ended }
        if error.domain == NSCocoaErrorDomain, error.code == NSUserCancelledError { return .ended }
        return .failed("语音识别出错：\(error.localizedDescription)")
    }
}
