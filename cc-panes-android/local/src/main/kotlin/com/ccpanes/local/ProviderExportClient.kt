package com.ccpanes.local

import com.ccpanes.core.APIClient
import com.ccpanes.core.AddressBook
import com.ccpanes.core.BuildTarget
import com.ccpanes.core.CoreHttp
import com.ccpanes.core.DevicePairing
import com.ccpanes.core.await
import java.io.IOException
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody

/**
 * `POST /api/providers/export` 的响应（docs/112 §6）。**含明文密钥**：只在内存里经过一次就写进密钥库，
 * 不落盘、不打日志（`toString` 已脱敏）。
 */
@Serializable
data class ProviderExportPayload(
    val version: Int,
    val exportedAt: String? = null,
    val providers: List<Provider>,
    val skipped: List<Skipped>,
) {
    @Serializable
    data class Model(val id: String, val label: String? = null)

    @Serializable
    data class Provider(
        val id: String,
        val name: String,
        val providerType: String? = null,
        /** `anthropic` | `openai_chat` */
        @SerialName("protocol")
        val protocolKind: String,
        val baseUrl: String,
        val models: List<Model>,
        val defaultModelId: String? = null,
        val apiKey: String,
    ) {
        override fun toString(): String = "Provider($name, $protocolKind, $baseUrl, apiKey: <redacted>)"
    }

    @Serializable
    data class Skipped(val id: String, val name: String, val reason: String)

    override fun toString(): String = "ProviderExportPayload(${providers.size} providers, ${skipped.size} skipped)"

    companion object {
        fun reasonLabel(reason: String): String = when (reason) {
            "NO_API_KEY" -> "电脑上没有填 API Key"
            "UNSUPPORTED_TYPE" -> "该类型不能在${BuildTarget.deviceNoun}直连（如 Bedrock / Vertex / 登录态）"
            "SECRET_UNAVAILABLE" -> "电脑钥匙串读取失败"
            "NOT_FOUND" -> "电脑上已删除"
            else -> reason
        }
    }
}

sealed class ProviderImportError(message: String) : Exception(message) {
    data object InvalidCode : ProviderImportError("导出码应为 6 位数字")

    /** 公网明文地址：明文密钥不能走（见 [AddressBook.isInsecurePublic]）。 */
    data object InsecureAddress :
        ProviderImportError("这台电脑当前走的是公网明文 HTTP，API Key 会被窃听。请改用局域网、Tailscale 或 https 连接后再导入")

    data class WrongCode(val attemptsLeft: Int?) : ProviderImportError(
        if (attemptsLeft != null && attemptsLeft > 0) "导出码不正确（还可再试 $attemptsLeft 次）" else "导出码不正确，或电脑上没有进行中的导出",
    )

    data object Expired : ProviderImportError("导出码已过期，请在电脑上重新生成")
    data object Locked : ProviderImportError("错误次数过多，本次导出已作废，请在电脑上重新生成")
    data object RateLimited : ProviderImportError("尝试过于频繁，请过几分钟再试")
    data object NeedsPairing : ProviderImportError("需要先用配对码与这台电脑配对（导出只对已配对设备开放）")
    data object ReadOnly : ProviderImportError("这台电脑开启了远程只读，不允许导出")
    data object TokenRejected : ProviderImportError("令牌失效，请重新配对这台电脑")
    data object DesktopNotRunning : ProviderImportError("这台电脑上的 CC-Panes 桌面端没有运行")
    data object Unsupported : ProviderImportError("电脑端版本过旧，不支持导出供应商")
    data class Network(val detail: String) : ProviderImportError("无法连接电脑：$detail")
    data class Server(val status: Int, val detail: String) :
        ProviderImportError(if (detail.isEmpty()) "导入失败（HTTP $status）" else "导入失败：$detail")

    val errorDescription: String get() = message ?: ""

    // 不带状态的错误「值」：不需要各自的调用栈
    override fun fillInStackTrace(): Throwable = this
}

