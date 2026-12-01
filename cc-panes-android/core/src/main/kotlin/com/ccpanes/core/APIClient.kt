package com.ccpanes.core

import java.io.IOException
import java.util.UUID
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlin.time.toJavaDuration
import kotlinx.serialization.DeserializationStrategy
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.serializer
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody

sealed class APIError(message: String) : Exception(message) {
    class Network(val detail: String) : APIError("网络请求失败：$detail")

    class Unauthorized : APIError("会话已过期，请重新登录")

    /** 带设备令牌却被拒（令牌已吊销 / 过期）。 */
    class TokenRejected : APIError("令牌失效，请重新配对")

    class Forbidden(val detail: String) : APIError(detail.ifEmpty { "访问被拒绝" })

    class Http(val code: Int, val detail: String) : APIError(detail.ifEmpty { "HTTP $code" })

    class Decoding(val detail: String) : APIError("响应解析失败：$detail")

    /** 登录接口 401：账号或密码不对（不是「会话过期」）。 */
    class InvalidCredentials : APIError("用户名或密码错误")

    val isNetwork: Boolean get() = this is Network

    /** 只取类别名（关联值可能带服务端回显的地址 / 文本），见 [LogRedaction]。 */
    internal val kind: String
        get() = when (this) {
            is Network -> "network"
            is Unauthorized -> "unauthorized"
            is TokenRejected -> "tokenRejected"
            is Forbidden -> "forbidden"
            is Http -> "http($code)"
            is Decoding -> "decoding"
            is InvalidCredentials -> "invalidCredentials"
        }
}

/** 查询参数（保持顺序）。 */
typealias QueryItems = List<Pair<String, String>>

/** 未做状态码映射的原始响应（[APIClient.raw]）。 */
data class RawResponse(val status: Int, val body: String)

/**
 * 单个服务器的 REST 客户端。鉴权二选一：配对得到的设备令牌（REST `Authorization: Bearer`，
 * WS `?token=`，docs/111），或 Cookie（ccp_web_session，按域名隔离，WS 握手时手动带上）。
 *
 * @param token `ccp_dev_…` 设备令牌；null = 走 Cookie / 免登录。
 * @param onTokenRejected 带令牌的请求收到 401 时回调（上层回到配对）；可能在任意线程触发。
 */
