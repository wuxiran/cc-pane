package com.ccpanes.chat

import java.util.Locale
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt

/** 附件不可用 / 压不下去的原因（界面原样显示，不静默失败）。 */
sealed class ImageAttachmentError(message: String) : Exception(message) {
    data object Unreadable : ImageAttachmentError("无法读取这张图片") {
        private fun readResolve(): Any = Unreadable
    }

    data class OverBudget(val estimatedBytes: Int, val count: Int) : ImageAttachmentError(
        if (count > 1) {
            "$count 张图片压缩到最低画质后仍约 ${megabytes(estimatedBytes)} MB，超过单次 1.8 MB 上限。请减少张数或分几次发送。"
        } else {
            "图片压缩到最低画质后仍约 ${megabytes(estimatedBytes)} MB，超过单次 1.8 MB 上限。请裁剪后再发。"
        },
    )

    /** 长截图（极端长宽比）降到底仍超预算：建议分段截。 */
    data class LongImageOverBudget(val estimatedBytes: Int) : ImageAttachmentError(
        "长截图为保证文字可读不能再缩小，压缩后仍约 ${megabytes(estimatedBytes)} MB，超过单次 1.8 MB 上限。请把它裁成几段分开发送。",
    )

    private companion object {
        fun megabytes(bytes: Int): String = String.format(Locale.US, "%.1f", bytes / 1_000_000.0)
    }
}

/** 像素尺寸。 */
data class PixelSize(val width: Double, val height: Double) {
    constructor(width: Int, height: Int) : this(width.toDouble(), height.toDouble())

    companion object {
        val Zero = PixelSize(0.0, 0.0)
    }
}

/**
 * 截图 / 照片 → 发给 agent 的 JPEG：按长边缩放（默认 2048px，截图文字要看得清），但短边不低于下限——
 * 长截图（1179×10000 这类）只按长边缩会把宽度压到两三百像素、文字全糊。整批 base64 后连同文本不超过
 * [PromptBudget.MAX_BODY_BYTES]，超了沿「画质 → 尺寸」阶梯逐张降级（每次降当前最大的那张），降到底仍超预算抛
 * [ImageAttachmentError.OverBudget] / [ImageAttachmentError.LongImageOverBudget]。
 *
 * 这里是与平台无关的尺寸 / 预算逻辑（可 JVM 单测）；`Bitmap` 的缩放与 JPEG 编码见 `BitmapAttachmentEncoder`。
 */
object ImageAttachmentEncoder {
    data class Step(
        val longEdge: Double,
        val quality: Double,
        /** 短边下限：长边缩放会让短边低于它时，改按短边缩到这个值（原图更小则不放大）。 */
        val minShortEdge: Double = 1000.0,
    )

    /** 降级阶梯：先降画质保尺寸（文字清晰度主要看分辨率），再降尺寸；短边下限最后几级才松到 720。 */
    val ladder: List<Step> = listOf(
        Step(2048.0, 0.8), Step(2048.0, 0.65), Step(2048.0, 0.5),
        Step(1600.0, 0.6), Step(1600.0, 0.45),
        Step(1280.0, 0.5, minShortEdge = 900.0), Step(1024.0, 0.45, minShortEdge = 800.0),
        Step(1024.0, 0.3, minShortEdge = 800.0), Step(768.0, 0.3, minShortEdge = 720.0),
    )

    /** 单张输出的像素上限（短边下限会让长截图的长边远超 2048；这里兜住解码 / 渲染内存）。 */
    const val MAX_PIXEL_AREA = 16_000_000.0

    /** 长宽比达到这个值算长截图（超预算时提示分段，而不是笼统的「请裁剪」）。 */
    const val LONG_IMAGE_ASPECT = 3.0

