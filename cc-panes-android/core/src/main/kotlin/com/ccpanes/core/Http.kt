package com.ccpanes.core

import java.io.IOException
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import okhttp3.ResponseBody.Companion.toResponseBody
import okhttp3.Call
import okhttp3.Callback
import okhttp3.Cookie
import okhttp3.CookieJar
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Interceptor
import okhttp3.OkHttpClient
import okhttp3.Response

/** 进程内共用的 OkHttp 基础客户端（连接池 / 线程池共享）；各处用 `newBuilder()` 派生自己的超时与 Cookie 设置。 */
object CoreHttp {
    /** 已装好 [DirectRoute] 代理选择器与 [CleartextPolicy] 拦截器。 */
    val client: OkHttpClient by lazy {
        OkHttpClient.Builder()
            .proxySelector(DirectRoute.proxySelector())
            .addInterceptor(CleartextPolicy.interceptor)
            .build()
    }
}

/** `Call` 的挂起封装：协程取消即取消请求。响应体已整体读入内存（不要用于流式响应）。 */
suspend fun Call.await(): Response = suspendCancellableCoroutine { continuation ->
    continuation.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) {
            if (continuation.isActive) continuation.resumeWithException(e)
        }

        override fun onResponse(call: Call, response: Response) {
            // 在 OkHttp 的线程里把响应体读完再交回：调用方多在主线程续跑，
            // 直接读流会抛 NetworkOnMainThreadException（体积大于已缓冲部分时）。
            val buffered = try {
                response.use {
                    val body = it.body
                    it.newBuilder().body(body.bytes().toResponseBody(body.contentType())).build()
                }
            } catch (e: IOException) {
                if (continuation.isActive) continuation.resumeWithException(e)
                return
            }
            continuation.resume(buffered) { _, unused, _ -> unused.close() }
        }
    })
}

/**
 * 明文 HTTP 的放行范围，与 iOS 的 ATS 配置同口径（`NSAllowsLocalNetworking` + `ts.net` 例外域）：
 * IP 字面量、不带点的主机名、`.local`、`*.ts.net`（WireGuard 已加密）可走 `http://`，其余公网域名必须 https。
 *
 * Android 的 network_security_config 只能按域名放行、表达不了「私网网段」，所以清单里整体放开明文，
 * 由这里在 OkHttp 层把关（所有请求都经 [CoreHttp.client]）。
 */
object CleartextPolicy {
    fun isPermitted(url: HttpUrl): Boolean {
        if (url.isHttps) return true
        val host = url.host.lowercase()
        if (':' in host || host.all { it.isDigit() || it == '.' }) return true // IPv6 / IPv4 字面量
        return '.' !in host || host.endsWith(".local") || host == "ts.net" || host.endsWith(".ts.net")
    }

    const val MESSAGE = "已阻止公网明文 HTTP，请改用局域网 IP、Tailscale 地址或 https"

    val interceptor: Interceptor = Interceptor { chain ->
        if (!isPermitted(chain.request().url)) throw IOException(MESSAGE)
        chain.proceed(chain.request())
    }
}

/**
 * Cookie 会话存储（直连模式的 `ccp_web_session`，按域名隔离）。对应 iOS 的 `HTTPCookieStorage.shared`：
 * 内存里保存全部 Cookie；给了 [persistence] 时，带过期时间的 Cookie 另存一份，下次启动还在（会话 Cookie 不落盘）。
 */
class CookieStore(private val persistence: KeyValueStore? = null) : CookieJar {
    private val lock = Any()
    private val cookies = LinkedHashMap<String, Cookie>()

    init {
        restore()
    }

    override fun saveFromResponse(url: HttpUrl, cookies: List<Cookie>) {
        if (cookies.isEmpty()) return
        val now = System.currentTimeMillis()
        synchronized(lock) {
            for (cookie in cookies) {
                if (cookie.expiresAt <= now) this.cookies.remove(key(cookie)) else this.cookies[key(cookie)] = cookie
            }
            persist()
        }
    }

    override fun loadForRequest(url: HttpUrl): List<Cookie> {
        val now = System.currentTimeMillis()
        return synchronized(lock) {
            cookies.values.removeAll { it.expiresAt <= now }
            cookies.values.filter { it.matches(url) }
        }
    }

    /** `Cookie` 请求头的值；没有可带的 Cookie 时为 null。 */
    fun header(url: HttpUrl): String? =
        loadForRequest(url).takeIf { it.isNotEmpty() }?.joinToString("; ") { "${it.name}=${it.value}" }

    /** 清掉 [url] 那台服务器的 Cookie（退出登录）；null = 全部。 */
    fun clear(url: HttpUrl? = null) {
        synchronized(lock) {
            if (url == null) cookies.clear() else cookies.values.removeAll { it.matches(url) }
            persist()
        }
    }

    private fun key(cookie: Cookie) = "${cookie.domain}|${cookie.path}|${cookie.name}"

    @Serializable
    private data class Saved(val url: String, val cookie: String)

    private fun persist() {
        val store = persistence ?: return
        val saved = cookies.values.filter { it.persistent }.map {
            Saved("${if (it.secure) "https" else "http"}://${it.domain}${it.path}", it.toString())
        }
        store.set(STORAGE_KEY, CoreJson.encodeToString(ListSerializer(Saved.serializer()), saved))
    }

    private fun restore() {
        val text = persistence?.string(STORAGE_KEY) ?: return
        val saved = runCatching { CoreJson.decodeFromString(ListSerializer(Saved.serializer()), text) }.getOrNull() ?: return
        val now = System.currentTimeMillis()
        for (entry in saved) {
            val url = entry.url.toHttpUrlOrNull() ?: continue
            val cookie = Cookie.parse(url, entry.cookie) ?: continue
            if (cookie.expiresAt > now) cookies[key(cookie)] = cookie
        }
    }

    companion object {
        const val STORAGE_KEY = "ccpanes.cookies.v1"

        /** 默认的进程级存储（纯内存）。App 想跨启动保留登录态时，启动早期换成带持久化的实例。 */
        @Volatile
        var shared: CookieStore = CookieStore()
    }
}
