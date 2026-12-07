package com.ccpanes.core

import java.io.IOException
import kotlin.time.Duration.Companion.seconds
import kotlin.time.toJavaDuration
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody

/** `POST /api/device/pair` 成功响应（cc-panes-web routes/device.rs）。 */
@Serializable
data class PairResult(
    val token: String,
    val hostname: String? = null,
    val appVersion: String? = null,
)

/** `GET /api/device/info`（需鉴权）。 */
@Serializable
data class DeviceInfo(
    val hostname: String? = null,
    val os: String? = null,
    val osVersion: String? = null,
    val arch: String? = null,
    val appVersion: String? = null,
    val uptimeSecs: Long? = null,
    val defaultCwd: String? = null,
    val headless: Boolean? = null,
    val instanceId: String? = null,
    /** macOS 完全磁盘访问权限（见 [MacPrivacyHint]）；非 macOS / 旧服务端缺失。 */
    val macPrivacy: MacPrivacyInfo? = null,
)

sealed class PairingError(message: String) : Exception(message) {
    data object InvalidAddress : PairingError("电脑地址无效")
    data object InvalidCode : PairingError("配对码应为 6 位数字")

    /** 公网明文地址（见 [AddressBook.isInsecurePublic]）。 */
    data object InsecureAddress : PairingError("该地址是公网明文 HTTP，配对码和令牌会被窃听。请改用局域网 IP、Tailscale 地址或 https")
    data object Rejected : PairingError("配对码错误或已过期，请在电脑端重新生成")
    data object NotAccepting : PairingError("该电脑未开启「允许其他设备连接」（设置 → Web 访问 → 其他设备）")
    data class RemoteForbidden(val detail: String) : PairingError("电脑端 Web 访问设置不允许此设备（检查局域网开关 / IP 白名单）")
    data object Unavailable : PairingError("电脑端设备令牌服务不可用")
    data class Network(val detail: String) : PairingError("无法连接电脑：$detail")
    data class Server(val code: Int, val detail: String) :
        PairingError(if (detail.isEmpty()) "配对失败（HTTP $code）" else "配对失败：$detail")

    // 这些是不带状态的错误「值」：不需要各自的调用栈
    override fun fillInStackTrace(): Throwable = this
}

/** 配对码换设备令牌。请求构建与响应映射是纯函数，便于单测。 */
object DevicePairing {
    /** 去掉空格 / 连字符；必须恰好 6 位 ASCII 数字（服务端 `{:06}` 生成）。 */
    fun normalizeCode(raw: String): String? {
        val digits = raw.filter { !it.isWhitespace() && it != '-' }
        return digits.takeIf { it.length == 6 && it.all { c -> c in '0'..'9' } }
    }

    @Throws(PairingError::class)
    fun pairRequest(baseURL: HttpUrl, code: String, deviceName: String): Request {
        if (AddressBook.isInsecurePublic(baseURL)) throw PairingError.InsecureAddress
        val normalized = normalizeCode(code) ?: throw PairingError.InvalidCode
        val name = deviceName.trim().ifEmpty { BuildTarget.deviceName }
        val body = buildJsonObject {
            put("code", JsonPrimitive(normalized))
            put("name", JsonPrimitive(name))
        }
        val url = baseURL.newBuilder()
            .encodedPath(baseURL.encodedPath.trimEnd('/') + "/api/device/pair")
            .query(null)
            .build()
        return Request.Builder()
            .url(url)
            .post(body.toString().toByteArray().toRequestBody("application/json".toMediaType()))
            .build()
    }

    /** HTTP 状态 + 响应体 → 结果。服务端错误体是纯文本（非 JSON）。 */
    @Throws(PairingError::class)
    fun parse(status: Int, body: String): PairResult = when (status) {
        in 200..299 ->
            runCatching { CoreJson.decodeFromString(PairResult.serializer(), body) }.getOrNull()
                ?.takeIf { it.token.isNotEmpty() }
                ?: throw PairingError.Server(status, "响应缺少令牌")
        401 -> throw PairingError.Rejected
        403 -> throw if ("does not accept" in body) PairingError.NotAccepting else PairingError.RemoteForbidden(body)
        503 -> throw PairingError.Unavailable
        else -> throw PairingError.Server(status, body)
    }

    @Throws(PairingError::class)
    suspend fun pair(
        baseURL: HttpUrl,
        code: String,
        deviceName: String,
        httpClient: OkHttpClient = CoreHttp.client,
    ): PairResult {
        val request = pairRequest(baseURL, code, deviceName)
        val client = httpClient.newBuilder()
            .cookieJar(okhttp3.CookieJar.NO_COOKIES) // 配对是免鉴权路由，不带也不收 Cookie
            .connectTimeout(TIMEOUT.toJavaDuration())
            .readTimeout(TIMEOUT.toJavaDuration())
            .writeTimeout(TIMEOUT.toJavaDuration())
            .build()
        val (status, body) = try {
            client.newCall(request).await().use { it.code to it.body.string() }
        } catch (e: IOException) {
            throw PairingError.Network(e.localizedMessage ?: e.javaClass.simpleName)
        }
        return parse(status, body)
    }

    private val TIMEOUT = 15.seconds
}

/**
 * 桌面端「其他设备」面板二维码的内容 → 电脑地址 + 可选配对码（同 iOS `PairingQRPayload`）。
 * 认两种：`http(s)://<ip>:<port>/?pair=<6位>`（桌面端现行；系统相机扫到会打开 Web 客户端）
 * 与 `ccpanes://pair?host=<url>&code=<6位>`。旧版桌面端只编码地址，此时 [code] 为 null。
 */
data class PairingQRPayload(val address: String, val code: String? = null) {
    companion object {
        fun parse(raw: String): PairingQRPayload? {
            val text = raw.trim()
            val uri = runCatching { java.net.URI(text) }.getOrNull() ?: return null
            val query = queryItems(uri.rawQuery)
            val (hostURL, rawCode) = when (uri.scheme?.lowercase()) {
                "http", "https" -> text to (query["pair"] ?: query["code"])
                "ccpanes" -> query["host"] to query["code"]
                else -> return null
            }
            val address = hostURL?.let(::origin) ?: return null
            return PairingQRPayload(address, rawCode?.let(DevicePairing::normalizeCode))
        }

        /** 只留 scheme://host[:port]：路径、查询、片段都丢掉（配对 / 连接都以根地址为 base）。IPv6 保留方括号。 */
        private fun origin(raw: String): String? {
            val uri = runCatching { java.net.URI(raw.trim()) }.getOrNull() ?: return null
            val scheme = uri.scheme?.lowercase()?.takeIf { it == "http" || it == "https" } ?: return null
            val host = uri.host?.takeIf { it.isNotEmpty() } ?: return null
            return if (uri.port >= 0) "$scheme://$host:${uri.port}" else "$scheme://$host"
        }

        private fun queryItems(rawQuery: String?): Map<String, String> {
            if (rawQuery.isNullOrEmpty()) return emptyMap()
            val out = LinkedHashMap<String, String>()
            for (part in rawQuery.split('&')) {
                val name = part.substringBefore('=')
                val value = if ('=' in part) part.substringAfter('=') else ""
                val key = runCatching { java.net.URLDecoder.decode(name, Charsets.UTF_8) }.getOrDefault(name)
                if (key !in out) out[key] = runCatching { java.net.URLDecoder.decode(value, Charsets.UTF_8) }.getOrDefault(value)
            }
            return out
        }
    }
}
