import UIKit

/// 附件不可用 / 压不下去的原因（界面原样显示，不静默失败）。
enum ImageAttachmentError: LocalizedError, Equatable {
    case unreadable
    case overBudget(estimatedBytes: Int, count: Int)
    /// 长截图（极端长宽比）降到底仍超预算：建议分段截。
    case longImageOverBudget(estimatedBytes: Int)

    var errorDescription: String? {
        switch self {
        case .unreadable:
            return "无法读取这张图片"
        case .overBudget(let bytes, let count):
            let mb = String(format: "%.1f", Double(bytes) / 1_000_000)
            return count > 1
                ? "\(count) 张图片压缩到最低画质后仍约 \(mb) MB，超过单次 1.8 MB 上限。请减少张数或分几次发送。"
                : "图片压缩到最低画质后仍约 \(mb) MB，超过单次 1.8 MB 上限。请裁剪后再发。"
        case .longImageOverBudget(let bytes):
            let mb = String(format: "%.1f", Double(bytes) / 1_000_000)
            return "长截图为保证文字可读不能再缩小，压缩后仍约 \(mb) MB，超过单次 1.8 MB 上限。请把它裁成几段分开发送。"
        }
    }
}

/// 截图 / 照片 → 发给 agent 的 JPEG：按长边缩放（默认 2048px，截图文字要看得清），但短边不低于下限——
/// 长截图（1179×10000 这类）只按长边缩会把宽度压到两三百像素、文字全糊。整批 base64 后连同文本不超过
/// `PromptBudget.maxBodyBytes`，超了沿「画质 → 尺寸」阶梯逐张降级（每次降当前最大的那张），降到底仍超预算抛
/// `overBudget` / `longImageOverBudget`。HEIC / PNG 来源一律解码后重编码成 JPEG（agent 侧兼容性最好）。
enum ImageAttachmentEncoder {
    struct Step: Equatable {
        var longEdge: CGFloat
        var quality: CGFloat
        /// 短边下限：长边缩放会让短边低于它时，改按短边缩到这个值（原图更小则不放大）。
        var minShortEdge: CGFloat = 1000
    }

    /// 降级阶梯：先降画质保尺寸（文字清晰度主要看分辨率），再降尺寸；短边下限最后几级才松到 720。
    static let ladder: [Step] = [
        Step(longEdge: 2048, quality: 0.8), Step(longEdge: 2048, quality: 0.65), Step(longEdge: 2048, quality: 0.5),
        Step(longEdge: 1600, quality: 0.6), Step(longEdge: 1600, quality: 0.45),
        Step(longEdge: 1280, quality: 0.5, minShortEdge: 900), Step(longEdge: 1024, quality: 0.45, minShortEdge: 800),
        Step(longEdge: 1024, quality: 0.3, minShortEdge: 800), Step(longEdge: 768, quality: 0.3, minShortEdge: 720),
    ]

    /// 单张输出的像素上限（短边下限会让长截图的长边远超 2048；这里兜住解码 / 渲染内存）。
    static let maxPixelArea: CGFloat = 16_000_000

    /// 长宽比达到这个值算长截图（超预算时提示分段，而不是笼统的「请裁剪」）。
    static let longImageAspect: CGFloat = 3

    /// 输出像素尺寸：长边缩到 `longEdge`；若因此短边低于 `minShortEdge`，改按短边下限缩放；
    /// 再受 `maxPixelArea` 约束；任何情况下都不放大。
    static func targetPixels(for pixels: CGSize, step: Step) -> CGSize {
        let long = max(pixels.width, pixels.height), short = min(pixels.width, pixels.height)
        guard long > 0, short > 0 else { return .zero }
        var ratio = min(1, step.longEdge / long)
        if short * ratio < step.minShortEdge { ratio = max(ratio, min(1, step.minShortEdge / short)) }
        let area = pixels.width * pixels.height * ratio * ratio
        if area > maxPixelArea { ratio *= (maxPixelArea / area).squareRoot() }
        return CGSize(width: max(1, (pixels.width * ratio).rounded()), height: max(1, (pixels.height * ratio).rounded()))
    }

