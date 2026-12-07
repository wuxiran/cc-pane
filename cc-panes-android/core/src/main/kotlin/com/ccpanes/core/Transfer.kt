package com.ccpanes.core

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.util.Locale
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import okhttp3.MediaType
import okhttp3.MediaType.Companion.toMediaTypeOrNull
import okhttp3.Request
import okhttp3.RequestBody
import okio.BufferedSink
import okio.source

/**
 * 手机 ⇄ 电脑文件传输（`/api/transfers*`，三端共用约定见 docs/119）。
 * - `toPhone`：电脑发来的文件（电脑端只记源路径，不复制；源文件没了下载得 410）；
 * - `toComputer`：手机上传到电脑 `~/.cc-panes/uploads/` 的文件。
 */
@Serializable
data class Transfer(
    val id: String,
    val direction: String,
    val fileName: String,
    val size: Long = 0,
    val mimeType: String? = null,
    val path: String? = null,
    val note: String? = null,
    val sender: String? = null,
    val senderLabel: String? = null,
    val targetDeviceId: String? = null,
    val sourceDeviceId: String? = null,
    val createdAt: Long = 0,
    val expiresAt: Long? = null,
    /** 列表接口按调用方设备算：本设备是否已 ack。 */
    val delivered: Boolean = false,
) {
    val isToPhone: Boolean get() = direction == TO_PHONE
    fun isExpired(nowMillis: Long): Boolean = expiresAt != null && expiresAt <= nowMillis

    companion object {
        const val TO_PHONE = "toPhone"
        const val TO_COMPUTER = "toComputer"
    }
}

@Serializable
data class TransferList(val transfers: List<Transfer> = emptyList())

/** 传输接口特有的错误。 */
sealed class TransferError(message: String) : Exception(message) {
    /** 404：电脑端版本太旧，没有传输接口。 */
    class Unsupported : TransferError("电脑端版本太旧，不支持文件传输，请升级电脑上的 CC-Panes")

    /** 410：电脑上的源文件已删除 / 移走，或记录已过期。 */
    class Gone : TransferError("文件已过期或已在电脑上删除")

    /** 413：超过单文件上限（4 GiB）。 */
    class TooLarge : TransferError("文件太大（单个文件上限 4 GB）")
}

/** 纯规则：哪些要下载、落盘文件名、大小显示、断点续传判定。 */
object TransferRules {
    /** 需要自动下载的：发给手机、本设备未 ack、未过期、本地没下过（`known` = 已完成的 id），按 id 去重，旧的先下。 */
    fun pending(list: List<Transfer>, known: Set<String>, nowMillis: Long): List<Transfer> =
        list.asSequence()
            .filter { it.isToPhone && !it.delivered && !it.isExpired(nowMillis) && it.id !in known }
            .distinctBy { it.id }
            .sortedBy { it.createdAt }
            .toList()

    /** 文件名清洗：去掉路径分隔符和控制字符，空名给默认值（电脑端已清洗过，这里兜底）。 */
    fun safeFileName(raw: String): String {
        val cleaned = raw.substringAfterLast('/').substringAfterLast('\\')
            .filter { it >= ' ' && it !in "<>:\"|?*" }
            .trim().trimStart('.')
        return cleaned.ifEmpty { "file" }.take(180)
    }

    /** 文件夹名（电脑名）：同 [safeFileName]，空名给「电脑」。 */
    fun folderName(computerName: String): String =
        safeFileName(computerName).takeUnless { it == "file" } ?: "电脑"

    /** 重名加后缀：`a.pdf` → `a (1).pdf` → `a (2).pdf`；无扩展名 `README` → `README (1)`。 */
    fun uniqueName(name: String, existing: Set<String>): String {
        if (name !in existing) return name
        val dot = name.lastIndexOf('.').takeIf { it > 0 }
        val stem = dot?.let { name.substring(0, it) } ?: name
        val ext = dot?.let { name.substring(it) }.orEmpty()
        var index = 1
        while (true) {
            val candidate = "$stem ($index)$ext"
            if (candidate !in existing) return candidate
            index += 1
        }
    }

    /** 人类可读大小（1024 进位，与电脑端推送文案一致）。 */
    fun humanSize(bytes: Long): String {
        if (bytes < 1024) return "$bytes B"
        val units = listOf("KB", "MB", "GB", "TB")
        var value = bytes.toDouble() / 1024
        var unit = 0
        while (value >= 1024 && unit < units.lastIndex) {
            value /= 1024
            unit += 1
        }
        return if (value >= 100) String.format(Locale.US, "%.0f %s", value, units[unit])
        else String.format(Locale.US, "%.1f %s", value, units[unit])
    }

    /** 续传请求头：已有 `offset` 字节时发 `Range: bytes=offset-`。 */
    fun rangeHeader(offset: Long): String? = if (offset > 0) "bytes=$offset-" else null

    enum class Resume {
        /** 206 且 Content-Range 从 offset 开始：追加写。 */
        Append,
        /** 200（服务端不认 Range / 文件变了）：清空重下。 */
        Restart,
        /** 416：本地已是完整文件。 */
        Complete,
    }

    /** 按响应判断续传方式；返回 null = 不认识的状态（交给调用方报错）。 */
    fun resume(status: Int, contentRange: String?, offset: Long): Resume? = when (status) {
        200 -> Resume.Restart
        206 -> {
            val start = contentRange?.removePrefix("bytes ")?.substringBefore('-')?.trim()?.toLongOrNull()
            if (start == offset) Resume.Append else Resume.Restart
        }
        416 -> if (offset > 0) Resume.Complete else null
        else -> null
    }
}

// region HTTP