class APIClient(
    val baseURL: HttpUrl,
    val token: String? = null,
    val cookies: CookieStore = CookieStore.shared,
    httpClient: OkHttpClient = CoreHttp.client,
    private val onTokenRejected: (() -> Unit)? = null,
) {
    /** REST 用的客户端（15s 超时 + Cookie）。其他模块自建请求时从它 `newBuilder()` 派生。 */
    val httpClient: OkHttpClient = httpClient.newBuilder()
        .cookieJar(cookies)
        .connectTimeout(REQUEST_TIMEOUT.toJavaDuration())
        .readTimeout(REQUEST_TIMEOUT.toJavaDuration())
        .writeTimeout(REQUEST_TIMEOUT.toJavaDuration())
        .build()

    // region Auth

    suspend fun authStatus(): AuthStatus = get("/api/auth/status")

    /** 设备信息（名称 / 版本）；需鉴权。 */
    suspend fun deviceInfo(): DeviceInfo = get("/api/device/info")

    suspend fun login(username: String, password: String) {
        try {
            send<Unit, LoginBody>("POST", "/api/auth/login", LoginBody(username, password))
        } catch (e: APIError) {
            // 登录接口的 401 = 凭据错误，不是会话过期
            if (e is APIError.Unauthorized || e is APIError.TokenRejected) throw APIError.InvalidCredentials()
            throw e
        }
    }

    // endregion

    // region Sessions

    suspend fun sessions(): List<SessionInfo> = get("/api/sessions")

    suspend fun launchHistory(limit: Int = 300): List<LaunchRecord> =
        get("/api/launch-history", listOf("limit" to limit.toString()))

    suspend fun workspaces(): List<Workspace> = get("/api/workspaces")

    /** 电脑前端布局快照；桌面从未落库时后端返回 null → null。 */
    suspend fun layoutSnapshot(profileId: String): LayoutSnapshot? = get("/api/layout-snapshot/$profileId")

    /** 最近 N 行纯文本输出（ANSI 已剥离，卡片预览用）。 */
    suspend fun sessionOutput(id: String, lines: Int = 2): List<String> {
        val output: SessionOutput? = get("/api/sessions/$id/output", listOf("lines" to lines.toString()))
        return output?.lines ?: emptyList()
    }

    /** 新版快照（照片 + delta + endSeq）。旧服务端没有这个接口时由调用方回落 [replaySnapshot]。 */
    suspend fun recoverySnapshot(id: String): RecoverySnapshot? = get("/api/sessions/$id/recovery-snapshot")

    suspend fun replaySnapshot(id: String): ReplaySnapshot? = get("/api/sessions/$id/snapshot")

    /**
     * 新建会话；返回 sessionId。cliTool=none 时为纯终端。
     * resumeId 非空时恢复该 CLI 历史对话。
     * projectPath = 会话 cwd（工作空间启动时是工作空间路径）；workspacePath 与桌面一样带上工作空间根。
     */
    suspend fun createSession(
        projectPath: String,
        workspaceName: String?,
        workspacePath: String? = null,
        cliTool: CliTool,
        resumeId: String? = null,
        cols: Int,
        rows: Int,
    ): String {
        val launchId = "android-${UUID.randomUUID()}"
        // 与桌面同序：先登记启动记录再建会话，服务端建完即可把 PTY 绑上这一行（不走 1s 重试兜底）。
        addLaunchRecord(launchId, projectPath, workspaceName, cliTool)
        val body = CreateSessionBody(
            projectPath = projectPath, workspaceName = workspaceName, workspacePath = workspacePath,
            cliTool = cliTool.rawValue, launchClaude = cliTool != CliTool.None,
            resumeId = resumeId, cols = cols, rows = rows, launchId = launchId,
        )
        return send<CreatedSession, CreateSessionBody>("POST", "/api/sessions", body).sessionId
    }

    suspend fun killSession(id: String) {
        execute("DELETE", "/api/sessions/$id")
    }

    /**
     * 登记一条启动记录（best-effort：失败时服务端建会话也会兜底补行）。
     * 有了这一行，服务端建会话时把 PTY 绑上去，之后捕获的 resume id 才有地方落库——
     * 手机新建的会话在电脑端「启动历史」里可见、可恢复，与桌面端新建的同口径。
     */
    suspend fun addLaunchRecord(launchId: String, projectPath: String, workspaceName: String?, cliTool: CliTool) {
        val body = LaunchRecordBody(launchId, pathBasename(projectPath), projectPath, cliTool.rawValue, workspaceName)
        try {
            send<Unit, LaunchRecordBody>("POST", "/api/launch-history", body)
        } catch (_: APIError) {
            // 204 / 任意响应体 / 失败都忽略
        }
    }

    // endregion

    // region WebSocket

    /** /ws/{id} 的握手地址。 */
    fun terminalSocketURL(sessionId: String): String = webSocketURL("/ws/$sessionId")

    /** /ws/{id} 的握手请求。 */
    fun terminalSocketRequest(sessionId: String): Request = webSocketRequest("/ws/$sessionId")

    /**
     * WS 握手地址：ws(s) 协议；有设备令牌时追加 `?token=`（服务端只对 /ws/ 路径认查询参数）。
     * 保留 baseURL 的路径前缀（反向代理挂在 /ccpanes 下时 WS 也要走 /ccpanes/ws/…）。
     */
    fun webSocketURL(path: String, query: QueryItems = emptyList()): String {
        val http = url(path, if (token != null) query + ("token" to token) else query).toString()
        return if (baseURL.isHttps) "wss" + http.removePrefix("https") else "ws" + http.removePrefix("http")
    }

    /**
     * WS 握手请求（交给 [SocketConnection]）：令牌走查询参数，否则手动带 Cookie 头
     * （WS 用的客户端不挂 CookieJar，免得带令牌时把 Cookie 也发出去）。
     */
    fun webSocketRequest(path: String, query: QueryItems = emptyList()): Request {
        val builder = Request.Builder().url(webSocketURL(path, query))
        if (token == null) cookies.header(baseURL)?.let { builder.header("Cookie", it) }
        return builder.build()
    }

    // endregion

    // region 鉴权

    /** REST 请求加鉴权头。 */
    fun authorize(request: Request.Builder): Request.Builder {
        if (token != null) request.header("Authorization", "Bearer $token")
        return request
    }

    /** 401 的统一出口：带令牌 = 令牌失效（通知上层回到配对），否则 = 登录过期。 */
    fun unauthorizedError(): APIError {
        if (token == null) return APIError.Unauthorized()
        onTokenRejected?.invoke()
        return APIError.TokenRejected()
    }

    // endregion

    // region Plumbing

    /** baseURL（含路径前缀）+ `path` + 查询参数。 */
    fun url(path: String, query: QueryItems = emptyList()): HttpUrl {
        val builder = baseURL.newBuilder()
            .encodedPath(baseURL.encodedPath.trimEnd('/') + path)
            .query(null)
        for ((name, value) in query) builder.addQueryParameter(name, value)
        return builder.build()
    }

    suspend inline fun <reified T> get(path: String, query: QueryItems = emptyList()): T =
        request("GET", path, query, null, serializer<T>())

    /** 带 JSON 请求体的请求；`T = Unit` 时忽略响应体。 */
    suspend inline fun <reified T, reified B> send(
        method: String,
        path: String,
        body: B,
        query: QueryItems = emptyList(),
    ): T = request(method, path, query, CoreJson.encodeToString(serializer<B>(), body), serializer<T>())

    /**
     * 发请求并解码。后端对「无快照」等返回 JSON null（或空响应体）：`T` 为可空类型时得到 null。
     * `deserializer` 为 `Unit.serializer()` 时不看响应体。
     */
    suspend fun <T> request(
        method: String,
        path: String,
        query: QueryItems,
        body: String?,
        deserializer: DeserializationStrategy<T>,
    ): T {
        val text = execute(method, path, query, body)
        @Suppress("UNCHECKED_CAST")
        if (deserializer.descriptor == Unit.serializer().descriptor) return Unit as T
        return try {
            CoreJson.decodeFromString(deserializer, text.ifEmpty { "null" })
        } catch (e: SerializationException) {
            throw APIError.Decoding(e.message.orEmpty())
        } catch (e: IllegalArgumentException) {
            throw APIError.Decoding(e.message.orEmpty())
        }
    }

    /** 发请求并做状态码映射（401 / 403 / 其他非 2xx → [APIError]），返回响应体文本。`body` 为 JSON 文本。 */
    suspend fun execute(method: String, path: String, query: QueryItems = emptyList(), body: String? = null): String {
        val response = raw(method, path, query, body)
        when (response.status) {
            in 200..299 -> return response.body
            401 -> throw unauthorizedError()
            403 -> throw APIError.Forbidden(errorMessage(response.body))
            else -> throw APIError.Http(response.status, errorMessage(response.body))
        }
    }

    /**
     * 带鉴权的原始请求，不做状态码映射（需要自己解释 403 / 404 / 503 的模块用）。
     * 传输层失败抛 [APIError.Network]。`timeout` 覆盖默认的 15s。
     */
    suspend fun raw(
        method: String,
        path: String,
        query: QueryItems = emptyList(),
        body: String? = null,
        timeout: Duration? = null,
    ): RawResponse {
        val payload: RequestBody? = body?.toByteArray()?.toRequestBody(JSON_MEDIA_TYPE)
            ?: EMPTY_BODY.takeIf { method in BODY_REQUIRED }
        val request = authorize(Request.Builder().url(url(path, query)).method(method, payload)).build()
        val client = if (timeout == null) httpClient else httpClient.newBuilder()
            .readTimeout(timeout.toJavaDuration())
            .writeTimeout(timeout.toJavaDuration())
            .build()
        try {
            client.newCall(request).await().use { response ->
                return RawResponse(response.code, response.body.string())
            }
        } catch (e: IOException) {
            throw APIError.Network(e.localizedMessage ?: e.javaClass.simpleName)
        }
    }

    // endregion

    companion object {
        val REQUEST_TIMEOUT: Duration = 15.seconds

        private val JSON_MEDIA_TYPE = "application/json".toMediaType()
        private val EMPTY_BODY = ByteArray(0).toRequestBody(null)
        private val BODY_REQUIRED = setOf("POST", "PUT", "PATCH")

        /** 错误响应体：JSON `{message}` 取 message，否则原文。 */
        fun errorMessage(body: String): String {
            val obj = runCatching { CoreJson.parseToJsonElement(body) }.getOrNull() as? JsonObject
            val message = (obj?.get("message") as? JsonPrimitive)?.takeIf { it.isString }?.content
            return message ?: body
        }
    }
}

@Serializable
private data class LoginBody(val username: String, val password: String)

@Serializable
private data class SessionOutput(val lines: List<String>? = null)

@Serializable
private data class CreateSessionBody(
    val projectPath: String,
    val workspaceName: String?,
    val workspacePath: String?,
    val cliTool: String,
    val launchClaude: Boolean,
    val resumeId: String?,
    val cols: Int,
    val rows: Int,
    /** 启动记录 id：服务端据此落 launch_history（会话 → CLI / resume id），电脑端启动历史据此恢复会话。 */
    val launchId: String,
)

@Serializable
private data class CreatedSession(val sessionId: String)

@Serializable
private data class LaunchRecordBody(
    val projectId: String,
    val projectName: String,
    val projectPath: String,
    val cliTool: String,
    val workspaceName: String?,
)
