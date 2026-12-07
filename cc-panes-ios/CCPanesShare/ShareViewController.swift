import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// 分享扩展：其他 App 里「分享 → CC-Panes」把文件 / 照片 / 视频 / 链接 / 文字发到已配对的电脑。
/// 电脑列表与设备令牌读 App 镜像进共享钥匙串的那份（SharedComputerStore / SharedTokenKeychain）。
/// 文件先拷进扩展临时目录，再 `uploadTask(fromFile:)` 流式上传（不整个读进内存，扩展内存上限约 120MB）；
/// 扩展的后台会话需要 App Group（要在开发者后台注册），这里不用：传完才关，结果写进共享钥匙串，App 回前台时并入「发出的」。
final class ShareViewController: UIViewController {
    private let model = ShareModel()

    override func viewDidLoad() {
        super.viewDidLoad()
        model.close = { [weak self] in
            self?.extensionContext?.completeRequest(returningItems: nil)
        }
        let host = UIHostingController(rootView: ShareView(model: model))
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(host.view)
        host.didMove(toParent: self)
        let providers = (extensionContext?.inputItems as? [NSExtensionItem] ?? []).flatMap { $0.attachments ?? [] }
        Task { await model.stage(providers) }
    }
}

@MainActor
@Observable
final class ShareModel {
    struct Staged: Identifiable {
        let id = UUID().uuidString
        var name: String
        var size: Int64
        var url: URL
        var progress: Double = 0
        var done = false
        var error: String?
    }

    var computers: [SharedComputer] = SharedComputerStore.load().filter(\.supportsTransfer)
    var selected: String?
    var staged: [Staged] = []
    var staging = true
    var sending = false
    var message: String?
    var close: () -> Void = {}

    @ObservationIgnored private var uploader: ShareUploader?

    init() {
        selected = computers.first(where: \.online)?.id ?? computers.first?.id
    }

    var allFinished: Bool { !staged.isEmpty && staged.allSatisfy { $0.done || $0.error != nil } }

    func stage(_ providers: [NSItemProvider]) async {
        defer { staging = false }
        let root = FileManager.default.temporaryDirectory.appending(path: "share-outbox", directoryHint: .isDirectory)
        for provider in providers {
            do {
                if let item = try await ShareStaging.stage(provider, into: root) {
                    staged.append(Staged(name: item.lastPathComponent, size: item.fileSize, url: item))
                }
            } catch {
                message = "读取分享内容失败：\(error.localizedDescription)"
            }
        }
        if staged.isEmpty && message == nil { message = "没有可以发送的内容" }
    }

    func send() async {
        guard let computer = computers.first(where: { $0.id == selected }) else { return }
        sending = true
        message = "正在连接 \(computer.name)…"
        let token = computer.tokenAccount.flatMap { SharedTokenKeychain().read(account: $0) }
        if computer.tokenAccount != nil && token == nil {
            message = "读不到这台电脑的令牌：请打开 CC-Panes 让它连上一次再试"
            sending = false
            return
        }
        guard let base = await ShareReachability.firstReachable(computer.addresses, token: token) else {
            message = "连不上 \(computer.name)：确认电脑开着 CC-Panes、和手机在同一网络（或开着 Tailscale）"
            sending = false
            return
        }
        message = nil
        let uploader = ShareUploader { [weak self] tag, event in
            Task { @MainActor in self?.handle(tag, event) }
        }
        self.uploader = uploader
        target = computer
        for item in staged {
            let request = TransferUpload.request(baseURL: base, token: token, fileName: item.name)
            uploader.upload(request, file: item.url, tag: item.id, direct: ShareNetwork.isLocal(base))
        }
    }

    @ObservationIgnored private var target: SharedComputer?

    private func handle(_ tag: String, _ event: ShareUploader.Event) {
        guard let i = staged.firstIndex(where: { $0.id == tag }) else { return }
        switch event {
        case .progress(let value): staged[i].progress = value
        case .finished(let result):
            try? FileManager.default.removeItem(at: staged[i].url.deletingLastPathComponent())
            var sent = SharedSentItem(id: tag, computerId: target?.id ?? "", computerName: target?.name ?? "电脑",
                                      fileName: staged[i].name, size: staged[i].size, date: .now)
            switch result {
            case .success(let record):
                staged[i].done = true
                staged[i].progress = 1
                sent.remotePath = record.path
            case .failure(let error):
                staged[i].error = error.errorDescription
                sent.error = error.errorDescription
            }
            SharedSentStore.append([sent])
        }
        if allFinished, staged.allSatisfy(\.done) {
            Task {
                try? await Task.sleep(for: .seconds(0.8))
                close()
            }
        }
    }
}

