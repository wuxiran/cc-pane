package com.ccpanes.android

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.chat.AcpHistoryEntry
import com.ccpanes.chat.ChatRoute
import com.ccpanes.core.AddressBook

/**
 * 首页四个主 tab + 独立的搜索 tab（底部导航栏最右一项）。
 * 「设置」不占 tab：从各 tab 右上角的电脑头像进入。
 */
enum class HomeTab(val rawValue: String) {
    Chat("chat"),
    Contacts("contacts"),
    Terminal("terminal"),
    Workspace("workspace"),
    Search("search"),
    ;

    companion object {
        fun of(rawValue: String?): HomeTab? = entries.firstOrNull { it.rawValue == rawValue }

        /**
         * 调试：`initialTab chat|contacts|terminal|workspace|search|settings`（settings = 落在对话并打开电脑 / 设置面板）；
         * 带 `openSession` 时默认落在「终端」，带 `openChat` 时落在「对话」。
         */
        fun initial(args: LaunchArgs = LaunchArgs.None): HomeTab {
            args.string("initialTab")?.let { raw ->
                of(raw)?.let { return it }
                if (raw == "settings" || raw == "computers" || raw == "localModels" || raw == "automations") return Chat
            }
            if (args.string("openChat") != null || args.string("openLocalChat") != null) return Chat
            if (args.string("openContact") != null || args.string("contactDetail") != null) return Contacts
            return if (args.string("openSession") == null) Workspace else Terminal
        }

        /** `initialTab settings` 打开设置；`initialTab computers` 只打开电脑面板。 */
        fun initialSheet(args: LaunchArgs = LaunchArgs.None): ComputerSheetPage? = when (args.string("initialTab")) {
            "settings" -> ComputerSheetPage.Settings
            "computers" -> ComputerSheetPage.Computers
            "localModels" -> ComputerSheetPage.LocalModels
            "automations" -> ComputerSheetPage.Automations
            else -> null
        }
    }
}

enum class ComputerSheetPage { Computers, Settings, LocalModels, Automations }

/** 打开终端的导航目标。 */
data class TerminalRoute(
    val sessionId: String,
    val title: String,
    /** 会话所在电脑（ConnectionHub 的 link id）。 */
    val computerId: String = "",
)

/** 跨 tab 跳转目标（统一搜索、底部状态条「去处理」都走这里）。 */
sealed interface HomeDestination {
    /** 对话列表根（「需要你处理」分组在最上面）。 */
    data object ChatList : HomeDestination
    data class Chat(val route: ChatRoute) : HomeDestination
    data class Resume(val entry: AcpHistoryEntry, val computerId: String) : HomeDestination

    /** Bot（id = `电脑id/botId`）；detail = 进详情而不是对话（电脑离线时）。 */
    data class Contact(val id: String, val detail: Boolean) : HomeDestination
    data class Project(val computerId: String, val workspaceId: String, val projectId: String) : HomeDestination
    data class Terminal(val route: TerminalRoute) : HomeDestination

    val tab: HomeTab
        get() = when (this) {
            ChatList, is Chat, is Resume -> HomeTab.Chat
            is Contact -> HomeTab.Contacts
            is Project -> HomeTab.Workspace
            is Terminal -> HomeTab.Terminal
        }
}

/** 首页路由：选中 tab + 一个待消费的跳转（目标 tab 出现后取走）+ 电脑面板。 */
class HomeRouter(tab: HomeTab = HomeTab.Chat, sheet: ComputerSheetPage? = null) {
    var tab by mutableStateOf(tab)
    var pending by mutableStateOf<HomeDestination?>(null)
        private set
    var sheet by mutableStateOf(sheet)

    fun open(destination: HomeDestination) {
        pending = destination
        tab = destination.tab
    }

    /** 目标 tab 取走属于自己的跳转。 */
    fun take(tab: HomeTab): HomeDestination? {
        val destination = pending?.takeIf { it.tab == tab } ?: return null
        pending = null
        return destination
    }
}

/** 底部状态条的内容：聚合全部「保持连接」的电脑。纯数据，便于测试。 */
data class HomeStatus(
    val level: Level,
    /** 主文案：单台 = 电脑名；多台 = 「N 台在线」。 */
    val title: String,
    /** 线路（单台：局域网 / Tailscale / 直连）或异常原因（「1 台离线」「令牌失效」）。 */
    val detail: String?,
    val pending: Int,
) {
    enum class Level(val label: String) {
        Online("已连接"),
        Connecting("连接中"),
        Warning("有电脑连接异常"),
    }

    data class Entry(
        val name: String,
        val status: ComputerLink.Status,
        val via: AddressBook.Kind? = null,
        val hostDown: Boolean = false,
        val linkFailing: Boolean = false,
    )

    companion object {
        fun routeLabel(kind: AddressBook.Kind?): String? = when (kind) {
            AddressBook.Kind.Lan -> "局域网"
            AddressBook.Kind.Tailscale -> "Tailscale"
            AddressBook.Kind.Other -> "直连"
            null -> null
        }

        fun make(entries: List<Entry>, pending: Int): HomeStatus {
            if (entries.isEmpty()) return HomeStatus(Level.Warning, "没有保持连接的电脑", "点按添加", pending)
            val online = entries.filter { it.status.isOnline && !it.linkFailing }
            val connecting = entries.filter { it.status == ComputerLink.Status.Connecting }
            val troubled = entries.filter {
                !it.status.isOnline && it.status != ComputerLink.Status.Connecting || it.linkFailing
            }
            if (entries.size == 1) {
                val only = entries[0]
                if (only.status == ComputerLink.Status.Connecting) {
                    return HomeStatus(Level.Connecting, only.name, "连接中…", pending)
                }
                if (troubled.isNotEmpty()) return HomeStatus(Level.Warning, only.name, reason(only), pending)
                val detail = if (only.hostDown) "CC-Panes 未运行" else routeLabel(only.via)
                return HomeStatus(if (only.hostDown) Level.Warning else Level.Online, only.name, detail, pending)
            }
            val title = if (online.isEmpty() && connecting.isNotEmpty()) "连接中…" else "${online.size} 台在线"
            if (troubled.isNotEmpty()) {
                val detail = if (troubled.size == 1) "${troubled[0].name} ${reason(troubled[0])}" else "${troubled.size} 台离线"
                return HomeStatus(Level.Warning, title, detail, pending)
            }
            if (online.isEmpty()) return HomeStatus(Level.Connecting, title, null, pending)
            val routes = online.mapNotNull { routeLabel(it.via) }.toSet()
            return HomeStatus(Level.Online, title, routes.singleOrNull(), pending)
        }

        fun reason(entry: Entry): String {
            if (entry.linkFailing) return "连接中断"
            return when (entry.status) {
                ComputerLink.Status.Offline -> "离线"
                ComputerLink.Status.Unauthorized -> "令牌失效"
                ComputerLink.Status.NeedsLogin -> "需要登录"
                is ComputerLink.Status.Failed -> "连接失败"
                ComputerLink.Status.Connecting -> "连接中"
                ComputerLink.Status.Online -> if (entry.hostDown) "CC-Panes 未运行" else "在线"
            }
        }
    }
}
