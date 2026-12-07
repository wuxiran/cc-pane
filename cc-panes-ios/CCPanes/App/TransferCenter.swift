import Foundation
import Observation
import os

/// 手机本地的一条传输（收到的 / 发出的）。
struct LocalTransfer: Codable, Identifiable, Equatable, Sendable {
    enum Kind: String, Codable, Sendable { case received, sent }
    enum State: Codable, Equatable, Sendable {
        case running
        case done
        case failed(String)
        /// 电脑端记录已过期 / 源文件已不在（410）。
        case expired
    }

    /// 收到的 = 服务端传输 id；发出的 = 本地 id（服务端 id 记在 `remoteId`）。
    var id: String
    var kind: Kind
    var computerId: String
    var computerName: String
    var fileName: String
    var size: Int64
    var note: String?
    var senderLabel: String?
    /// 收到的：电脑上的源文件；发出的：电脑上的保存位置。
    var remotePath: String?
    var remoteId: String?
    /// 收到的文件：相对 Documents 的路径。
    var localPath: String?
    /// 发出的：待上传副本的绝对路径（完成后删除）。
    var stagedPath: String?
    var state: State
    var progress: Double = 0
    var date: Date
    /// 收到后用户还没在「传输」页看过（角标）。
    var seen = false
    /// 已向电脑确认收到。
    var acked = false
}

/// 交给后台 URLSession 的任务标签（taskDescription，JSON）：进程被系统杀掉后重建会话仍能认出任务。
struct TransferTaskTag: Codable, Equatable, Sendable {
    enum Kind: String, Codable, Sendable { case download, upload }
    var kind: Kind
    var id: String
    var computerId: String
    /// 下载：收件箱子目录名；上传：nil。
    var folder: String?
    var fileName: String

    var encoded: String { (try? JSONEncoder().encode(self)).flatMap { String(data: $0, encoding: .utf8) } ?? "" }

    init(kind: Kind, id: String, computerId: String, folder: String? = nil, fileName: String) {
        self.kind = kind
        self.id = id
        self.computerId = computerId
        self.folder = folder
        self.fileName = fileName
    }

    init?(_ description: String?) {
        guard let data = description?.data(using: .utf8),
              let tag = try? JSONDecoder().decode(TransferTaskTag.self, from: data) else { return nil }
        self = tag
    }
}

/// 下载 / 上传的执行者：真机走后台 URLSession，单测注入记录器。
@MainActor
protocol TransferTransport: AnyObject {
    func download(_ request: URLRequest, tag: TransferTaskTag, expectedBytes: Int64)
    func upload(_ request: URLRequest, fromFile: URL, tag: TransferTaskTag)
    /// 正在跑的任务 id（启动时对账：记录是 running 但任务已不在 → 失败）。
    func activeTaskIds() async -> Set<String>
}

/// 一台可拉取的电脑。
struct TransferTarget {
    var computerId: String
    var name: String
    var api: APIClient
}

/// 传输中心：收件箱轮询 + 自动下载 + 确认 + 发送，状态落盘（Application Support/transfers/state.json）。
@MainActor
@Observable
final class TransferCenter {
    static let shared = TransferCenter()

    private(set) var items: [LocalTransfer] = []
    /// 电脑端版本太旧（列表接口 404）的电脑。
    private(set) var unsupported: Set<String> = []
    /// 点了「收到文件」通知：首页据此打开「传输」页。
    var openRequested = false

    @ObservationIgnored private let storeURL: URL
    @ObservationIgnored let documents: URL
    @ObservationIgnored private var transport: TransferTransport?
    @ObservationIgnored private var clients: [String: APIClient] = [:]
    @ObservationIgnored private var polling = false
    @ObservationIgnored private var reconciled = false
    @ObservationIgnored weak var hub: ConnectionHub?
    @ObservationIgnored private let log = Logger(subsystem: "com.ccpanes", category: "transfer")

    nonisolated static let inboxFolderName = "CC-Panes 收件箱"

    init(storeURL: URL? = nil, documents: URL? = nil, transport: TransferTransport? = nil) {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        self.storeURL = storeURL ?? support.appending(path: "transfers/state.json")
        self.documents = documents ?? FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        self.transport = transport
        items = Self.load(self.storeURL)
    }