struct ShareView: View {
    @Bindable var model: ShareModel

    var body: some View {
        NavigationStack {
            Form {
                if model.computers.isEmpty {
                    Section {
                        Text("还没有可用的电脑。先打开 CC-Panes 配对并连上电脑（电脑端需支持传文件），再回来分享。")
                            .foregroundStyle(.secondary)
                    }
                } else {
                    Section("发到") {
                        Picker("电脑", selection: $model.selected) {
                            ForEach(model.computers) { computer in
                                Text(computer.name + (computer.online ? "" : "（上次离线）")).tag(Optional(computer.id))
                            }
                        }
                        .pickerStyle(.inline)
                        .labelsHidden()
                        .disabled(model.sending)
                    }
                }
                Section {
                    if model.staging { ProgressView("正在读取…") }
                    ForEach(model.staged) { item in
                        VStack(alignment: .leading, spacing: 4) {
                            Text(item.name).lineLimit(2)
                            Text(TransferFormat.size(item.size)).font(.caption).foregroundStyle(.secondary)
                            if let error = item.error {
                                Text(error).font(.caption).foregroundStyle(.red)
                            } else if model.sending {
                                ProgressView(value: item.progress)
                            }
                        }
                    }
                } header: {
                    Text("内容")
                } footer: {
                    if model.sending && !model.allFinished {
                        Text("发送中请别关闭这个页面；大文件可以改在 CC-Panes 的「传输文件」里发，切走也能继续。")
                    }
                }
                if let message = model.message {
                    Section { Text(message).foregroundStyle(.red) }
                }
            }
            .navigationTitle("发到电脑")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(model.sending ? "关闭" : "取消") { model.close() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("发送") { Task { await model.send() } }
                        .disabled(model.sending || model.staging || model.staged.isEmpty || model.selected == nil)
                }
            }
        }
    }
}

/// 把 NSItemProvider 的内容拷进共享目录（每项一个子目录，上传完成后整目录删除）。
@MainActor
enum ShareStaging {
    static func stage(_ provider: NSItemProvider, into root: URL) async throws -> URL? {
        let dir = root.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let types = provider.registeredTypeIdentifiers.compactMap(UTType.init)
        // 文件类内容（图片 / 视频 / PDF / 任意文件）：原文件流式拷贝
        if let type = types.first(where: { $0.conforms(to: .data) && !$0.conforms(to: .url) && !$0.conforms(to: .plainText) })
            ?? types.first(where: { $0.conforms(to: .fileURL) }) {
            let suggested = provider.suggestedName
            return try await withCheckedThrowingContinuation { continuation in
                _ = provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
                    guard let url else {
                        continuation.resume(throwing: error ?? CocoaError(.fileReadUnknown))
                        return
                    }
                    var name = suggested.map(TransferNaming.sanitize) ?? url.lastPathComponent
                    // 照片等常只给「IMG_0001」：补上扩展名，电脑端才认得
                    if (name as NSString).pathExtension.isEmpty,
                       let ext = url.pathExtension.isEmpty ? type.preferredFilenameExtension : url.pathExtension {
                        name += "." + ext
                    }
                    let dest = dir.appending(path: TransferNaming.sanitize(name))
                    do {
                        try FileManager.default.copyItem(at: url, to: dest)
                        continuation.resume(returning: dest)
                    } catch {
                        continuation.resume(throwing: error)
                    }
                }
            }
        }
        // 链接 / 文字：写成 .txt
        if types.contains(where: { $0.conforms(to: .url) }) {
            let item = try await provider.loadItem(forTypeIdentifier: UTType.url.identifier)
            let text = (item as? URL)?.absoluteString ?? (item as? String) ?? ""
            return try writeText(text, name: "分享的链接.txt", in: dir)
        }
        if types.contains(where: { $0.conforms(to: .plainText) }) {
            let item = try await provider.loadItem(forTypeIdentifier: UTType.plainText.identifier)
            let text = (item as? String) ?? (item as? Data).flatMap { String(data: $0, encoding: .utf8) } ?? ""
            return try writeText(text, name: "分享的文字.txt", in: dir)
        }
        try? FileManager.default.removeItem(at: dir)
        return nil
    }

    private static func writeText(_ text: String, name: String, in dir: URL) throws -> URL? {
        guard !text.isEmpty else { return nil }
        let dest = dir.appending(path: name)
        try Data(text.utf8).write(to: dest)
        return dest
    }
}

