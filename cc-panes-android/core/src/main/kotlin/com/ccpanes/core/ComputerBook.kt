package com.ccpanes.core

import java.time.Instant
import java.util.UUID
import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.descriptors.PrimitiveKind
import kotlinx.serialization.descriptors.PrimitiveSerialDescriptor
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull

/** 地址簿里的一台电脑。只存非机密元数据；令牌在 [SecretStore]（account = `tokenAccount`）。 */
@Serializable
data class Computer(
    val id: String = UUID.randomUUID().toString(),
    val name: String,
    /** 规范化后的 http(s) 根地址；同一台电脑可有局域网 IP、Tailscale 100.x 等多条。 */
    val addresses: List<String>,
    /** 配对后为密钥库 account（= id）；null = 未配对（Cookie / 免登录直连）。 */
    val tokenAccount: String? = null,
    @Serializable(with = InstantMillisSerializer::class)
    val lastSeen: Instant? = null,
    /** 最近一次连通所用地址（展示用，择优时不作硬依赖）。 */
    val lastAddress: String? = null,
    /** 服务端自报的机器名 / 实例 id / 是否开发版（`/api/device/info`；旧版本无 instanceId）。 */
    val hostname: String? = null,
    val instanceId: String? = null,
    val isDevInstance: Boolean? = null,
    /** 「保持连接」：null 视为开（旧数据迁移后全部保持连接）。 */
    val keepConnected: Boolean? = null,
) {
    val isPaired: Boolean get() = tokenAccount != null
    val isEnabled: Boolean get() = keepConnected ?: true
}

internal object InstantMillisSerializer : KSerializer<Instant> {
    override val descriptor: SerialDescriptor = PrimitiveSerialDescriptor("com.ccpanes.core.InstantMillis", PrimitiveKind.LONG)

    override fun deserialize(decoder: Decoder): Instant = Instant.ofEpochMilli(decoder.decodeLong())

    override fun serialize(encoder: Encoder, value: Instant) = encoder.encodeLong(value.toEpochMilli())
}

/** 地址簿持久化：JSON 存 [KeyValueStore]；首次读取时把旧版单地址 `ccpanes.serverURL` 迁成一条。 */
class ComputerBookStore(val defaults: KeyValueStore) {
    data class Loaded(val computers: List<Computer>, val currentId: String? = null)

    fun load(): Loaded {
        val computers = defaults.string(LIST_KEY)?.let {
            runCatching { CoreJson.decodeFromString(ListSerializer(Computer.serializer()), it) }.getOrNull()
        } ?: return migrateLegacy()
        val current = defaults.string(CURRENT_KEY)
        return Loaded(computers, current?.takeIf { id -> computers.any { it.id == id } } ?: computers.firstOrNull()?.id)
    }

    fun save(computers: List<Computer>, currentId: String?) {
        defaults.set(LIST_KEY, CoreJson.encodeToString(ListSerializer(Computer.serializer()), computers))
        defaults.set(CURRENT_KEY, currentId)
    }

    private fun migrateLegacy(): Loaded {
        val url = defaults.string(LEGACY_SERVER_KEY)?.let(AddressBook::normalize) ?: return Loaded(emptyList())
        val computer = Computer(name = url.host.ifEmpty { "我的电脑" }, addresses = listOf(url.addressString))
        save(listOf(computer), computer.id)
        return Loaded(listOf(computer), computer.id)
    }

    companion object {
        const val LIST_KEY = "ccpanes.computers.v1"
        const val CURRENT_KEY = "ccpanes.currentComputerId"
        const val LEGACY_SERVER_KEY = "ccpanes.serverURL"
    }
}

/**
 * 地址的规范字符串：不带结尾 `/`（`http://192.168.1.10:18080`），地址簿里存的就是它。
 * （OkHttp 的 `toString()` 对根路径总带 `/`。）
 */
val HttpUrl.addressString: String get() = toString().trimEnd('/')

/** 显式写出的端口（等于协议默认端口时视为没写）。 */
internal val HttpUrl.explicitPort: Int? get() = port.takeIf { it != HttpUrl.defaultPort(scheme) }

/** 地址工具：规范化 + 分类（局域网优先、Tailscale 兜底）。 */
object AddressBook {
    enum class Kind(val label: String) {
        // 声明顺序即探测 / 展示顺序
        Lan("局域网"),
        Tailscale("Tailscale"),
        Other("其他"),
    }

    /** 去空白与结尾 `/`、缺协议补 `http://`；只接受带主机名的 http(s) 地址。 */
    fun normalize(raw: String): HttpUrl? {
        var text = raw.trim().trimEnd('/')
        if (text.isEmpty()) return null
        if ("://" !in text) text = "http://$text"
        return text.toHttpUrlOrNull()
    }

