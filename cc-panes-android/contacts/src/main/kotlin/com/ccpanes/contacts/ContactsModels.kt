package com.ccpanes.contacts

import com.ccpanes.chat.array
import com.ccpanes.chat.bool
import com.ccpanes.chat.get
import com.ccpanes.chat.int
import com.ccpanes.chat.number
import com.ccpanes.chat.string
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AddressBook
import com.ccpanes.core.Computer
import com.ccpanes.core.CoreJson
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.SessionPhase
import com.ccpanes.core.localizedStandardCompare
import java.text.BreakIterator
import java.time.Instant
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray

// 通讯录（docs/112 §5）的纯数据层：Bot 条目解码（宽松、字段别名集中在这里）、远程权限策略、
// 在线态推导、按电脑分组排序。网络只在 ContactsService 里，界面只读这里的结果。
// 本文件不依赖 Android / Compose，可直接 JVM 单测。

// region 远程权限策略（§5.3）

sealed interface RemotePolicy {
    data object Deny : RemotePolicy
    data object AskOrigin : RemotePolicy
    data object Allowlist : RemotePolicy
    data object Full : RemotePolicy

    /** 电脑端返回了本版本不认识的策略；原文保留，写回时原样带上。 */
    data class Unknown(val value: String) : RemotePolicy

    /** 上行写回的线上值。 */
    val raw: String
        get() = when (this) {
            Deny -> "deny"
            AskOrigin -> "ask_origin"
            Allowlist -> "allowlist"
            Full -> "full"
            is Unknown -> value
        }

    val label: String
        get() = when (this) {
            Deny -> "工具全拒"
            AskOrigin -> "逐条审批"
            Allowlist -> "白名单放行"
            Full -> "完全信任"
            is Unknown -> "未知（$value）"
        }

    val detail: String
        get() = when (this) {
            Deny -> "可以聊天；远程回合里的工具调用一律自动拒绝，提问自动谢绝。"
            AskOrigin -> "所有工具审批留给发起方（手机 / 发起设备）弹卡处理，电脑端主人也可代批。"
            Allowlist -> "勾选的工具类型自动放行，其余仍回传发起方审批。"
            Full -> "远程触发的回合全部自动放行，等于把这台电脑的执行权交给已配对设备（只对设备令牌生效）。每条工具调用仍记入日志可审计。"
            is Unknown -> "电脑端返回了本版本不认识的策略，按最严格理解。"
        }

    /** 需要红色警示（开启时二次确认 + 常驻徽标）。 */
    val isDangerous: Boolean get() = this == Full

    /** `allowlist` 可勾选的一种 ACP ToolKind。 */
    data class AllowKind(val id: String, val label: String)

    companion object {
        /** 契约默认 `ask_origin`；字段缺失按默认理解。 */
        // 注意：这两个不能写成带初始值的属性——接口有默认方法，子对象初始化会先触发这个伴生对象初始化，
        // 那时 `AskOrigin` 等单例还没赋值，存下来的就是 null。
        val default: RemotePolicy get() = AskOrigin

        /** 可选级别（由低到高）。 */
        val levels: List<RemotePolicy> get() = listOf(Deny, AskOrigin, Allowlist, Full)

        fun of(raw: String?): RemotePolicy {
            if (raw.isNullOrEmpty()) return default
            return when (raw.lowercase().replace("-", "_")) {
                "deny", "denied", "off" -> Deny
                "ask_origin", "askorigin", "ask" -> AskOrigin
                "allowlist", "allow_list" -> Allowlist
                "full", "full_access" -> Full
                else -> Unknown(raw)
            }
        }

        /** `allowlist` 可勾选的 ACP ToolKind（与桌面 RemotePolicyDialog 同表；不接受 `*`）。 */
        val allowKinds: List<AllowKind> = listOf(
            AllowKind("read", "读取"), AllowKind("search", "搜索"), AllowKind("fetch", "联网"),
            AllowKind("edit", "编辑"), AllowKind("execute", "执行命令"), AllowKind("other", "其他"),
        )

        fun kindLabel(id: String): String = allowKinds.firstOrNull { it.id == id }?.label ?: id
    }
}

/** `PATCH /api/bots/{id}` 的一次修改（§5.2）：改成 `full` 必须带 `confirmFull:true`。 */
data class BotRemoteChange(
    val policy: RemotePolicy? = null,
    val allowKinds: List<String>? = null,
    val confirmFull: Boolean = false,
) {
    val body: JsonObject
        get() = buildJsonObject {
            if (policy != null) put("remotePolicy", policy.raw)
            if (allowKinds != null) putJsonArray("remoteAllowKinds") { allowKinds.forEach { add(JsonPrimitive(it)) } }
            if (confirmFull) put("confirmFull", true)
        }
}

