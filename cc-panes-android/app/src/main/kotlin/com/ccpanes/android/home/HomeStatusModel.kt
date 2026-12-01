package com.ccpanes.android.home

import com.ccpanes.android.ComputerLink
import com.ccpanes.android.ComputerSheetPage
import com.ccpanes.android.ConnectionHub
import com.ccpanes.android.HomeDestination
import com.ccpanes.android.HomeRouter
import com.ccpanes.android.HomeStatus
import com.ccpanes.android.search.UnifiedSearch
import com.ccpanes.local.LocalEnvironment
import com.ccpanes.local.ProviderImportTarget
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

/** 搜索语料：全部在线电脑的对话 / 历史 / 工作空间 / 镜像 + 通讯录 + 本机对话。 */
object SearchCorpus {
    fun build(hub: ConnectionHub, local: LocalEnvironment?): UnifiedSearch.Corpus {
        val computers = hub.links.filter { it.status.isOnline }.map { link ->
            UnifiedSearch.Computer(
                tag = UnifiedSearch.Tag(link.id, hub.name(link.id)),
                chats = link.chats?.chats.orEmpty(),
                history = link.chats?.visibleHistory.orEmpty(),
                workspaces = link.workspaces?.workspaces.orEmpty(),
                mirror = link.mirror?.state?.groups.orEmpty(),
            )
        }
        return UnifiedSearch.Corpus(
            computers = computers,
            contacts = hub.contacts.sections(""),
            local = local?.chats?.listItems.orEmpty(),
        )
    }
}

/** 能导出供应商的电脑：在线且已配对（导入要带设备令牌）。 */
fun ConnectionHub.importTargets(): List<ProviderImportTarget> = links.mapNotNull { link ->
    val api = link.api?.takeIf { link.status.isOnline } ?: return@mapNotNull null
    ProviderImportTarget.from(link.id, name(link.id), api)
}

/** 底部状态条的数据与点按动作。 */
class HomeStatusModel(
    private val hub: ConnectionHub,
    private val router: HomeRouter,
    private val local: LocalEnvironment?,
    private val scope: CoroutineScope,
    /** 调试：`simulateOffline` 把第一台电脑显示为离线。 */
    private val simulateOffline: Boolean = false,
) {
    val context: HomeStatusContext get() = HomeStatusContext(status, ::tapped)

    val status: HomeStatus
        get() {
            var entries = hub.links.map { link ->
                HomeStatus.Entry(hub.name(link.id), link.status, link.via, link.hostDown, link.linkFailing)
            }
            if (simulateOffline && entries.isNotEmpty()) {
                entries = listOf(entries[0].copy(status = ComputerLink.Status.Offline)) + entries.drop(1)
            }
            return HomeStatus.make(entries, pending = pendingItems.size)
        }

    /** 全部待审批（对话含 Bot 对话）——与搜索 tab 空查询的「需要你处理」同口径（不含终端等待输入）。 */
    val pendingItems: List<HomeDestination>
        get() = UnifiedSearch.suggestions(SearchCorpus.build(hub, local))
            .flatMap { it.hits }
            .filter { it !is UnifiedSearch.Hit.Terminal }
            .map { it.destination }

    /** 状态条点按：异常 → 重连（令牌失效 / 需登录 → 打开电脑面板）；有待审批 → 跳到第一条；否则打开电脑面板。 */
    fun tapped() {
        val bad = hub.troubled.firstOrNull()
        if (status.level == HomeStatus.Level.Warning && bad != null) {
            if (bad.status == ComputerLink.Status.Unauthorized || bad.status == ComputerLink.Status.NeedsLogin) {
                router.sheet = ComputerSheetPage.Computers
            } else {
                scope.launch { hub.reconnect(bad.id) }
            }
            return
        }
        val first = pendingItems.firstOrNull()
        if (first != null) router.open(first) else router.sheet = ComputerSheetPage.Computers
    }
}
