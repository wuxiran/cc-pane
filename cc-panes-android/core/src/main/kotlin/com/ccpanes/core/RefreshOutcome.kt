package com.ccpanes.core

import java.io.IOException

/**
 * 一轮刷新的结果（连接健康度）。[Network] = 传输层失败（超时 / 断网 / 拒连），
 * [Failed] = 服务端可达但请求失败（5xx、解码错…），[Skipped] = 本轮没拉任何东西。
 */
enum class RefreshOutcome {
    Ok, Failed, Network, Skipped;

    companion object {
        fun of(error: Throwable): RefreshOutcome = when {
            error is APIError && error.isNetwork -> Network
            error is IOException -> Network
            else -> Failed
        }

        /** 多个部分合并：任一网络错 → network；否则任一成功 → ok（链路是通的）；否则有失败 → failed。 */
        fun combine(outcomes: List<RefreshOutcome>): RefreshOutcome = when {
            Network in outcomes -> Network
            Ok in outcomes -> Ok
            Failed in outcomes -> Failed
            else -> Skipped
        }
    }
}