// endregion

// region Bot 条目

/**
 * `GET /api/bots` 的一项（§5.2：`{id,name,avatar,engineId,personaSummary,status,remotePolicy}`），
 * 加上从同一台电脑 `/api/acp/chats` 合并来的对话态（待审批 / lastSeq）。
 */
data class BotContact(
    /** 所在电脑（ContactNode.id）。 */
    val nodeId: String,
    val botId: String,
    val name: String,
    /** 单个 emoji；空 = 用名字首字。 */
    val avatar: String? = null,
    /** 头像底色（CSS 颜色，如 `#7c3aed`）。 */
    val color: String? = null,
    val engineId: String,
    val personaSummary: String? = null,
    val status: String? = null,
    val remotePolicy: RemotePolicy,
    /** `allowlist` 档自动放行的 ToolKind。 */
    val remoteAllowKinds: List<String> = emptyList(),
    /** 是否对其他设备共享；`/api/bots` 只列共享的，这里恒为 true（保留以防后端改口径）。 */
    val remoteShared: Boolean = true,
    val cwd: String? = null,
    val chatId: String,
    // 来自 /api/acp/chats（对话没在跑时为 null / 0）
    val pendingPermissions: Int = 0,
    val lastSeq: Int? = null,
    val updatedAt: Long? = null,
) {
    val id: String get() = "$nodeId/$botId"

    /** 合并同一台电脑上的对话摘要（`bot-{id}` 那条 ACP chat）；返回合并后的条目。 */
    fun merge(chat: AcpChatSummary): BotContact = copy(
        pendingPermissions = maxOf(pendingPermissions, chat.pendingPermissions ?: 0),
        lastSeq = chat.lastSeq ?: lastSeq,
        updatedAt = chat.updatedAt ?: updatedAt,
        status = status ?: chat.status,
    )

    /** 头像文字：emoji 优先，否则名字首字。 */
    val avatarText: String
        get() {
            if (!avatar.isNullOrEmpty()) return avatar
            return firstGrapheme(name)?.uppercase() ?: "?"
        }

    val avatarIsEmoji: Boolean get() = !avatar.isNullOrEmpty()

    companion object {
        /** 宽松解码：只有 `id` 必需；字段别名集中在这里（后端改名 = 只改这一处）。 */
        fun parse(value: JsonElement, nodeId: String): BotContact? {
            fun str(vararg keys: String): String? {
                for (key in keys) {
                    val s = value[key].string
                    if (s != null && s.trimWhitespaces().isNotEmpty()) return s
                }
                return null
            }
            val botId = str("id", "botId") ?: return null
            return BotContact(
                nodeId = nodeId,
                botId = botId,
                name = str("name", "displayName") ?: botId,
                avatar = str("avatar", "emoji"),
                color = str("color"),
                engineId = str("engineId", "engine") ?: "claude",
                personaSummary = str("personaSummary", "summary", "persona")?.let(::summarize),
                status = str("status", "phase"),
                remotePolicy = RemotePolicy.of(str("remotePolicy", "policy")),
                remoteAllowKinds = value["remoteAllowKinds"].array.orEmpty().mapNotNull { it.string },
                remoteShared = value["remoteShared"].bool ?: true,
                cwd = str("cwd", "effectiveCwd"),
                chatId = str("chatId") ?: "bot-$botId",
                pendingPermissions = value["pendingPermissions"].int ?: 0,
                lastSeq = value["lastSeq"].int,
                updatedAt = value["updatedAt"].number?.toLong(),
            )
        }

        /** 列表响应：裸数组或 `{bots:[…]}` / `{items:[…]}`。 */
        fun parseList(value: JsonElement, nodeId: String): List<BotContact> {
            val items = value.array ?: value["bots"].array ?: value["items"].array ?: return emptyList()
            return items.mapNotNull { parse(it, nodeId) }
        }

        /** 人设摘要只取一行（服务端给全文时兜底截断）。 */
        fun summarize(text: String): String {
            val line = text.lineSequence().firstOrNull { it.isNotEmpty() } ?: text
            val trimmed = line.trimWhitespaces()
            if (trimmed.codePointCount(0, trimmed.length) <= 80) return trimmed
            return trimmed.substring(0, trimmed.offsetByCodePoints(0, 80)) + "…"
        }
    }
}