private val transferTimeoutClient = { api: APIClient ->
    api.httpClient.newBuilder()
        .readTimeout(60, TimeUnit.SECONDS)
        .writeTimeout(0, TimeUnit.SECONDS) // 大文件上传：不设整体写超时
        .callTimeout(0, TimeUnit.SECONDS)
        .build()
}

private fun mapStatus(api: APIClient, status: Int, body: String) {
    when (status) {
        in 200..299 -> Unit
        401 -> throw api.unauthorizedError()
        403 -> throw APIError.Forbidden(APIClient.errorMessage(body))
        404 -> throw TransferError.Unsupported()
        410 -> throw TransferError.Gone()
        413 -> throw TransferError.TooLarge()
        else -> throw APIError.Http(status, APIClient.errorMessage(body))
    }
}

private fun decodeTransfer(text: String): Transfer = try {
    CoreJson.decodeFromString(Transfer.serializer(), text)
} catch (e: SerializationException) {
    throw APIError.Decoding(e.message.orEmpty())
} catch (e: IllegalArgumentException) {
    throw APIError.Decoding(e.message.orEmpty())
}

/** 发给本设备（或全部设备）的传输记录；旧电脑端 404 → [TransferError.Unsupported]。 */
suspend fun APIClient.listTransfers(sinceMillis: Long? = null): List<Transfer> {
    val query = sinceMillis?.let { listOf("since" to it.toString()) } ?: emptyList()
    val response = raw("GET", "/api/transfers", query)
    mapStatus(this, response.status, response.body)
    return try {
        CoreJson.decodeFromString(TransferList.serializer(), response.body.ifEmpty { "{}" }).transfers
    } catch (e: SerializationException) {
        throw APIError.Decoding(e.message.orEmpty())
    }
}

suspend fun APIClient.ackTransfer(id: String) {
    val response = raw("POST", "/api/transfers/$id/ack")
    mapStatus(this, response.status, response.body)
}

suspend fun APIClient.deleteTransfer(id: String) {
    val response = raw("DELETE", "/api/transfers/$id")
    if (response.status == 404) return // 已经没了
    mapStatus(this, response.status, response.body)
}

/**
 * 流式下载到 `part`（已有内容就 Range 续传）。完成返回文件总大小。
 * `onProgress(已下载, 总大小或 -1)` 在 IO 线程回调。
 */
suspend fun APIClient.downloadTransfer(
    id: String,
    part: File,
    onProgress: (Long, Long) -> Unit = { _, _ -> },
): Long = withContext(Dispatchers.IO) {
    val offset = if (part.exists()) part.length() else 0L
    val builder = Request.Builder().url(url("/api/transfers/$id/content")).get()
    TransferRules.rangeHeader(offset)?.let { builder.header("Range", it) }
    val request = authorize(builder).build()
    try {
        transferTimeoutClient(this@downloadTransfer).newCall(request).await().use { response ->
            val mode = TransferRules.resume(response.code, response.header("Content-Range"), offset)
                ?: run {
                    mapStatus(this@downloadTransfer, response.code, response.body.string())
                    throw APIError.Http(response.code, "")
                }
            if (mode == TransferRules.Resume.Complete) return@use part.length()
            val append = mode == TransferRules.Resume.Append
            val base = if (append) offset else 0L
            val length = response.body.contentLength()
            val total = if (length >= 0) base + length else -1L
            var done = base
            FileOutputStream(part, append).use { out ->
                response.body.byteStream().use { input ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        coroutineContext.ensureActive()
                        val read = input.read(buffer)
                        if (read < 0) break
                        out.write(buffer, 0, read)
                        done += read
                        onProgress(done, total)
                    }
                }
            }
            if (total >= 0 && done != total) throw APIError.Network("下载中断（$done/$total）")
            done
        }
    } catch (e: IOException) {
        throw APIError.Network(e.localizedMessage ?: e.javaClass.simpleName)
    }
}

/** 从输入流按块写出的请求体（不整读进内存），带进度回调。 */
class StreamingBody(
    private val length: Long,
    private val mediaType: MediaType?,
    private val open: () -> InputStream,
    private val onProgress: (Long, Long) -> Unit = { _, _ -> },
) : RequestBody() {
    override fun contentType(): MediaType? = mediaType
    override fun contentLength(): Long = length
    override fun isOneShot(): Boolean = false

    override fun writeTo(sink: BufferedSink) {
        open().source().use { source ->
            var sent = 0L
            val buffer = okio.Buffer()
            while (true) {
                val read = source.read(buffer, 64 * 1024)
                if (read < 0) break
                sink.write(buffer, read)
                sent += read
                onProgress(sent, length)
            }
        }
    }
}

/**
 * 手机 → 电脑：`PUT /api/transfers/upload?fileName=…`，原始请求体流式上传。
 * `length` 未知传 -1（分块传输）。
 */
suspend fun APIClient.uploadTransfer(
    fileName: String,
    length: Long,
    mimeType: String?,
    open: () -> InputStream,
    sessionId: String? = null,
    onProgress: (Long, Long) -> Unit = { _, _ -> },
): Transfer = withContext(Dispatchers.IO) {
    val query = buildList {
        add("fileName" to fileName)
        sessionId?.let { add("sessionId" to it) }
    }
    val body = StreamingBody(length, (mimeType ?: "application/octet-stream").toMediaTypeOrNull(), open, onProgress)
    val request = authorize(Request.Builder().url(url("/api/transfers/upload", query)).put(body)).build()
    try {
        transferTimeoutClient(this@uploadTransfer).newCall(request).await().use { response ->
            val text = response.body.string()
            mapStatus(this@uploadTransfer, response.code, text)
            decodeTransfer(text)
        }
    } catch (e: IOException) {
        throw APIError.Network(e.localizedMessage ?: e.javaClass.simpleName)
    }
}

// endregion
