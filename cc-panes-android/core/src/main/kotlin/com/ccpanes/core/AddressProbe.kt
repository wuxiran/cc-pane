package com.ccpanes.core

import java.io.IOException
import java.util.concurrent.atomic.AtomicInteger
import kotlin.time.Duration
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds
import kotlin.time.toJavaDuration
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import okhttp3.HttpUrl
import okhttp3.Request

/** 单条地址的存活探针。 */
typealias Probe = suspend (HttpUrl) -> Boolean

/**
 * 多地址择优（t3code 做法）：所有地址并发探 `/api/health`，局域网地址先跑 ~500ms，
 * 其余地址在领跑窗口结束或局域网全部失败后才开探；第一个成功者胜出，其余取消。
 */
object AddressProbe {
    val HEAD_START: Duration = 500.milliseconds

    /** 返回胜出地址；全部不通返回 null。 */
    suspend fun pickBest(
        addresses: List<String>,
        headStart: Duration = HEAD_START,
        probe: Probe = ::healthProbe,
    ): HttpUrl? {
        val urls = AddressBook.ordered(addresses).mapNotNull(AddressBook::normalize)
        if (urls.isEmpty()) return null
        val (preferred, fallback) = urls.partition { AddressBook.kind(it) == AddressBook.Kind.Lan }
        val gate = FallbackGate(preferred.size)

        return coroutineScope {
            val results = Channel<HttpUrl?>(urls.size)
            for (url in preferred) {
                launch {
                    val ok = probe(url)
                    if (!ok) gate.preferredFailed()
                    results.send(url.takeIf { ok })
                }
            }
            for (url in fallback) {
                launch {
                    gate.await(headStart)
                    results.send(url.takeIf { probe(it) })
                }
            }
            var winner: HttpUrl? = null
            for (i in urls.indices) {
                winner = results.receive()
                if (winner != null) break
            }
            coroutineContext.cancelChildren()
            winner
        }
    }

    /** 探测全部地址（在线状态点用）：返回每条地址是否可达。 */
    suspend fun probeAll(addresses: List<String>, probe: Probe = ::healthProbe): Map<String, Boolean> =
        coroutineScope {
            addresses.map { raw ->
                async { raw to (AddressBook.normalize(raw)?.let { probe(it) } ?: false) }
            }.awaitAll().toMap()
        }

    /** 免鉴权的存活探针：`GET /api/health` → `{"ok":true}`。 */
    suspend fun healthProbe(url: HttpUrl): Boolean {
        val target = url.newBuilder().encodedPath(url.encodedPath.trimEnd('/') + "/api/health").query(null).build()
        return try {
            healthClient.newCall(Request.Builder().url(target).build()).await().use { response ->
                if (response.code != 200) return false
                val obj = runCatching { CoreJson.parseToJsonElement(response.body.string()) }.getOrNull() as? JsonObject
                (obj?.get("ok") as? JsonPrimitive)?.takeIf { !it.isString }?.booleanOrNull ?: true
            }
        } catch (_: IOException) {
            false
        }
    }

    private val PROBE_TIMEOUT = 3.seconds

    private val healthClient by lazy {
        CoreHttp.client.newBuilder()
            .cookieJar(okhttp3.CookieJar.NO_COOKIES)
            .callTimeout(PROBE_TIMEOUT.toJavaDuration())
            .connectTimeout(PROBE_TIMEOUT.toJavaDuration())
            .readTimeout(PROBE_TIMEOUT.toJavaDuration())
            .build()
    }
}

/** 兜底地址的放行闸：领跑时间到，或局域网地址全部失败，先到者为准。 */
private class FallbackGate(private val preferredCount: Int) {
    private val failures = AtomicInteger(0)
    private val allFailed = CompletableDeferred<Unit>().apply { if (preferredCount == 0) complete(Unit) }

    fun preferredFailed() {
        if (failures.incrementAndGet() >= preferredCount) allFailed.complete(Unit)
    }

    suspend fun await(headStart: Duration) {
        withTimeoutOrNull(headStart) { allFailed.await() }
    }
}
