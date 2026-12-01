package com.ccpanes.core

// 桌面布局条（web/components/layoutbar）要的「布局本身」信息：纯函数，单测覆盖。
// 与 MirrorGroup 的区别：MirrorGroup 只收「有活会话」的布局且把桌面当前布局提到最前；
// 布局条要的是桌面原顺序的**全部**普通布局（空布局也在条上），状态桁再按 layoutId join 镜像组。

/**
 * 卡片类型计数桁（web `layoutTypeSummary.ts` + `lib/tabContentType.ts` 的四桁分组）：
 * 终端（含 dsh / agent-chat）/ 浏览器 / 文件（editor / review / file-explorer）/ 工具（memory-manager）。
 * 各桁之和 = 标签总数。
 */
data class LayoutTypeCounts(
    val terminal: Int = 0,
    val browser: Int = 0,
    val files: Int = 0,
    val tools: Int = 0,
) {
    enum class Group { Terminal, Browser, Files, Tools }

    val total: Int get() = terminal + browser + files + tools

    fun count(group: Group): Int = when (group) {
        Group.Terminal -> terminal
        Group.Browser -> browser
        Group.Files -> files
        Group.Tools -> tools
    }

    companion object {
        /** contentType → 分组；未知类型不计（与 web 一致：映射表外的类型不进任何桁）。 */
        fun group(tab: LayoutTab): Group? = when (tab.contentType) {
            "terminal", "dsh", "agent-chat" -> Group.Terminal
            "browser" -> Group.Browser
            "editor", "review", "file-explorer" -> Group.Files
            "memory-manager" -> Group.Tools
            // 字段演进期的旧快照缺 contentType：按终端字段兜底（同 LayoutTab.isTerminal）
            "" -> if (tab.isTerminal) Group.Terminal else null
            else -> null
        }

        fun of(tabs: List<LayoutTab>): LayoutTypeCounts {
            val counts = tabs.mapNotNull(::group).groupingBy { it }.eachCount()
            return LayoutTypeCounts(
                terminal = counts[Group.Terminal] ?: 0,
                browser = counts[Group.Browser] ?: 0,
                files = counts[Group.Files] ?: 0,
                tools = counts[Group.Tools] ?: 0,
            )
        }
    }
}

/** 布局 ↔ 工作空间绑定（web `utils/layoutWorkspace.ts`）：手动绑定优先，否则取首个终端标签的工作空间。 */
data class LayoutWorkspaceBinding(val name: String, val manual: Boolean)

/** 布局条上的一个桌面布局。 */
data class DesktopLayoutInfo(
    val id: String,
    val name: String,
    /** 电脑上当前打开的布局。 */
    val isCurrent: Boolean,
    val workspace: LayoutWorkspaceBinding? = null,
    val typeCounts: LayoutTypeCounts,
)

/** 快照 → 布局条的布局列表：保持桌面顺序，跳过星标布局（web `isNormalLayout`）与无 id 的坏条目。 */
fun desktopLayoutInfos(snapshot: LayoutSnapshot?): List<DesktopLayoutInfo> {
    snapshot ?: return emptyList()
    return snapshot.layouts.mapNotNull { layout ->
        if (layout.id.isEmpty() || layout.kind == "starred") return@mapNotNull null
        val tabs = collectPanels(layout.rootPane).flatMap { it.tabs }
        DesktopLayoutInfo(
            id = layout.id,
            name = layout.name,
            isCurrent = layout.id == snapshot.currentLayoutId,
            workspace = layoutWorkspaceBinding(layout, tabs),
            typeCounts = LayoutTypeCounts.of(tabs),
        )
    }
}

fun layoutWorkspaceBinding(layout: LayoutEntry, tabs: List<LayoutTab>): LayoutWorkspaceBinding? {
    nonEmpty(layout.workspaceName?.trim())?.let { return LayoutWorkspaceBinding(it, manual = true) }
    for (tab in tabs) {
        if (tab.contentType != "terminal") continue
        nonEmpty(tab.workspaceName?.trim())?.let { return LayoutWorkspaceBinding(it, manual = false) }
    }
    return null
}