/** 一台可导入的电脑：必须是**已配对**（有设备令牌）的连接。 */
data class ProviderImportTarget(
    val id: String,
    val name: String,
    val baseURL: HttpUrl,
    val token: String,
) {
    /** 不把设备令牌带进日志。 */
    override fun toString(): String = "ProviderImportTarget($id, $name, $baseURL, token: <redacted>)"

    companion object {
        /** 从一条 APIClient 构造；没有设备令牌（Cookie / 免登录直连）返回 null。 */
        fun from(id: String, name: String, api: APIClient): ProviderImportTarget? {
            val token = api.token?.takeIf { it.isNotEmpty() } ?: return null
            return ProviderImportTarget(id = id, name = name, baseURL = api.baseURL, token = token)
        }
    }
}

/** 导入请求：请求构建与响应映射是纯函数，便于单测。 */
object ProviderExportClient {
    private val TIMEOUT: Duration = Duration.ofSeconds(20)

    @Throws(ProviderImportError::class)
    fun request(target: ProviderImportTarget, code: String): Request {
        if (AddressBook.isInsecurePublic(target.baseURL)) throw ProviderImportError.InsecureAddress
        val normalized = DevicePairing.normalizeCode(code) ?: throw ProviderImportError.InvalidCode
        val url = target.baseURL.newBuilder()
            .encodedPath(target.baseURL.encodedPath.trimEnd('/') + "/api/providers/export")
            .query(null)
            .build()
        val body = buildJsonObject { put("code", JsonPrimitive(normalized)) }
        return try {
            Request.Builder()
                .url(url)
                .header("Content-Type", "application/json")
                .header("Authorization", "Bearer ${target.token}")
                .post(body.toString().toByteArray(Charsets.UTF_8).toRequestBody("application/json".toMediaType()))
                .build()
        } catch (e: IllegalArgumentException) {
            throw ProviderImportError.TokenRejected // 令牌里有不能进请求头的字符：只能重新配对
        }
    }

    @Throws(ProviderImportError::class)
    fun parse(status: Int, data: ByteArray): ProviderExportPayload {
        val text = String(data, Charsets.UTF_8)
        val body = runCatching { Json.parseToJsonElement(text) }.getOrNull() as? JsonObject
        val code = body?.str("code") ?: ""
        val message = body?.str("message") ?: ""
        throw when (status) {
            in 200..299 ->
                return try {
                    PAYLOAD_JSON.decodeFromString(ProviderExportPayload.serializer(), text)
                } catch (e: Exception) {
                    throw ProviderImportError.Server(status, "响应格式不对")
                }
            400 -> if (code == "EXPORT_CODE_INVALID") {
                ProviderImportError.WrongCode(attemptsLeft = body?.int("attemptsLeft"))
            } else {
                ProviderImportError.Server(status, message)
            }
            401 -> ProviderImportError.TokenRejected
            403 -> if (code == "READ_ONLY") ProviderImportError.ReadOnly else ProviderImportError.NeedsPairing
            404, 405 -> ProviderImportError.Unsupported
            410 -> ProviderImportError.Expired
            429 -> if (code == "EXPORT_CODE_LOCKED") ProviderImportError.Locked else ProviderImportError.RateLimited
            503 -> ProviderImportError.DesktopNotRunning
            else -> ProviderImportError.Server(status, message)
        }
    }

    /** 用导出码领取供应商。`client` 缺省从 [CoreHttp.client] 派生（局域网直连、20s 超时、不带 Cookie、不缓存）。 */
    @Throws(ProviderImportError::class)
    suspend fun redeem(target: ProviderImportTarget, code: String, client: OkHttpClient? = null): ProviderExportPayload {
        val request = request(target, code)
        val http = client ?: CoreHttp.client.newBuilder()
            .connectTimeout(TIMEOUT)
            .readTimeout(TIMEOUT)
            .writeTimeout(TIMEOUT)
            .cache(null)
            .build()
        val (status, data) = try {
            http.newCall(request).await().use { response ->
                withContext(Dispatchers.IO) { response.code to response.body.bytes() }
            }
        } catch (e: IOException) {
            throw ProviderImportError.Network(e.message?.takeIf { it.isNotEmpty() } ?: e.javaClass.simpleName)
        }
        return parse(status, data)
    }

    private val PAYLOAD_JSON = Json { ignoreUnknownKeys = true }
}
