package com.ccpanes.android.tabschedules

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import com.ccpanes.android.ComputerLink
import com.ccpanes.chat.ChatRoute
import com.ccpanes.chat.ui.ChatMenuAction
import com.ccpanes.chat.ui.ChatScreenExtras
import com.ccpanes.core.MirrorCard
import com.ccpanes.terminal.TerminalMenuAction

// 电脑连接 → 定时任务入口：各页面从这里取模型与目标，旧版电脑（没有接口）一律得到 null，入口不出现。

/** 这台电脑的定时任务；不支持 / 还没拉到过 = null。 */
val ComputerLink.availableTabSchedules: TabSchedulesModel? get() = tabSchedules?.takeIf { it.available }

private val ComputerLink.mirrorCards: List<MirrorCard> get() = mirror?.state?.groups.orEmpty().flatMap { it.cards }

/** 对话页 / 对话列表行的目标：布局里有这个对话标签就带上它的标题和目录。 */
fun ComputerLink.scheduleTarget(route: ChatRoute): TabScheduleTarget =
    mirrorCards.firstOrNull { it.chat?.chatId == route.chatId }?.let(TabScheduleTarget::of) ?: TabScheduleTarget.chat(route)

/** 布局拉到了，但里面没有这个对话的标签：到点时电脑找不到地方发。 */
private fun ComputerLink.isMissingOnDesktop(target: TabScheduleTarget): Boolean =
    target.isChat && mirror?.state?.snapshotAvailable == true && target.tabId?.let(::hasDesktopChatTab) == false

/** 打开某个会话的定时任务面板。 */
@Composable
fun TabSchedulesSheet(link: ComputerLink, target: TabScheduleTarget, onDismiss: () -> Unit) {
    val model = link.tabSchedules ?: return
    TabSchedulesSheet(model, target, link.canWrite, onDismiss, chatNotOpen = link.isMissingOnDesktop(target))
}

/** 终端页菜单项（连同它打开的面板）。 */
@Composable
fun terminalScheduleAction(link: ComputerLink, sessionId: String, title: String): TerminalMenuAction? {
    var open by remember(sessionId) { mutableStateOf(false) }
    if (open) TabSchedulesSheet(link, TabScheduleTarget.terminal(sessionId, title, link.mirrorCards), onDismiss = { open = false })
    if (link.availableTabSchedules == null) return null
    return TerminalMenuAction(rememberTabScheduleText().menu, Icons.Filled.Schedule) { open = true }
}

/** 对话页的菜单项 + 「结束对话」确认框里的提醒（连同打开的面板）。 */
@Composable
fun chatScheduleExtras(link: ComputerLink?, route: ChatRoute): ChatScreenExtras {
    val text = rememberTabScheduleText()
    var open by remember(route.chatId) { mutableStateOf(false) }
    if (link == null) return ChatScreenExtras()
    val target = link.scheduleTarget(route)
    if (open) TabSchedulesSheet(link, target, onDismiss = { open = false })
    val model = link.availableTabSchedules ?: return ChatScreenExtras()
    return ChatScreenExtras(
        menu = ChatMenuAction(text.menu, Icons.Filled.Schedule) { open = true },
        stopWarning = text.endWarning(model.active(target)),
        onConfirmStop = { model.requestReload() },
    )
}
