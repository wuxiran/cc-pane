package com.ccpanes.android.mirror

import com.ccpanes.android.HomeDestination
import com.ccpanes.android.TerminalRoute
import com.ccpanes.chat.ChatRoute
import com.ccpanes.core.MirrorCard

// 镜像卡的去处：终端卡接终端 WS，Agent 对话卡打开同一个 chatId 的对话页（与「对话」tab 同一套）。
// 所有点卡入口（终端 tab、工作区启动 sheet、统一搜索）都走这里，避免对话卡被当成 PTY 打开。

fun MirrorCard.terminalRoute(computerId: String): TerminalRoute =
    TerminalRoute(sessionId = sessionId, title = displayTitle, computerId = computerId)

/** Agent 对话卡的路由；终端卡为 null。 */
fun MirrorCard.chatRoute(computerId: String): ChatRoute? {
    val chat = chat ?: return null
    return ChatRoute(chatId = chat.chatId, title = displayTitle, engineId = chat.engineId ?: "", computerId = computerId)
}

/** 跨 tab 跳转（统一搜索）：对话卡去「对话」tab，终端卡去「终端」tab。 */
fun MirrorCard.destination(computerId: String): HomeDestination =
    chatRoute(computerId)?.let { HomeDestination.Chat(it) } ?: HomeDestination.Terminal(terminalRoute(computerId))

/** 「终端」tab 本栏导航：终端页或对话页。 */
sealed interface MirrorRoute {
    data class Terminal(val route: TerminalRoute) : MirrorRoute
    data class Chat(val route: ChatRoute) : MirrorRoute

    companion object {
        fun of(card: MirrorCard, computerId: String): MirrorRoute =
            card.chatRoute(computerId)?.let { Chat(it) } ?: Terminal(card.terminalRoute(computerId))
    }
}
