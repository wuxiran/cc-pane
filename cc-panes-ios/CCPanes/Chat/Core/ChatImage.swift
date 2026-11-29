import CryptoKit
import Foundation

/// 对话里的一张图片（用户发出的截图 / 照片）。
/// - 本机发送与实时 `user_prompt`：带解码后的字节，可显示缩略图、点开放大；
/// - 历史重放：后端 journal 把图片字节裁掉并打 `historyImageDataOmitted`，此时 `data == nil`，界面显示占位。
struct ChatImage: Sendable, Equatable, Hashable {
    var mimeType: String
    var data: Data? {
        didSet { contentKey = Self.contentKey(of: data) }
    }
    /// 后端历史里被省略的原始 base64 字节数（`historyImageDataBytes`），仅用于占位文案。
    var omittedBytes: Int?
    /// 内容键（字节的 SHA-256 前 16 个十六进制字符；无字节为空）：给缩略图解码任务当稳定 id——
    /// 只用字节数当 id 时，两张同样大小的图会复用上一张的缩略图。
    private(set) var contentKey: String = ""

    var isOmitted: Bool { data == nil }

    static func contentKey(of data: Data?) -> String {
        guard let data else { return "" }
        return SHA256.hash(data: data).prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    /// 从 ACP ContentBlock（`{type:"image", mimeType, data}`）解析；不是图片块返回 nil。
    init?(block: JSONValue?) {
        guard let block, block["type"]?.string == "image" else { return nil }
        mimeType = block["mimeType"]?.string ?? "image/png"
        let omitted = block["historyImageDataOmitted"]?.bool == true
        // 坏 / 空 base64 按「无字节」处理（显示占位），不让解码失败把整条消息弄丢
        data = omitted ? nil : block["data"]?.string
            .flatMap { Data(base64Encoded: $0, options: .ignoreUnknownCharacters) }
            .flatMap { $0.isEmpty ? nil : $0 }
        omittedBytes = block["historyImageDataBytes"]?.int
        contentKey = Self.contentKey(of: data)
    }

    init(mimeType: String, data: Data?, omittedBytes: Int? = nil) {
        self.mimeType = mimeType
        self.data = data
        self.omittedBytes = omittedBytes
        contentKey = Self.contentKey(of: data)
    }
}

/// 发给 agent 的一张已压缩图片（JPEG 字节）。
struct PromptImage: Sendable, Equatable {
    var mimeType: String
    var data: Data
    /// 压缩后的像素尺寸（调试 / 提示用）。
    var pixelWidth: Int
    var pixelHeight: Int

    /// ACP ContentBlock。
    var block: JSONValue {
        .object(["type": .string("image"), "mimeType": .string(mimeType), "data": .string(data.base64EncodedString())])
    }

    var chatImage: ChatImage { ChatImage(mimeType: mimeType, data: data) }
}

/// prompt 请求体预算：桌面 orchestrator 层放宽到 10MB（`DefaultBodyLimit::max(10MB)`），但手机先经过的
/// cc-panes-web 仍是 axum 默认 `DefaultBodyLimit`（2MB，超了静默 413）——瓶颈在 web 层，客户端留余量卡在 1.8MB。
enum PromptBudget {
    static let maxBodyBytes = 1_800_000

    /// base64 编码后的长度。
    static func base64Length(_ bytes: Int) -> Int { (bytes + 2) / 3 * 4 }

    /// 估算 `{blocks:[image…, text], promptId}` 的 JSON 体积（图片 base64 + 每块固定开销 + 文本 JSON 转义后长度）。
    static func estimate(textJSONBytes: Int, imageBytes: [Int]) -> Int {
        let envelope = 160 // {"blocks":[…],"promptId":"ios-<uuid>"} 与文本块键名
        let perImage = 64 // {"type":"image","mimeType":"image/jpeg","data":""},
        return envelope + textJSONBytes + imageBytes.reduce(0) { $0 + perImage + base64Length($1) }
    }

    /// 文本在 JSON 里的字节数（含引号与转义）。
    static func jsonBytes(_ text: String) -> Int {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .withoutEscapingSlashes // 与 AcpClient.encode 同口径
        return (try? encoder.encode(text).count) ?? text.utf8.count * 2
    }
}
