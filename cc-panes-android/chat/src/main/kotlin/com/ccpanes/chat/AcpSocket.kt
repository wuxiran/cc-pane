package com.ccpanes.chat

import com.ccpanes.core.CoreLog
import com.ccpanes.core.LogRedaction
import com.ccpanes.core.WebSocketKeepAlive
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.buffer
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString

/**
 * `/ws/acp/{chatId}?afterSeq=N`：只读下行（event / reset / synchronized）。
 * 保活同终端 WS：握手 10s 超时 + 25s ping 心跳，失败按 closed 处理（见 [WebSocketKeepAlive]）。
 *
 * 不用 `:core` 的 `SocketConnection`：对话状态机要按握手的 HTTP 状态码分流
 * （503 电脑端未运行 / 403 只读 / 401 令牌失效 / 404 对话不存在），那里的 `Closed` 帧不带状态码。
 */
class AcpSocket(private val request: Request, private val client: OkHttpClient = sharedClient) {
    /** 打开连接并返回帧流；最后一帧恒为 [AcpFrame.Closed]，取消收集即断开。每个实例只 open 一次。 */
    fun open(): Flow<AcpFrame> = callbackFlow {
        val opened = AtomicBoolean(false)
        val finished = AtomicBoolean(false)

        fun finish(status: Int?) {
            if (!finished.compareAndSet(false, true)) return
            trySend(AcpFrame.Closed(status))
            channel.close()
        }

        val listener = object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                opened.set(true)
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                AcpFrame.parse(text)?.let { trySend(it) }
            }

            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                AcpFrame.parse(bytes.utf8())?.let { trySend(it) }
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                webSocket.close(code, null)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                CoreLog.info(TAG, "acp ws closed code=$code")
                finish(null)
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                // 只记错误类型：错误描述里带完整 WS 地址（含 ?token=）
                CoreLog.info(TAG, "acp ws closed status=${response?.code ?: -1} error=${LogRedaction.describe(t)}")
                // 握手被拒时 response 是那次 HTTP 响应（503 / 403 / 401 / 404）；连上之后断开则为 null
                finish(response?.code)
            }
        }
        val webSocket = client.newWebSocket(request, listener)
        val watchdog = launch {
            delay(WebSocketKeepAlive.handshakeTimeout)
            if (!opened.get()) webSocket.cancel()
        }
        awaitClose {
            watchdog.cancel()
            webSocket.cancel()
        }
    }.buffer(Channel.UNLIMITED)

    companion object {
        private const val TAG = "acp-socket"
        private val sharedClient: OkHttpClient by lazy { WebSocketKeepAlive.client() }
    }
}
