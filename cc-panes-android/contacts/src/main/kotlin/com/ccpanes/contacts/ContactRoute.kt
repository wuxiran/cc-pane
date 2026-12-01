package com.ccpanes.contacts

import kotlinx.serialization.Serializable

/**
 * 通讯录导航目标（`contactId` = `BotContact.id`，即 `电脑id/botId`）。
 * 纯数据：`:app` 的导航栈直接存它（或包进自己的 key），页面见 [ContactDestination]。
 */
@Serializable
sealed interface ContactRoute {
    val contactId: String

    /** 与 Bot 对话。 */
    @Serializable
    data class Chat(override val contactId: String) : ContactRoute

    /** Bot 详情。 */
    @Serializable
    data class Detail(override val contactId: String) : ContactRoute

    companion object {
        /**
         * 导航栈从 [old] 变成 [new] 时被退出的对话（按 `contactId`）。
         * 从对话返回后要「刷新一轮再记已读」，见 [ContactsModel.markChatsSeen]。
         */
        fun poppedChats(old: List<ContactRoute>, new: List<ContactRoute>): List<String> =
            old.filter { it is Chat && it !in new }.map { it.contactId }
    }
}