    static func isLongImage(_ pixels: CGSize) -> Bool {
        let short = min(pixels.width, pixels.height)
        return short > 0 && max(pixels.width, pixels.height) / short >= longImageAspect
    }

    /// 把一批图片压到预算内。`text` 是同一条消息的文字（占预算）。
    static func fit(_ images: [UIImage], text: String,
                    maxBodyBytes: Int = PromptBudget.maxBodyBytes) throws -> [PromptImage] {
        guard !images.isEmpty else { return [] }
        let textBytes = PromptBudget.jsonBytes(text)
        var steps = Array(repeating: 0, count: images.count)
        var encoded = try images.map { try encode($0, step: ladder[0]) }
        while true {
            let total = PromptBudget.estimate(textJSONBytes: textBytes, imageBytes: encoded.map(\.data.count))
            if total <= maxBodyBytes { return encoded }
            // 降当前最大、且还能降的那张
            let candidates = encoded.indices.filter { steps[$0] < ladder.count - 1 }
            guard let i = candidates.max(by: { encoded[$0].data.count < encoded[$1].data.count }) else {
                if images.contains(where: { isLongImage(pixelSize($0)) }) {
                    throw ImageAttachmentError.longImageOverBudget(estimatedBytes: total)
                }
                throw ImageAttachmentError.overBudget(estimatedBytes: total, count: images.count)
            }
            steps[i] += 1
            encoded[i] = try encode(images[i], step: ladder[steps[i]])
        }
    }

    static func pixelSize(_ image: UIImage) -> CGSize {
        CGSize(width: image.size.width * image.scale, height: image.size.height * image.scale)
    }

    /// 单张：按 `targetPixels` 等比缩小（不放大），白底绘制（去 alpha、校正方向）后转 JPEG。
    static func encode(_ image: UIImage, step: Step) throws -> PromptImage {
        let size = image.size
        guard size.width > 0, size.height > 0 else { throw ImageAttachmentError.unreadable }
        let target = targetPixels(for: pixelSize(image), step: step)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        let rendered = UIGraphicsImageRenderer(size: target, format: format).image { context in
            UIColor.white.setFill()
            context.fill(CGRect(origin: .zero, size: target))
            image.draw(in: CGRect(origin: .zero, size: target))
        }
        guard let data = rendered.jpegData(compressionQuality: step.quality) else { throw ImageAttachmentError.unreadable }
        return PromptImage(mimeType: "image/jpeg", data: data,
                           pixelWidth: Int(target.width), pixelHeight: Int(target.height))
    }
}

/// 附件入口是否可用：只读、引擎未声明 `promptCapabilities.image == true` 时禁用并说明原因。
enum ChatAttachmentAvailability: Equatable {
    case available
    case unavailable(String)

    /// 单条消息最多附几张（预算 1.8MB，4 张截图每张约 400KB 仍能保持 2048px 可读）。
    static let maxImages = 4

    var isAvailable: Bool { self == .available }

    var reason: String? {
        if case .unavailable(let reason) = self { return reason }
        return nil
    }

    static func evaluate(snapshot: AcpChatSnapshot?, readOnly: Bool, engineLabel: String) -> ChatAttachmentAvailability {
        if readOnly { return .unavailable("远程只读：不能发送图片") }
        guard let snapshot, snapshot.agentCapabilitiesKnown else {
            return .unavailable("引擎尚未完成握手，暂不确定是否支持图片")
        }
        if snapshot.phase.isTerminal { return .unavailable("会话已结束") }
        // ACP：promptCapabilities.image 缺省为 false（协议规定），只认显式 true
        guard snapshot.supportsImagePrompt else {
            return .unavailable("\(engineLabel) 不支持图片输入（ACP promptCapabilities.image = false）")
        }
        return .available
    }
}