    private var liveTransport: TransferTransport {
        if let transport { return transport }
        let made = BackgroundTransferTransport.shared
        transport = made
        return made
    }

    // MARK: - 派生

    var received: [LocalTransfer] { items.filter { $0.kind == .received }.sorted { $0.date > $1.date } }
    var sent: [LocalTransfer] { items.filter { $0.kind == .sent }.sorted { $0.date > $1.date } }
    var unseenCount: Int { items.filter { $0.kind == .received && !$0.seen && $0.state == .done }.count }

    var inboxRoot: URL { documents.appending(path: Self.inboxFolderName, directoryHint: .isDirectory) }

    func localURL(_ item: LocalTransfer) -> URL? {
        guard let path = item.localPath else { return nil }
        let url = documents.appending(path: path)
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }

    func markAllSeen() {
        guard items.contains(where: { $0.kind == .received && !$0.seen }) else { return }
        for i in items.indices where items[i].kind == .received { items[i].seen = true }
        save()
    }

    // MARK: - 轮询

    /// 启动 / 回前台：重建后台会话（接住系统代为完成的任务），对账中断的任务。
    func activate() async {
        mergeSharedSent()
        guard !reconciled else { return }
        reconciled = true
        let active = await liveTransport.activeTaskIds()
        var changed = false
        for i in items.indices where items[i].state == .running && !active.contains(items[i].id) {
            items[i].state = .failed("传输被中断，点「重试」")
            changed = true
        }
        if changed { save() }
    }

    func poll(_ hub: ConnectionHub) async {
        self.hub = hub
        let targets = hub.links.compactMap { link -> TransferTarget? in
            guard link.status.isOnline, let api = link.api, !DemoMode.isDemo(api.baseURL) else { return nil }
            return TransferTarget(computerId: link.id, name: hub.name(link.id), api: api)
        }
        await poll(targets)
        SharedMirror.live.sync(computers: hub.computers, names: hub.names,
                               online: Set(targets.map(\.computerId)), unsupported: unsupported)
    }

    /// 拉每台电脑的收件箱：新的自动下载，下完没确认成功的补确认。
    func poll(_ targets: [TransferTarget]) async {
        guard !polling else { return }
        polling = true
        defer { polling = false }
        mergeSharedSent()
        for target in targets {
            clients[target.computerId] = target.api
            let remote: [TransferRecord]
            do {
                remote = try await target.api.transfers()
                unsupported.remove(target.computerId)
            } catch {
                if InboxPlanner.isUnsupported(error) { unsupported.insert(target.computerId) }
                continue
            }
            let now = Int64(Date().timeIntervalSince1970 * 1000)
            for record in InboxPlanner.toDownload(remote, known: Set(items.map(\.id)), nowMs: now) {
                startDownload(record, target: target)
            }
            await flushAcks(computerId: target.computerId)
        }
    }

    func pushReceived() {
        guard let hub else { return }
        Task { await poll(hub) }
    }

    private func startDownload(_ record: TransferRecord, target: TransferTarget) {
        let folder = InboxPlanner.folderName(target.name)
        let tag = TransferTaskTag(kind: .download, id: record.id, computerId: target.computerId,
                                  folder: folder, fileName: record.fileName)
        items.append(LocalTransfer(id: record.id, kind: .received, computerId: target.computerId,
                                   computerName: target.name, fileName: TransferNaming.sanitize(record.fileName),
                                   size: record.size, note: record.note, senderLabel: record.senderLabel,
                                   remotePath: record.path, state: .running,
                                   date: Date(timeIntervalSince1970: TimeInterval(record.createdAt) / 1000)))
        save()
        liveTransport.download(target.api.transferContentRequest(record.id), tag: tag, expectedBytes: record.size)
    }

    private func flushAcks(computerId: String) async {
        guard let api = clients[computerId] else { return }
        for item in items where item.kind == .received && item.computerId == computerId && item.state == .done && !item.acked {
            do {
                try await api.ackTransfer(item.id)
                update(item.id) { $0.acked = true }
            } catch {
                log.notice("ack failed: \(LogRedaction.describe(error), privacy: .public)")
            }
        }
    }

    // MARK: - 发送

