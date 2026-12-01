package com.ccpanes.core

/**
 * 局域网里广播 `_ccpanes._tcp` 的一台电脑（桌面端 `bot_mesh/discovery.rs`：
 * 只在「Web 访问 + 允许其他设备连接」开启时广播，端口 = Web 访问端口，TXT 带 instanceId / name / version / port）。
 * 发现只是「看见」：连上仍必须走一次配对。
 */
data class NearbyComputer(
    /** 去重键：instanceId（同一台机器多网卡 / 多次回报合一），缺失时退回 mDNS 服务名。 */
    val id: String,
    val name: String,
    val version: String? = null,
    val port: Int,
    /** 解析出的 IPv4（未解析完为 null，列表里显示「解析中」）。 */
    val host: String? = null,
    /** 解析结束但没有可用的 IPv4（例如对端只在回环口广播）。 */
    val resolveFailed: Boolean = false,
) {
    /** `http://IP:port`；未解析时 null。 */
    val address: String? get() = host?.let { "http://$it:$port" }
}

/** 纯函数部分（可测）：TXT 解析、地址挑选、去重合并。 */
object LanDiscovery {
    const val serviceType = "_ccpanes._tcp"

    /** 由服务名 + TXT 构造条目；TXT 的 port 优先于 SRV 端口（与桌面端浏览逻辑同口径）。 */
    fun computer(serviceName: String, txt: Map<String, String>, servicePort: Int?): NearbyComputer = NearbyComputer(
        id = nonEmpty(txt["instanceId"]) ?: serviceName,
        name = nonEmpty(txt["name"]) ?: serviceName,
        version = txt["version"],
        port = txt["port"]?.toIntOrNull() ?: servicePort ?: 0,
    )

    /**
     * 解析结束后的条目：挑出 IPv4 填进 host，挑不出则标 [NearbyComputer.resolveFailed]。
     * （Android 的 NSD 要解析后才拿得到 TXT，所以解析结果一次带齐 TXT / 端口 / 地址。）
     */
    fun resolved(
        serviceName: String,
        txt: Map<String, String>,
        servicePort: Int?,
        candidates: List<String>,
        allowLoopback: Boolean = false,
    ): NearbyComputer {
        val host = pickIPv4(candidates, allowLoopback)
        return computer(serviceName, txt, servicePort).copy(host = host, resolveFailed = host == null)
    }

    /**
     * 从候选 IP 里挑一个：私网 IPv4 优先（10/8、172.16/12、192.168/16），其次 Tailscale CGNAT，
     * 再次其他 IPv4；排除 169.254 链路本地，回环只在 `allowLoopback`（模拟器与宿主同网络栈）时作最后选择。
     * 去掉 `%wlan0` 这类作用域后缀。
     */
    fun pickIPv4(candidates: List<String>, allowLoopback: Boolean = false): String? {
        fun rank(ip: String): Int? {
            val parts = ip.split(".").mapNotNull { it.toIntOrNull() }
            if (parts.size != 4 || parts.any { it !in 0..255 }) return null
            val (a, b) = parts
            return when {
                a == 127 -> if (allowLoopback) 3 else null
                (a == 169 && b == 254) || a == 0 -> null
                a == 10 || (a == 192 && b == 168) || (a == 172 && b in 16..31) -> 0
                a == 100 && b in 64..127 -> 1
                else -> 2
            }
        }
        return candidates.map { it.substringBefore('%') }
            .mapNotNull { ip -> rank(ip)?.let { ip to it } }
            .minByOrNull { it.second } // minBy 取第一个最小值：同级保持候选顺序
            ?.first
    }

    /** 合并一条新发现：同 id 更新（已解析的 host 不被 null 覆盖），新 id 追加；结果按名字排序。 */
    fun merge(list: List<NearbyComputer>, item: NearbyComputer): List<NearbyComputer> {
        val out = list.toMutableList()
        val index = out.indexOfFirst { it.id == item.id }
        if (index >= 0) {
            val old = out[index]
            val host = item.host ?: old.host
            out[index] = item.copy(
                host = host,
                port = if (item.port == 0) old.port else item.port,
                resolveFailed = host == null && old.resolveFailed,
            )
        } else {
            out += item
        }
        return out.sortedWith(compareBy<NearbyComputer, String>(LocalizedStandardOrder) { it.name }.thenBy { it.id })
    }

    /** 把逐个服务的当前条目折叠成展示列表（同 instanceId 的多条合一、按名字排序）。 */
    fun list(items: Collection<NearbyComputer>): List<NearbyComputer> = items.fold(emptyList(), ::merge)
}

/**
 * 浏览 `_ccpanes._tcp` 的平台接口（Android 实现见 `platform.NsdLanBrowser`）。
 * [computers] / [status] 是可观察状态（Compose 快照状态）。
 * 只在配对 / 直连页可见时运行：`start()` / `stop()` 由页面的进入 / 离开驱动。
 */
interface LanBrowser {
    sealed interface Status {
        data object Idle : Status
        data object Searching : Status

        /** 本地网络权限被拒（Android 17+ 的「附近设备 / 本地网络」权限）。 */
        data object Denied : Status
        data class Failed(val message: String) : Status
    }

    val computers: List<NearbyComputer>
    val status: Status

    fun start()

    fun stop()
}
