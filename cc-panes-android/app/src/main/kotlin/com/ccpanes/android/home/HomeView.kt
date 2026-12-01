package com.ccpanes.android.home

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.Group
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material.icons.outlined.Group
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.HomeRouter
import com.ccpanes.android.HomeTab
import com.ccpanes.core.design.DK

private class TabSpec(val tab: HomeTab, val label: String, val icon: ImageVector, val selectedIcon: ImageVector)

private val tabs = listOf(
    TabSpec(HomeTab.Chat, "对话", Icons.Outlined.Forum, Icons.Filled.Forum),
    TabSpec(HomeTab.Contacts, "通讯录", Icons.Outlined.Group, Icons.Filled.Group),
    TabSpec(HomeTab.Terminal, "终端", Icons.Outlined.Terminal, Icons.Filled.Terminal),
    TabSpec(HomeTab.Workspace, "工作区", Icons.Outlined.Folder, Icons.Filled.Folder),
    TabSpec(HomeTab.Search, "搜索", Icons.Filled.Search, Icons.Filled.Search),
)

/**
 * 首页：对话 · 通讯录 · 终端 · 工作区 四个主 tab + 搜索，数据来自同时在线的全部电脑（ConnectionHub）。
 * 角标 = 各电脑之和：对话 = 非 Bot 对话待审批、通讯录 = Bot 待审批、终端 = 等待输入。
 * tab 栏上方是底部状态条。设置 / 电脑管理从各 tab 右上角的电脑按钮进入。
 */
@Composable
fun HomeView(
    hub: ConnectionHub,
    router: HomeRouter,
    status: HomeStatusContext,
    modifier: Modifier = Modifier,
    content: @Composable (HomeTab) -> Unit,
) {
    val holder = rememberSaveableStateHolder()
    Scaffold(
        modifier = modifier,
        containerColor = DK.canvas,
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        bottomBar = {
            Column {
                HomeStatusBar(status)
                NavigationBar {
                    for (spec in tabs) {
                        val selected = router.tab == spec.tab
                        val badge = when (spec.tab) {
                            HomeTab.Chat -> hub.chatPending
                            HomeTab.Contacts -> hub.contacts.remotePending
                            HomeTab.Terminal -> hub.terminalWaiting
                            else -> 0
                        }
                        NavigationBarItem(
                            selected = selected,
                            onClick = { router.tab = spec.tab },
                            icon = {
                                BadgedBox(badge = { if (badge > 0) Badge { Text(if (badge > 99) "99+" else "$badge") } }) {
                                    Icon(if (selected) spec.selectedIcon else spec.icon, contentDescription = null)
                                }
                            },
                            label = { Text(spec.label) },
                        )
                    }
                }
            }
        },
    ) { padding ->
        Box(Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding)) {
            holder.SaveableStateProvider(router.tab.rawValue) { content(router.tab) }
        }
    }
}