    enum SendError: LocalizedError {
        case offline, unsupported, tooLarge, unreadable(String)
        var errorDescription: String? {
            switch self {
            case .offline: "这台电脑当前不在线"
            case .unsupported: TransferUpload.UploadError.unsupported.errorDescription
            case .tooLarge: TransferUpload.UploadError.tooLarge.errorDescription
            case .unreadable(let m): "读取文件失败：\(m)"
            }
        }
    }

    /// 把手机上的文件发到电脑。`source` 会被拷进待发目录（安全作用域 URL 由调用方负责开关），上传走后台会话。
    func send(file source: URL, fileName: String? = nil, to computerId: String) throws {
        guard let api = clients[computerId] ?? hub?.client(for: computerId)?.0 else { throw SendError.offline }
        if unsupported.contains(computerId) { throw SendError.unsupported }
        let name = TransferNaming.sanitize(fileName ?? source.lastPathComponent)
        let id = UUID().uuidString
        let staged = outboxDirectory.appending(path: id, directoryHint: .isDirectory)
        let file = staged.appending(path: name)
        let size: Int64
        do {
            try FileManager.default.createDirectory(at: staged, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: source, to: file)
            size = (try FileManager.default.attributesOfItem(atPath: file.path)[.size] as? NSNumber)?.int64Value ?? 0
        } catch {
            try? FileManager.default.removeItem(at: staged)
            throw SendError.unreadable(error.localizedDescription)
        }
        guard size <= TransferUpload.maxBytes else {
            try? FileManager.default.removeItem(at: staged)
            throw SendError.tooLarge
        }
        items.append(LocalTransfer(id: id, kind: .sent, computerId: computerId,
                                   computerName: hub?.name(computerId) ?? "电脑", fileName: name, size: size,
                                   stagedPath: file.path, state: .running, date: .now, seen: true))
        save()
        liveTransport.upload(api.transferUploadRequest(fileName: name), fromFile: file,
                             tag: TransferTaskTag(kind: .upload, id: id, computerId: computerId, fileName: name))
    }

    var outboxDirectory: URL {
        storeURL.deletingLastPathComponent().appending(path: "outbox", directoryHint: .isDirectory)
    }

    /// 分享扩展发出的条目并进「发出的」（扩展等传完才关，记录的都是最终结果）。
    func mergeSharedSent(_ store: any SharedBlobStore = KeychainBlobStore()) {
        let shared = SharedSentStore.drain(store)
        guard !shared.isEmpty else { return }
        for item in shared where !items.contains(where: { $0.id == item.id }) {
            items.append(LocalTransfer(id: item.id, kind: .sent, computerId: item.computerId,
                                       computerName: item.computerName, fileName: item.fileName, size: item.size,
                                       remotePath: item.remotePath, state: item.error.map { .failed($0) } ?? .done,
                                       progress: 1, date: item.date, seen: true))
        }
        save()
    }

    // MARK: - 完成回调（后台会话代理 → 主线程）

    enum DownloadOutcome: Equatable {
        case saved(relativePath: String)
        case http(Int)
        case failed(String)
    }

    func downloadFinished(_ id: String, _ outcome: DownloadOutcome) {
        switch outcome {
        case .saved(let path):
            update(id) {
                $0.localPath = path
                $0.state = .done
                $0.progress = 1
                $0.fileName = (path as NSString).lastPathComponent
            }
            if let computerId = items.first(where: { $0.id == id })?.computerId {
                Task { await flushAcks(computerId: computerId) }
            }
        case .http(let status) where status == 404 || status == 410:
            update(id) { $0.state = .expired }
        case .http(let status):
            update(id) { $0.state = .failed("HTTP \(status)") }
        case .failed(let message):
            update(id) { if $0.state == .running { $0.state = .failed(message) } }
        }
    }

    func uploadFinished(_ id: String, _ result: Result<TransferRecord, TransferUpload.UploadError>) {
        mergeSharedSent()
        guard let item = items.first(where: { $0.id == id }) else { return }
        if let staged = item.stagedPath { try? FileManager.default.removeItem(at: URL(fileURLWithPath: staged).deletingLastPathComponent()) }
        switch result {
        case .success(let record):
            update(id) {
                $0.state = .done
                $0.progress = 1
                $0.remoteId = record.id
                $0.remotePath = record.path
                $0.stagedPath = nil
            }
        case .failure(let error):
            if error == .unsupported { unsupported.insert(item.computerId) }
            update(id) {
                $0.state = .failed(error.errorDescription ?? "发送失败")
                $0.stagedPath = nil
            }
        }
    }