    fun kind(url: HttpUrl): Kind {
        val host = url.host.lowercase()
        if (host.endsWith(".ts.net")) return Kind.Tailscale
        if (host == "localhost" || host.endsWith(".local") || host == "::1") return Kind.Lan
        val parts = host.split(".").mapNotNull { it.toIntOrNull() }
        if (parts.size != 4) return Kind.Other
        val (a, b) = parts
        return when {
            a == 127 || a == 10 -> Kind.Lan
            a == 192 && b == 168 -> Kind.Lan
            a == 169 && b == 254 -> Kind.Lan
            a == 172 && b in 16..31 -> Kind.Lan
            a == 100 && b in 64..127 -> Kind.Tailscale
            else -> Kind.Other
        }
    }

    fun kind(raw: String): Kind = normalize(raw)?.let(::kind) ?: Kind.Other

    /**
     * 公网明文：`http://` 且不是局域网 / Tailscale。配对码、设备令牌、供应商密钥走这种地址等于裸奔，
     * 配对与供应商导入一律拒绝（改用局域网 IP、Tailscale 或 https）。
     */
    fun isInsecurePublic(url: HttpUrl): Boolean = !url.isHttps && kind(url) == Kind.Other

    /** 展示 / 探测顺序：局域网 → Tailscale → 其他；同类保持录入顺序。 */
    fun ordered(addresses: List<String>): List<String> = addresses.sortedBy { kind(it) } // sortedBy 稳定
}

/**
 * 电脑显示名：用户改过的名字优先，否则服务端机器名，再否则 `host:port`；
 * 重名时追加「开发版」或端口区分（同一台 Mac 上 release 18080 与 dev 18081 都叫同一个机器名）。
 */
object ComputerNaming {
    fun hostPort(address: String?): String? {
        val url = address?.let(AddressBook::normalize) ?: return null
        return url.explicitPort?.let { "${url.host}:$it" } ?: url.host
    }

    /** 名字是不是「用地址/机器名充当的默认值」（不是用户起的）。 */
    fun isAutoName(c: Computer): Boolean {
        val name = c.name.trim()
        if (name.isEmpty() || name == "电脑" || name == "我的电脑" || name == c.hostname) return true
        return c.addresses.any { address ->
            AddressBook.normalize(address)?.let { name == it.host || name == hostPort(address) } ?: false
        }
    }

    fun baseName(c: Computer): String {
        if (!isAutoName(c)) return c.name
        nonEmpty(c.hostname)?.let { return it }
        return hostPort(primaryAddress(c)) ?: c.name
    }

    fun primaryAddress(c: Computer): String? = c.lastAddress ?: AddressBook.ordered(c.addresses).firstOrNull()

    /** id → 唯一显示名。 */
    fun displayNames(computers: List<Computer>): Map<String, String> {
        val names = computers.associateTo(LinkedHashMap()) { it.id to baseName(it) }
        fun collisions(): List<List<Computer>> =
            computers.groupBy { names[it.id].orEmpty() }.values.filter { it.size > 1 }
        // 第一轮：开发版标记
        for (group in collisions()) {
            for (c in group) if (c.isDevInstance == true) names[c.id] = names[c.id].orEmpty() + " · 开发版"
        }
        // 第二轮：仍重名的追加端口（无端口用完整 host:port）
        for (group in collisions()) {
            for (c in group) {
                val primary = primaryAddress(c)
                val suffix = primary?.let(AddressBook::normalize)?.explicitPort?.let { ":$it" }
                    ?: hostPort(primary)
                    ?: c.id.take(4)
                names[c.id] = names[c.id].orEmpty() + " " + suffix
            }
        }
        return names
    }

    /** 服务端返回 `defaultCwd` 落在 `.cc-panes-dev` 下 = 开发版实例。 */
    fun isDev(info: DeviceInfo): Boolean = info.defaultCwd?.contains(".cc-panes-dev") ?: false
}

/** 按 instanceId 去重：同一个 CC-Panes 实例被以不同地址（局域网 / Tailscale）存了两条时合并为一条。 */
object ComputerDedupe {
    data class Result(
        val computers: List<Computer>,
        /** 被并入别的条目而删掉的 id（其令牌若已无人引用，由调用方清理）。 */
        val removed: List<String>,
    )

    fun merge(computers: List<Computer>): Result {
        val out = mutableListOf<Computer>()
        val removed = mutableListOf<String>()
        val indexByInstance = mutableMapOf<String, Int>()
        for (c in computers) {
            val instance = nonEmpty(c.instanceId)
            val i = instance?.let(indexByInstance::get)
            if (instance == null || i == null) {
                if (instance != null) indexByInstance[instance] = out.size
                out += c
                continue
            }
            val keep = out[i]
            out[i] = keep.copy(
                addresses = keep.addresses + c.addresses.filter { it !in keep.addresses },
                // 保留带令牌的那条身份（令牌 account 不随 id 变）
                tokenAccount = keep.tokenAccount ?: c.tokenAccount,
                name = if (ComputerNaming.isAutoName(keep) && !ComputerNaming.isAutoName(c)) c.name else keep.name,
                lastSeen = listOfNotNull(keep.lastSeen, c.lastSeen).maxOrNull(),
                keepConnected = if (c.keepConnected == true) true else keep.keepConnected,
            )
            removed += c.id
        }
        return Result(out, removed)
    }
}