/// 依次试电脑的地址，第一个能鉴权通过的就用（局域网地址不走代理）。
enum ShareReachability {
    static func firstReachable(_ addresses: [String], token: String?) async -> URL? {
        for raw in addresses {
            guard let url = URL(string: raw) else { continue }
            var request = URLRequest(url: url.appending(path: "/api/auth/status"))
            request.timeoutInterval = 4
            if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
            let config = URLSessionConfiguration.ephemeral
            config.timeoutIntervalForRequest = 4
            if ShareNetwork.isLocal(url) {
                config.connectionProxyDictionary = ["HTTPEnable": false, "HTTPSEnable": false, "SOCKSEnable": false]
            }
            let session = URLSession(configuration: config)
            defer { session.finishTasksAndInvalidate() }
            if let (_, response) = try? await session.data(for: request),
               let status = (response as? HTTPURLResponse)?.statusCode, (200..<300).contains(status) {
                return url
            }
        }
        return nil
    }
}

enum ShareNetwork {
    static func isLocal(_ url: URL) -> Bool {
        guard let host = url.host()?.lowercased() else { return false }
        if host == "localhost" || host.hasSuffix(".local") || host == "::1" { return true }
        let parts = host.split(separator: ".").compactMap { Int($0) }
        guard parts.count == 4 else { return false }
        switch (parts[0], parts[1]) {
        case (127, _), (10, _), (192, 168), (169, 254), (172, 16...31), (100, 64...127): return true
        default: return false
        }
    }
}

/// 扩展里的上传：前台会话（局域网 / Tailscale 不走代理），流式读文件。
final class ShareUploader: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    enum Event: Sendable {
        case progress(Double)
        case finished(Result<TransferRecord, TransferUpload.UploadError>)
    }

    private let onEvent: @Sendable (String, Event) -> Void
    private let lock = NSLock()
    private var bodies: [Int: Data] = [:]
    private lazy var direct = makeSession(direct: true)
    private lazy var proxied = makeSession(direct: false)

    init(onEvent: @escaping @Sendable (String, Event) -> Void) {
        self.onEvent = onEvent
    }

    private func makeSession(direct: Bool) -> URLSession {
        let config = URLSessionConfiguration.default
        config.timeoutIntervalForRequest = 120
        if direct { config.connectionProxyDictionary = ["HTTPEnable": false, "HTTPSEnable": false, "SOCKSEnable": false] }
        return URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }

    func upload(_ request: URLRequest, file: URL, tag: String, direct: Bool) {
        let task = (direct ? self.direct : proxied).uploadTask(with: request, fromFile: file)
        task.taskDescription = tag
        task.resume()
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didSendBodyData bytesSent: Int64,
                    totalBytesSent: Int64, totalBytesExpectedToSend: Int64) {
        guard let tag = task.taskDescription, totalBytesExpectedToSend > 0 else { return }
        onEvent(tag, .progress(Double(totalBytesSent) / Double(totalBytesExpectedToSend)))
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        let key = ObjectIdentifier(dataTask).hashValue
        lock.withLock { bodies[key, default: Data()].append(data) }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        let key = ObjectIdentifier(task).hashValue
        let body = lock.withLock { bodies.removeValue(forKey: key) } ?? Data()
        guard let tag = task.taskDescription else { return }
        if let error {
            onEvent(tag, .finished(.failure(.network(error.localizedDescription))))
        } else {
            onEvent(tag, .finished(TransferUpload.parse(status: (task.response as? HTTPURLResponse)?.statusCode ?? 0, data: body)))
        }
    }
}

private extension URL {
    var fileSize: Int64 {
        ((try? FileManager.default.attributesOfItem(atPath: path)[.size]) as? NSNumber)?.int64Value ?? 0
    }
}
