package com.ccpanes.chat

import java.security.MessageDigest
import java.util.Base64
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/**
 * 对话里的一张图片（用户发出的截图 / 照片）。
 * - 本机发送与实时 `user_prompt`：带解码后的字节，可显示缩略图、点开放大；
 * - 历史重放：后端 journal 把图片字节裁掉并打 `historyImageDataOmitted`，此时 `data == null`，界面显示占位。
 */
class ChatImage(
    val mimeType: String,
    val data: ByteArray?,
    /** 后端历史里被省略的原始 base64 字节数（`historyImageDataBytes`），仅用于占位文案。 */
    val omittedBytes: Int? = null,
) {
    /**
     * 内容键（字节的 SHA-256 前 16 个十六进制字符；无字节为空）：给缩略图解码任务当稳定 id——
     * 只用字节数当 id 时，两张同样大小的图会复用上一张的缩略图。
     */
    val contentKey: String = contentKey(data)

    val isOmitted: Boolean get() = data == null

    fun withData(data: ByteArray?): ChatImage = ChatImage(mimeType, data, omittedBytes)

    override fun equals(other: Any?): Boolean =
        other is ChatImage && mimeType == other.mimeType && omittedBytes == other.omittedBytes &&
            contentKey == other.contentKey && (data?.size ?: -1) == (other.data?.size ?: -1)

    override fun hashCode(): Int = 31 * mimeType.hashCode() + contentKey.hashCode()

    override fun toString(): String = "ChatImage($mimeType, ${data?.size ?: "omitted"} bytes)"

    companion object {
        fun contentKey(data: ByteArray?): String {
            if (data == null) return ""
            return MessageDigest.getInstance("SHA-256").digest(data).take(8).joinToString("") { "%02x".format(it) }
        }

        /** 从 ACP ContentBlock（`{type:"image", mimeType, data}`）解析；不是图片块返回 null。 */
        fun fromBlock(block: JsonElement?): ChatImage? {
            if (block["type"].string != "image") return null
            val omitted = block["historyImageDataOmitted"].bool == true
            // 坏 / 空 base64 按「无字节」处理（显示占位），不让解码失败把整条消息弄丢
            val data = if (omitted) null else block["data"].string
                ?.let { runCatching { Base64.getMimeDecoder().decode(it) }.getOrNull() }
                ?.takeIf { it.isNotEmpty() }
            return ChatImage(
                mimeType = block["mimeType"].string ?: "image/png", data = data,
                omittedBytes = block["historyImageDataBytes"].int,
            )
        }
    }
}

/** 发给 agent 的一张已压缩图片（JPEG 字节）。 */
class PromptImage(
    val mimeType: String,
    val data: ByteArray,
    /** 压缩后的像素尺寸（调试 / 提示用）。 */
    val pixelWidth: Int,
    val pixelHeight: Int,
) {
    val base64: String get() = Base64.getEncoder().encodeToString(data)

    /** ACP ContentBlock。 */
    val block: JsonElement
        get() = JsonObject(
            mapOf("type" to JsonPrimitive("image"), "mimeType" to JsonPrimitive(mimeType), "data" to JsonPrimitive(base64)),
        )

    val chatImage: ChatImage get() = ChatImage(mimeType = mimeType, data = data)

    override fun equals(other: Any?): Boolean =
        other is PromptImage && mimeType == other.mimeType && pixelWidth == other.pixelWidth &&
            pixelHeight == other.pixelHeight && data.contentEquals(other.data)

    override fun hashCode(): Int = 31 * mimeType.hashCode() + data.contentHashCode()
}

/**
 * prompt 请求体预算：桌面 orchestrator 层放宽到 10MB（`DefaultBodyLimit::max(10MB)`），但手机先经过的
 * cc-panes-web 仍是 axum 默认 `DefaultBodyLimit`（2MB，超了静默 413）——瓶颈在 web 层，客户端留余量卡在 1.8MB。
 */
object PromptBudget {
    const val MAX_BODY_BYTES = 1_800_000

    /** base64 编码后的长度。 */
    fun base64Length(bytes: Int): Int = (bytes + 2) / 3 * 4

    /** 估算 `{blocks:[image…, text], promptId}` 的 JSON 体积（图片 base64 + 每块固定开销 + 文本 JSON 转义后长度）。 */
    fun estimate(textJSONBytes: Int, imageBytes: List<Int>): Int {
        val envelope = 160 // {"blocks":[…],"promptId":"android-<uuid>"} 与文本块键名
        val perImage = 64 // {"type":"image","mimeType":"image/jpeg","data":""},
        return envelope + textJSONBytes + imageBytes.sumOf { perImage + base64Length(it) }
    }

    /** 文本在 JSON 里的字节数（含引号与转义；与 [AcpClient.encode] 同口径）。 */
    fun jsonBytes(text: String): Int = JsonPrimitive(text).toString().toByteArray().size
}
