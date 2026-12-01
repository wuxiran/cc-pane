package com.ccpanes.core

/**
 * 日志脱敏：错误只记类型名。异常的 message 里常带请求地址，
 * WS 地址含 `?token=ccp_dev_…`，整段打进 logcat 等于把设备令牌写进 bugreport。
 */
object LogRedaction {
    /** `java.net.SocketTimeoutException` / `APIError.http(502)`；null = `none`。不含 message / cause。 */
    fun describe(error: Throwable?): String = when (error) {
        null -> "none"
        is APIError -> "APIError.${error.kind}"
        else -> error.javaClass.name
    }
}
