package com.ccpanes.android

import com.ccpanes.chat.ChatRoute
import com.ccpanes.contacts.ContactRoute

/** 根导航栈上的页面（Navigation 3 的 key）。首页以外都是全屏推入，底部 tab 栏随之隐藏。 */
sealed interface Screen {
    /** 底部 tab 外壳。 */
    data object Home : Screen

    data class Terminal(val route: TerminalRoute) : Screen

    /** 电脑上的 Agent 对话。 */
    data class Chat(val route: ChatRoute) : Screen

    /** 手机本机对话。 */
    data class LocalChat(val chatId: String) : Screen

    /** Bot 对话 / Bot 详情（`contactId` = `电脑id/botId`）。 */
    data class Contact(val route: ContactRoute) : Screen

    /** 电脑面板里的子页。 */
    data class Computer(val computerId: String) : Screen
    data object Settings : Screen
    data object Automations : Screen

    /** 手机 ⇄ 电脑文件传输。 */
    data object Transfers : Screen
    data class LocalModels(val startImport: Boolean = false) : Screen
}
