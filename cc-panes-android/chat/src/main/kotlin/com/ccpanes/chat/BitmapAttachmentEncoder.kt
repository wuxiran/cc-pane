package com.ccpanes.chat

import android.content.ContentResolver
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ImageDecoder
import android.graphics.Paint
import android.graphics.Rect
import android.net.Uri
import java.io.ByteArrayOutputStream
import java.util.UUID
import kotlin.math.max
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * [ImageAttachmentEncoder] 的 Android 实现：`Bitmap` 等比缩小（不放大）、白底绘制（去 alpha）后转 JPEG。
 * HEIC / PNG / WebP 来源一律解码后重编码成 JPEG（agent 侧兼容性最好）。
 */
object BitmapAttachmentEncoder {
    fun pixelSize(bitmap: Bitmap): PixelSize = PixelSize(bitmap.width, bitmap.height)

    /** 单张：按 `targetPixels` 等比缩小，白底绘制后转 JPEG。 */
    fun encode(bitmap: Bitmap, step: ImageAttachmentEncoder.Step): PromptImage {
        if (bitmap.width <= 0 || bitmap.height <= 0) throw ImageAttachmentError.Unreadable
        val target = ImageAttachmentEncoder.targetPixels(pixelSize(bitmap), step)
        val width = max(1, target.width.toInt())
        val height = max(1, target.height.toInt())
        val rendered = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        try {
            val canvas = Canvas(rendered)
            canvas.drawColor(Color.WHITE)
            canvas.drawBitmap(bitmap, null, Rect(0, 0, width, height), Paint(Paint.FILTER_BITMAP_FLAG or Paint.ANTI_ALIAS_FLAG))
            val out = ByteArrayOutputStream()
            if (!rendered.compress(Bitmap.CompressFormat.JPEG, (step.quality * 100).toInt(), out)) {
                throw ImageAttachmentError.Unreadable
            }
            return PromptImage(mimeType = "image/jpeg", data = out.toByteArray(), pixelWidth = width, pixelHeight = height)
        } finally {
            rendered.recycle()
        }
    }

    /** 把一批图片压到预算内（后台线程）。`text` 是同一条消息的文字（占预算）。 */
    suspend fun fit(
        bitmaps: List<Bitmap>,
        text: String,
        maxBodyBytes: Int = PromptBudget.MAX_BODY_BYTES,
    ): List<PromptImage> = withContext(Dispatchers.Default) {
        ImageAttachmentEncoder.fit(bitmaps, text, maxBodyBytes, pixelSize = ::pixelSize, encode = ::encode)
    }
}

/** 一张待发送的图片：保留首级编码尺寸的解码图（长边 ≤2048、长截图按短边下限，发送时按预算再压）+ 托盘缩略图。 */
class ComposerAttachment(val bitmap: Bitmap, val thumbnail: Bitmap) {
    val id: String = UUID.randomUUID().toString()

    companion object {
        private const val THUMB_EDGE = 180.0

        /**
         * 从系统相册 / 剪贴板给的 `content://` 地址解码（后台线程）；读不了返回 null。
         * 解码时就按编码首级的口径缩好（长边 2048 + 短边下限），并按 EXIF 摆正方向。
         */
        suspend fun load(resolver: ContentResolver, uri: Uri): ComposerAttachment? = withContext(Dispatchers.IO) {
            runCatching {
                val source = ImageDecoder.createSource(resolver, uri)
                val bitmap = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                    decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                    val target = ImageAttachmentEncoder.targetPixels(
                        PixelSize(info.size.width, info.size.height), ImageAttachmentEncoder.ladder[0],
                    )
                    if (target.width >= 1 && target.width < info.size.width) {
                        decoder.setTargetSize(target.width.toInt(), max(1, target.height.toInt()))
                    }
                }
                make(bitmap)
            }.getOrNull()
        }

        /** 从图片原始字节构建（不处理 EXIF 方向）；不可解码返回 null。 */
        fun make(data: ByteArray): ComposerAttachment? =
            BitmapFactory.decodeByteArray(data, 0, data.size)?.let(::make)

        fun make(source: Bitmap): ComposerAttachment? {
            if (source.width <= 0 || source.height <= 0) return null
            val pixels = PixelSize(source.width, source.height)
            // 与编码首级同一口径：长截图在这里就被压窄的话，后面再怎么编码也救不回来
            val target = ImageAttachmentEncoder.targetPixels(pixels, ImageAttachmentEncoder.ladder[0])
            val full = if (target.width < pixels.width) {
                Bitmap.createScaledBitmap(source, max(1, target.width.toInt()), max(1, target.height.toInt()), true)
            } else {
                source
            }
            val ratio = THUMB_EDGE / max(pixels.width, pixels.height)
            val thumbnail = if (ratio < 1) {
                Bitmap.createScaledBitmap(source, max(1, (pixels.width * ratio).toInt()), max(1, (pixels.height * ratio).toInt()), true)
            } else {
                full
            }
            return ComposerAttachment(full, thumbnail)
        }
    }
}