    func progressed(_ id: String, _ fraction: Double) {
        guard let i = items.firstIndex(where: { $0.id == id }), items[i].state == .running,
              abs(items[i].progress - fraction) >= 0.01 || fraction >= 1 else { return }
        items[i].progress = fraction // 进度不落盘
    }

    // MARK: - 用户操作

    /// 删掉本地副本与记录（已确认的不会再下载）。
    func remove(_ id: String) {
        guard let item = items.first(where: { $0.id == id }) else { return }
        if let url = localURL(item) { try? FileManager.default.removeItem(at: url) }
        items.removeAll { $0.id == id }
        save()
    }

    /// 失败的下载：删掉记录，下一轮轮询重新下载（电脑端还没过期的话）。
    func retry(_ id: String) {
        items.removeAll { $0.id == id && $0.kind == .received }
        save()
        if let hub { Task { await poll(hub) } }
    }

    private func update(_ id: String, _ change: (inout LocalTransfer) -> Void) {
        guard let i = items.firstIndex(where: { $0.id == id }) else { return }
        change(&items[i])
        save()
    }

    // MARK: - 持久化

    private static func load(_ url: URL) -> [LocalTransfer] {
        guard let data = try? Data(contentsOf: url) else { return [] }
        return (try? JSONDecoder().decode([LocalTransfer].self, from: data)) ?? []
    }

