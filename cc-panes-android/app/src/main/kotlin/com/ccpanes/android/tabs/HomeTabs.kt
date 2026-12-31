package com.ccpanes.android.tabs

import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Scaffold
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import com.ccpanes.android.ComputerLink
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.HomeDestination
import com.ccpanes.android.HomeStatus
import com.ccpanes.android.LaunchArgs
import com.ccpanes.android.home.HomeTopBar
import com.ccpanes.android.home.SearchCorpus
import com.ccpanes.android.home.issue
import com.ccpanes.android.mirror.MirrorRoute
import com.ccpanes.android.mirror.MirrorTabComputer
import com.ccpanes.android.mirror.MirrorTabState
import com.ccpanes.android.mirror.MirrorTabView
import com.ccpanes.android.search.SearchTabView
import com.ccpanes.android.settings.dot
import com.ccpanes.android.tabschedules.availableTabSchedules
import com.ccpanes.contacts.BotContact
import com.ccpanes.contacts.ContactsTabView
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.MirrorComputer
import com.ccpanes.core.MirrorFixture
import com.ccpanes.core.design.DK
import com.ccpanes.local.LocalEnvironment

// 依赖 hub 的 tab 外壳：把 ConnectionHub 的状态映射成各功能包（mirror / search / contacts）页面要的普通参数。

/** 「通讯录」tab：按电脑分组的 Bot 目录。点 Bot → 对话（电脑离线时进详情）。 */
@Composable
fun ContactsTab(
    hub: ConnectionHub,
    onOpenChat: (BotContact) -> Unit,
    onOpenDetail: (BotContact) -> Unit,
    modifier: Modifier = Modifier,
    actions: @Composable RowScope.() -> Unit = {},
) {
    Scaffold(modifier = modifier, containerColor = DK.canvas, topBar = { HomeTopBar("通讯录", actions = actions) }) { padding ->
        ContactsTabView(
            model = hub.contacts,
            onOpenChat = onOpenChat,
            onOpenDetail = onOpenDetail,
            onRefresh = { hub.refreshAll() },
            modifier = Modifier.fillMaxSize().padding(padding),
        )
    }
}

/** hub 的一条连接 → 「终端」tab 读的电脑。 */
fun mirrorTabComputer(hub: ConnectionHub, link: ComputerLink): MirrorTabComputer = MirrorTabComputer(
    id = link.id,
    name = hub.name(link.id),
    status = link.status.dot(),
    isOnline = link.status.isOnline,
    isConnecting = link.status == ComputerLink.Status.Connecting,
    route = HomeStatus.routeLabel(link.via),
    issue = link.issue,
    mirror = link.mirror,
    canWrite = link.canWrite,
    info = link.info,
    schedules = link.availableTabSchedules,
)

/** 「终端」tab：全部「保持连接」电脑的布局镜像。`mockMirror` 时追加两台虚拟电脑（测多电脑密度）。 */
@Composable
fun MirrorTab(
    hub: ConnectionHub,
    state: MirrorTabState,
    store: KeyValueStore,
    args: LaunchArgs,
    onOpen: (MirrorRoute) -> Unit,
    modifier: Modifier = Modifier,
    actions: @Composable RowScope.() -> Unit = {},
) {
    val extras = if (args.bool("mockMirror") && hub.links.isNotEmpty()) {
        MirrorFixture.extraComputers().map { MirrorComputer(it.id, it.name, it.state.groups, it.online, savedAt = it.state.savedAt) }
    } else {
        emptyList()
    }
    MirrorTabView(
        computers = hub.links.map { mirrorTabComputer(hub, it) },
        onOpen = onOpen,
        onRefresh = { hub.refreshAll() },
        store = store,
        modifier = modifier,
        state = state,
        extraComputers = extras,
        preferredLayoutName = args.string("mirrorLayout"),
        pickerQuery = args.string("layoutPickerQuery").orEmpty(),
        pickerExpanded = args.string("layoutPickerDetent") == "large",
        actions = actions,
    )
}

/** 搜索 tab：跨全部在线电脑的对话 / Bot / 项目 / 终端会话。 */
@Composable
fun SearchTab(
    hub: ConnectionHub,
    local: LocalEnvironment,
    args: LaunchArgs,
    onOpen: (HomeDestination) -> Unit,
    modifier: Modifier = Modifier,
    actions: @Composable RowScope.() -> Unit = {},
) {
    SearchTabView(
        corpus = SearchCorpus.build(hub, local),
        showComputer = hub.links.size > 1,
        onOpen = onOpen,
        modifier = modifier,
        initialQuery = args.string("searchQuery").orEmpty(),
        actions = actions,
    )
}