// endregion

// region 在线态

/** Bot 在通讯录里的状态：先看电脑在不在线，再看审批，再看 Bot 进程相位。 */
sealed interface BotPresence {
    /** 有待审批。 */
    data object Waiting : BotPresence

    /** 生成中 / 启动中。 */
    data object Busy : BotPresence

    /** 已启动、空闲。 */
    data object Online : BotPresence

    /** 未启动（发消息会自动拉起）。 */
    data object Dormant : BotPresence

    /** 进程已退出 / 失败（发消息同样会重新拉起）。 */
    data class Ended(val failed: Boolean) : BotPresence

    /** 所在电脑离线。 */
    data object Unreachable : BotPresence

    /** 映射到设计语言的四种相位色（橙 / 蓝 / 绿 / 灰）。 */
    val phase: SessionPhase
        get() = when (this) {
            Waiting -> SessionPhase.Waiting
            Busy -> SessionPhase.Running
            Online -> SessionPhase.Idle
            Dormant, is Ended, Unreachable -> SessionPhase.Exited
        }

    val label: String
        get() = when (this) {
            Waiting -> "待审批"
            Busy -> "工作中"
            Online -> "在线"
            Dormant -> "未启动"
            is Ended -> if (failed) "失败" else "已退出"
            Unreachable -> "电脑离线"
        }

    val sortRank: Int
        get() = when (this) {
            Waiting -> 0
            Busy -> 1
            Online -> 2
            Dormant -> 3
            is Ended -> 4
            Unreachable -> 5
        }

    companion object {
        fun of(contact: BotContact, nodeOnline: Boolean): BotPresence {
            if (!nodeOnline) return Unreachable
            if (contact.pendingPermissions > 0) return Waiting
            // §5.2 status：idle（未启动）| starting | ready | generating | exited | failed
            return when (contact.status?.lowercase()) {
                "generating", "starting" -> Busy
                "ready" -> Online
                "exited" -> Ended(failed = false)
                "failed" -> Ended(failed = true)
                else -> Dormant
            }
        }
    }
}

// endregion

// region 电脑节点

/** 通讯录里的一台电脑（来自地址簿；mock 时由 fixture 提供）。 */
data class ContactNode(
    val id: String,
    val name: String,
    val isCurrent: Boolean,
    val addresses: List<String> = emptyList(),
    val tokenAccount: String? = null,
    val lastSeen: Instant? = null,
) {
    companion object {
        fun of(computer: Computer, currentId: String?): ContactNode = ContactNode(
            id = computer.id, name = computer.name, isCurrent = computer.id == currentId,
            addresses = computer.addresses, tokenAccount = computer.tokenAccount, lastSeen = computer.lastSeen,
        )
    }
}

/** 拉取一台电脑 Bot 目录的结果。 */
sealed interface NodeStatus {
    data object Loading : NodeStatus
    data object Online : NodeStatus
    data object Offline : NodeStatus

    /** 设备令牌被拒：需在设置里重新配对。 */
    data object TokenRejected : NodeStatus

    /** 电脑可达但 CC-Panes app 未运行（503）。 */
    data object HostUnavailable : NodeStatus

    /** 电脑端版本没有 `/api/bots`（404）。 */
    data object Unsupported : NodeStatus

    data class Error(val detail: String) : NodeStatus

    val isOnline: Boolean get() = this == Online

    val message: String?
        get() = when (this) {
            Loading, Online -> null
            Offline -> "电脑离线"
            TokenRejected -> "令牌失效，请在右上角电脑面板重新配对"
            HostUnavailable -> "电脑端 CC-Panes 未运行"
            Unsupported -> "该电脑的 CC-Panes 版本不支持 Bot 组网，请升级"
            is Error -> detail
        }
}

data class NodeDirectory(
    val status: NodeStatus,
    val bots: List<BotContact> = emptyList(),
    /** 本次连通所用地址的类型（局域网 / Tailscale）。 */
    val via: AddressBook.Kind? = null,
)

// endregion

// region 分组 / 排序 / 搜索

data class ContactSection(
    val node: ContactNode,
    val directory: NodeDirectory,
    val contacts: List<BotContact>,
) {
    val id: String get() = node.id
}

