package com.ccpanes.core

import java.util.concurrent.atomic.AtomicBoolean
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlin.time.toJavaDuration
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.buffer
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.launch
import okhttp3.CookieJar
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString

/**
 * 两条 WS（终端 / ACP 对话）共用的连接保活参数：握手超时 + 25s 心跳。
 * 握手超时与空闲超时分开：握手 10s 不 open 即放弃；open 之后靠心跳判活
 * （OkHttp 在升级成功后不再有读超时，安静的终端不会被掐）。
 */
object WebSocketKeepAlive {
    val pingInterval: Duration = 25.seconds
    val handshakeTimeout: Duration = 10.seconds

    /**
     * WS 专用客户端：OkHttp 自带心跳（每 [pingInterval] 发 ping，下一次 ping 之前没收到 pong 即判死并回调 onFailure），
     * 不挂 CookieJar（Cookie 头由 [APIClient.webSocketRequest] 手动带上）。
     */
    fun client(base: OkHttpClient = CoreHttp.client): OkHttpClient = base.newBuilder()
        .cookieJar(CookieJar.NO_COOKIES)
        .pingInterval(pingInterval.toJavaDuration())
        .connectTimeout(handshakeTimeout.toJavaDuration())
        .build()

    internal val shared: OkHttpClient by lazy { client() }
}

/** WS 下行帧。 */
sealed interface SocketFrame {
    /** 握手完成：连接已被证明可用，重连退避据此清零。 */
    data object Opened : SocketFrame
    data class Text(val text: String) : SocketFrame
    data class Binary(val bytes: ByteString) : SocketFrame

    /** 连接结束（对端关闭、心跳 / 握手超时、网络错误）；之后流结束。 */
    data object Closed : SocketFrame
}

/**
 * 一条 WS 连接的协程封装（终端 `/ws/{id}` 与对话 `/ws/acp/{chatId}` 共用）：
 * [open] 返回帧流，流结束即连接关闭（最后一帧恒为 [SocketFrame.Closed]）；取消收集即断开。
 * 保活：握手 [WebSocketKeepAlive.handshakeTimeout] 内不 open 就放弃 + 心跳，失败一律按 Closed 处理。
 * 日志只记脱敏后的错误类型（地址里带 `?token=`）。
 *
 * @param request 来自 [APIClient.webSocketRequest]。
 * @param category 日志 tag。
 */
class SocketConnection(
    private val request: Request,
    private val category: String,
    private val client: OkHttpClient = WebSocketKeepAlive.shared,
    private val handshakeTimeout: Duration = WebSocketKeepAlive.handshakeTimeout,
) {
    @Volatile
    private var socket: WebSocket? = null
    private val closed = AtomicBoolean(false)

    /** 打开连接并返回帧流。每个实例只能 open 一次。 */
    fun open(): Flow<SocketFrame> = callbackFlow {
        val opened = AtomicBoolean(false)
        val finished = AtomicBoolean(false)

        fun finish() {
            if (!finished.compareAndSet(false, true)) return
            trySend(SocketFrame.Closed)
            channel.close()
        }

        val listener = object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                CoreLog.info(category, "ws opened")
                opened.set(true)
                trySend(SocketFrame.Opened)
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                trySend(SocketFrame.Text(text))
            }

            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                trySend(SocketFrame.Binary(bytes))
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                webSocket.close(code, null)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                CoreLog.info(category, "ws closed code=$code")
                finish()
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                CoreLog.error(category, "ws failed error=${LogRedaction.describe(t)} status=${response?.code ?: -1}")
                finish()
            }
        }
        val webSocket = client.newWebSocket(request, listener)
        socket = webSocket
        if (closed.get()) webSocket.cancel()

        // 握手看门狗：超时未 open 就取消（随即 onFailure → Closed）
        val watchdog = launch {
            delay(handshakeTimeout)
            if (!opened.get()) webSocket.cancel()
        }
        awaitClose {
            watchdog.cancel()
            webSocket.cancel()
        }
    }.buffer(Channel.UNLIMITED)

    /** 发一帧文本；连接未建立 / 已关闭 / 发送队列已满时返回 false。 */
    fun send(text: String): Boolean = socket?.send(text) ?: false

    /** 主动断开（幂等）。帧流随即以 [SocketFrame.Closed] 结束。 */
    fun close() {
        closed.set(true)
        socket?.cancel()
    }
}