    /**
     * 输出像素尺寸：长边缩到 `longEdge`；若因此短边低于 `minShortEdge`，改按短边下限缩放；
     * 再受 [MAX_PIXEL_AREA] 约束；任何情况下都不放大。
     */
    fun targetPixels(pixels: PixelSize, step: Step): PixelSize {
        val long = max(pixels.width, pixels.height)
        val short = min(pixels.width, pixels.height)
        if (long <= 0 || short <= 0) return PixelSize.Zero
        var ratio = min(1.0, step.longEdge / long)
        if (short * ratio < step.minShortEdge) ratio = max(ratio, min(1.0, step.minShortEdge / short))
        val area = pixels.width * pixels.height * ratio * ratio
        if (area > MAX_PIXEL_AREA) ratio *= sqrt(MAX_PIXEL_AREA / area)
        return PixelSize(max(1.0, Math.floor(pixels.width * ratio + 0.5)), max(1.0, Math.floor(pixels.height * ratio + 0.5)))
    }

    fun isLongImage(pixels: PixelSize): Boolean {
        val short = min(pixels.width, pixels.height)
        return short > 0 && max(pixels.width, pixels.height) / short >= LONG_IMAGE_ASPECT
    }

    /**
     * 把一批图片压到预算内。`text` 是同一条消息的文字（占预算）。
     * @param pixelSize 取原图像素尺寸；@param encode 按阶梯的一级缩放并编码一张。
     */
    fun <T> fit(
        images: List<T>,
        text: String,
        maxBodyBytes: Int = PromptBudget.MAX_BODY_BYTES,
        pixelSize: (T) -> PixelSize,
        encode: (T, Step) -> PromptImage,
    ): List<PromptImage> {
        if (images.isEmpty()) return emptyList()
        val textBytes = PromptBudget.jsonBytes(text)
        val steps = IntArray(images.size)
        val encoded = images.map { encode(it, ladder[0]) }.toMutableList()
        while (true) {
            val total = PromptBudget.estimate(textBytes, encoded.map { it.data.size })
            if (total <= maxBodyBytes) return encoded
            // 降当前最大、且还能降的那张
            val i = encoded.indices.filter { steps[it] < ladder.size - 1 }.maxByOrNull { encoded[it].data.size }
            if (i == null) {
                if (images.any { isLongImage(pixelSize(it)) }) throw ImageAttachmentError.LongImageOverBudget(total)
                throw ImageAttachmentError.OverBudget(total, images.size)
            }
            steps[i] += 1
            encoded[i] = encode(images[i], ladder[steps[i]])
        }
    }
}

/** 附件入口是否可用：只读、引擎未声明 `promptCapabilities.image == true` 时禁用并说明原因。 */
sealed interface ChatAttachmentAvailability {
    data object Available : ChatAttachmentAvailability
    data class Unavailable(val why: String) : ChatAttachmentAvailability

    val isAvailable: Boolean get() = this == Available
    val reason: String? get() = (this as? Unavailable)?.why

    companion object {
        /** 单条消息最多附几张（预算 1.8MB，4 张截图每张约 400KB 仍能保持 2048px 可读）。 */
        const val MAX_IMAGES = 4

        fun evaluate(snapshot: AcpChatSnapshot?, readOnly: Boolean, engineLabel: String): ChatAttachmentAvailability {
            if (readOnly) return Unavailable("远程只读：不能发送图片")
            if (snapshot == null || !snapshot.agentCapabilitiesKnown) {
                return Unavailable("引擎尚未完成握手，暂不确定是否支持图片")
            }
            if (snapshot.phase.isTerminal) return Unavailable("会话已结束")
            // ACP：promptCapabilities.image 缺省为 false（协议规定），只认显式 true
            if (!snapshot.supportsImagePrompt) {
                return Unavailable("$engineLabel 不支持图片输入（ACP promptCapabilities.image = false）")
            }
            return Available
        }
    }
}

/** 发送成功后只清掉「发出去的那部分」：发送期间用户又改的草稿 / 新加的图保留。 */
object ComposerClearing {
    fun draft(current: String, sent: String): String = if (current == sent) "" else current

    fun <T, K> remaining(items: List<T>, sentIds: Set<K>, id: (T) -> K): List<T> = items.filter { id(it) !in sentIds }
}