    private func save() {
        do {
            try FileManager.default.createDirectory(at: storeURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try JSONEncoder().encode(items).write(to: storeURL, options: .atomic)
        } catch {
            log.error("save transfers failed: \(LogRedaction.describe(error), privacy: .public)")
        }
    }

    /// 下载完成落盘：`Documents/CC-Panes 收件箱/<电脑>/<文件名>`（重名加后缀）。返回相对 Documents 的路径。
    nonisolated static func place(_ location: URL, documents: URL, folder: String, fileName: String) throws -> String {
        let dir = documents.appending(path: inboxFolderName, directoryHint: .isDirectory)
            .appending(path: folder, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let dest = TransferNaming.uniqueURL(in: dir, for: fileName)
        try FileManager.default.moveItem(at: location, to: dest)
        return "\(inboxFolderName)/\(folder)/\(dest.lastPathComponent)"
    }
}

// MARK: - 后台 URLSession

/// 真机传输：两个后台会话（局域网 / Tailscale 直连不走代理；其他尊重系统代理）。
final class BackgroundTransferTransport: NSObject, URLSessionDownloadDelegate, URLSessionDataDelegate, @unchecked Sendable {
    @MainActor static let shared = BackgroundTransferTransport()

    static var baseId: String { Bundle.main.bundleIdentifier ?? "com.ccpanes.ios" }
    static var directId: String { baseId + ".transfers.direct" }
    static var proxiedId: String { baseId + ".transfers" }

    private let lock = NSLock()
    private var sessions: [String: URLSession] = [:]
    private var responses: [String: Data] = [:]
    private var completions: [String: @Sendable () -> Void] = [:]
    private let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]

    fileprivate func session(_ identifier: String) -> URLSession {
        lock.withLock {
            if let existing = sessions[identifier] { return existing }
            let config = URLSessionConfiguration.background(withIdentifier: identifier)
            config.sessionSendsLaunchEvents = true
            config.isDiscretionary = false
            config.httpCookieStorage = .shared
            if identifier == Self.directId {
                config.connectionProxyDictionary = ["HTTPEnable": false, "HTTPSEnable": false, "SOCKSEnable": false]
            }
            let made = URLSession(configuration: config, delegate: self, delegateQueue: nil)
            sessions[identifier] = made
            return made
        }
    }

    fileprivate func session(for url: URL?) -> URLSession {
        session(url.map(DirectRoute.isLocal) == true ? Self.directId : Self.proxiedId)
    }


    /// AppDelegate：系统在后台完成了某个会话的任务，把 App 拉起来交结果。
    func handleEvents(identifier: String, completion: @escaping @Sendable () -> Void) {
        lock.withLock { completions[identifier] = completion }
        _ = session(identifier) // 重建会话，代理随即收到积压的回调
    }

    // MARK: Delegate

    private func key(_ session: URLSession, _ task: URLSessionTask) -> String {
        "\(session.configuration.identifier ?? "")#\(task.taskIdentifier)"
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        guard let tag = TransferTaskTag(downloadTask.taskDescription) else { return }
        let status = (downloadTask.response as? HTTPURLResponse)?.statusCode ?? 0
        let outcome: TransferCenter.DownloadOutcome
        if (200..<300).contains(status) {
            // 必须在本回调内把文件挪走，返回后系统即删除临时文件
            do {
                let path = try TransferCenter.place(location, documents: documents, folder: tag.folder ?? "电脑",
                                                    fileName: tag.fileName)
                outcome = .saved(relativePath: path)
            } catch {
                outcome = .failed("保存失败：\(error.localizedDescription)")
            }
        } else {
            outcome = .http(status)
        }
        let id = tag.id
        Task { @MainActor in TransferCenter.shared.downloadFinished(id, outcome) }
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didWriteData bytesWritten: Int64,
                    totalBytesWritten: Int64, totalBytesExpectedToWrite: Int64) {
        guard let tag = TransferTaskTag(downloadTask.taskDescription), totalBytesExpectedToWrite > 0 else { return }
        let fraction = Double(totalBytesWritten) / Double(totalBytesExpectedToWrite)
        Task { @MainActor in TransferCenter.shared.progressed(tag.id, fraction) }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didSendBodyData bytesSent: Int64,
                    totalBytesSent: Int64, totalBytesExpectedToSend: Int64) {
        guard let tag = TransferTaskTag(task.taskDescription), totalBytesExpectedToSend > 0 else { return }
        let fraction = Double(totalBytesSent) / Double(totalBytesExpectedToSend)
        Task { @MainActor in TransferCenter.shared.progressed(tag.id, fraction) }
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        let key = key(session, dataTask)
        lock.withLock { responses[key, default: Data()].append(data) }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        let key = key(session, task)
        let body = lock.withLock { responses.removeValue(forKey: key) } ?? Data()
        guard let tag = TransferTaskTag(task.taskDescription) else { return }
        let id = tag.id
        switch tag.kind {
        case .download:
            guard let error else { return } // 成功在 didFinishDownloadingTo 处理
            let message = error.localizedDescription
            Task { @MainActor in TransferCenter.shared.downloadFinished(id, .failed(message)) }
        case .upload:
            let result: Result<TransferRecord, TransferUpload.UploadError>
            if let error {
                result = .failure(.network(error.localizedDescription))
            } else {
                result = TransferUpload.parse(status: (task.response as? HTTPURLResponse)?.statusCode ?? 0, data: body)
            }
            Task { @MainActor in TransferCenter.shared.uploadFinished(id, result) }
        }
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        guard let identifier = session.configuration.identifier else { return }
        let completion = lock.withLock { completions.removeValue(forKey: identifier) }
        DispatchQueue.main.async { completion?() }
    }
}

/// 传输执行者接口放在扩展里：写在类声明上会让整个类被推断成 @MainActor，URLSession 代理回调就跨了隔离域。
extension BackgroundTransferTransport: TransferTransport {
    @MainActor func download(_ request: URLRequest, tag: TransferTaskTag, expectedBytes: Int64) {
        let task = session(for: request.url).downloadTask(with: request)
        task.taskDescription = tag.encoded
        if expectedBytes > 0 { task.countOfBytesClientExpectsToReceive = expectedBytes }
        task.resume()
    }

    @MainActor func upload(_ request: URLRequest, fromFile: URL, tag: TransferTaskTag) {
        let task = session(for: request.url).uploadTask(with: request, fromFile: fromFile)
        task.taskDescription = tag.encoded
        task.resume()
    }

    @MainActor func activeTaskIds() async -> Set<String> {
        var ids = Set<String>()
        for identifier in [Self.directId, Self.proxiedId] {
            let tasks = await session(identifier).allTasks
            for task in tasks where task.state == .running || task.state == .suspended {
                if let tag = TransferTaskTag(task.taskDescription) { ids.insert(tag.id) }
            }
        }
        return ids
    }
}