object ContactsDirectory {
    /**
     * 按电脑分组：当前电脑第一，其后在线 → 加载中 → 不可用，同档按名称；
     * 组内：待审批 → 工作中 → 在线 → 未启动，同档按名称。搜索时隐藏无命中的电脑。
     */
    fun sections(
        nodes: List<ContactNode>,
        directories: Map<String, NodeDirectory>,
        query: String = "",
    ): List<ContactSection> {
        val q = query.trim().lowercase()
        val built = nodes.map { node ->
            val directory = directories[node.id] ?: NodeDirectory(NodeStatus.Loading)
            val online = directory.status.isOnline
            val contacts = directory.bots
                .filter { q.isEmpty() || matches(it, node, q) }
                .sortedWith { a, b ->
                    val ra = BotPresence.of(a, online).sortRank
                    val rb = BotPresence.of(b, online).sortRank
                    if (ra != rb) ra.compareTo(rb) else localizedStandardCompare(a.name, b.name)
                }
            ContactSection(node, directory, contacts)
        }
        return built
            .filter { q.isEmpty() || it.contacts.isNotEmpty() }
            .sortedWith { a, b ->
                if (a.node.isCurrent != b.node.isCurrent) return@sortedWith if (a.node.isCurrent) -1 else 1
                val ra = nodeRank(a.directory.status)
                val rb = nodeRank(b.directory.status)
                if (ra != rb) ra.compareTo(rb) else localizedStandardCompare(a.node.name, b.node.name)
            }
    }

    fun nodeRank(status: NodeStatus): Int = when (status) {
        NodeStatus.Online -> 0
        NodeStatus.Loading -> 1
        else -> 2
    }

    /** [query] 须已转小写。 */
    fun matches(contact: BotContact, node: ContactNode, query: String): Boolean =
        listOf(contact.name, contact.personaSummary, contact.engineId, contact.cwd, node.name)
            .any { it.orEmpty().lowercase().contains(query) }

    /** 非当前电脑上的待审批总数（tab 角标；当前电脑的已计入「对话」tab）。 */
    fun remotePending(nodes: List<ContactNode>, directories: Map<String, NodeDirectory>): Int =
        nodes.asSequence()
            .filter { !it.isCurrent }
            .mapNotNull { directories[it.id] }
            .filter { it.status.isOnline }
            .flatMap { it.bots }
            .sumOf { it.pendingPermissions }
}

/**
 * 「有新消息」：按 Bot 对话的 lastSeq 与本机记下的已读 seq 比较（只是一个点，不计数）。
 * 已读表以 JSON（`{contactId: seq}`）存在 [KeyValueStore] 里。
 */
class ContactReadMarks(private val defaults: KeyValueStore) {
    private val marks: Map<String, Int>
        get() = defaults.string(KEY)?.let { runCatching { CoreJson.decodeFromString(serializer, it) }.getOrNull() }
            ?: emptyMap()

    private fun save(all: Map<String, Int>) = defaults.set(KEY, CoreJson.encodeToString(serializer, all))

    fun isUnread(contact: BotContact): Boolean {
        val seq = contact.lastSeq?.takeIf { it > 0 } ?: return false
        val seen = marks[contact.id] ?: return false // 首次见到：不标（避免首装满屏点）
        return seq > seen
    }

    fun markSeen(contact: BotContact) = save(marks + (contact.id to (contact.lastSeq ?: 0)))

    /**
     * 首次见到的 Bot 以当前 lastSeq 为基线（之后有新动静才亮）；电脑端重启后 seq 重新计数时
     * 已读标记大于当前 lastSeq，回落到当前值，免得之后永远不亮。
     */
    fun reconcile(contacts: List<BotContact>) {
        val all = marks.toMutableMap()
        var changed = false
        for (contact in contacts) {
            val seq = contact.lastSeq ?: continue
            val seen = all[contact.id]
            if (seen != null && seq >= seen) continue
            all[contact.id] = seq
            changed = true
        }
        if (changed) save(all)
    }

    companion object {
        const val KEY = "ccpanes.contacts.seenSeq.v1"
        private val serializer = MapSerializer(String.serializer(), Int.serializer())
    }
}

// endregion

// region 文本工具

/** 对应 Foundation `.whitespaces`：只去两端的空格 / 制表符（不含换行）。 */
internal fun String.trimWhitespaces(): String = trim { it == '\t' || Character.isSpaceChar(it) && it != ' ' && it != ' ' }

/** 第一个「用户可见字符」（不拆代理对 / 组合序列）。 */
private fun firstGrapheme(text: String): String? {
    if (text.isEmpty()) return null
    val iterator = BreakIterator.getCharacterInstance()
    iterator.setText(text)
    val end = iterator.next()
    return if (end == BreakIterator.DONE) text else text.substring(0, end)
}

// endregion
