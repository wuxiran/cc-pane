package com.ccpanes.core

import java.time.Instant

// 「终端」tab 的范围选择（纯逻辑，单测覆盖）：选哪台电脑 / 哪个布局、左右翻页顺序、标题文案、选择器搜索。
// 范围 = 电脑（null = 全部电脑）+ 焦点（全部布局 / 某个布局 / 自动 = 桌面当前布局）。

/** 一台电脑的镜像（多电脑聚合后的输入）。groups 的 computerId 已填好。 */
data class MirrorComputer(
    val id: String,
    val name: String,
    val groups: List<MirrorGroup>,
    val isOnline: Boolean = true,
    /** 线路（局域网 / Tailscale…），无则 null。 */
    val route: String? = null,
    val savedAt: Instant? = null,
) {
    val sessionCount: Int get() = groups.sumOf { it.cards.size }
    val waitingCount: Int get() = groups.sumOf { it.counts.waiting }
}

data class MirrorScope(
    /** null = 全部电脑。 */
    val computerId: String? = null,
    val focus: Focus = Focus.Auto,
) {
    sealed interface Focus {
        /** 未主动选择：调试指定的布局，否则第一个布局（桌面当前布局排在最前）。 */
        data object Auto : Focus

        /** 范围内全部布局（按布局分节）。 */
        data object All : Focus

        /** 某个布局（MirrorGroup.id）。 */
        data class Layout(val id: String) : Focus
    }

    /** 「按布局」网格里选中布局：当前限定的电脑正好是该布局所在电脑就保留限定，否则回到全部电脑（便于跨电脑翻页）。 */
    fun selectingLayout(group: MirrorGroup): MirrorScope =
        MirrorScope(computerId.takeIf { it == group.computerId }, Focus.Layout(group.id))

    /** 翻到某页（null = 全部页），电脑限定不变。 */
    fun paging(pageId: String?): MirrorScope =
        MirrorScope(computerId, pageId?.let { Focus.Layout(it) } ?: Focus.All)

    companion object {
        /** 「全部会话」：全部电脑、全部布局。 */
        val everything = MirrorScope(null, Focus.All)

        /** 按电脑：那台电脑的全部布局。 */
        fun computer(id: String) = MirrorScope(id, Focus.All)

        /** 「按电脑」里展开后选中布局：限定到该电脑（翻页只在这台电脑的布局间）。 */
        fun layout(group: MirrorGroup, onComputer: Boolean) =
            MirrorScope(if (onComputer) group.computerId else null, Focus.Layout(group.id))
    }
}

/** 解析后的范围：失效的电脑 / 布局已回落。 */
data class ResolvedMirrorScope(
    /** 生效的电脑限定（null = 全部电脑）。 */
    val computerId: String?,
    /** 范围内的布局（即翻页顺序）。 */
    val groups: List<MirrorGroup>,
    /** 当前布局；null = 「全部」页。 */
    val layout: MirrorGroup?,
) {
    val isAll: Boolean get() = layout == null

    /** 左右翻页的页序：多于一个布局时首页为「全部」（null），其后按桌面顺序；只有一个布局时就它一页。 */
    val pageIds: List<String?>
        get() = if (groups.size > 1) listOf<String?>(null) + groups.map { it.id } else groups.map { it.id }

    /** 「2/8」式页码（全部页 / 只有一个布局时为 null）。 */
    val pageLabel: String?
        get() {
            if (groups.size <= 1 || layout == null) return null
            val index = groups.indexOfFirst { it.id == layout.id }
            return if (index < 0) null else "${index + 1}/${groups.size}"
        }
}

fun resolveMirrorScope(
    scope: MirrorScope,
    computers: List<MirrorComputer>,
    preferredLayoutName: String? = null,
): ResolvedMirrorScope {
    val computerId = scope.computerId?.takeIf { id -> computers.any { it.id == id } }
    val groups = computers.filter { computerId == null || it.id == computerId }.flatMap { it.groups }
    fun automatic(): MirrorGroup? =
        preferredLayoutName?.let { name -> groups.firstOrNull { it.title == name } } ?: groups.firstOrNull()
    val layout = when (val focus = scope.focus) {
        MirrorScope.Focus.All -> null
        MirrorScope.Focus.Auto -> automatic()
        // 布局被删 / 会话全退：回落到桌面当前布局
        is MirrorScope.Focus.Layout -> groups.firstOrNull { it.id == focus.id } ?: automatic()
    }
    return ResolvedMirrorScope(computerId, groups, layout)
}

/** 顶部标题：布局名 / 电脑名 / 全部会话 + 副标题（同步时间由视图按秒追加）。 */
data class MirrorHeader(
    val title: String,
    val subtitle: String,
    /** 副标题后追加「同步于…」的时间点。 */
    val savedAt: Instant? = null,
)

fun mirrorHeader(resolved: ResolvedMirrorScope, computers: List<MirrorComputer>): MirrorHeader {
    resolved.layout?.let { layout ->
        val computer = computers.firstOrNull { it.id == layout.computerId }
        return MirrorHeader(
            title = layout.title,
            subtitle = (if (layout.isCurrentLayout) "桌面当前 · " else "") +
                "${computer?.name ?: "电脑"} · ${layout.cards.size} 会话",
            savedAt = computer?.savedAt,
        )
    }
    computers.firstOrNull { it.id == resolved.computerId }?.let { computer ->
        return MirrorHeader(computer.name, "全部布局 · ${computer.sessionCount} 会话", computer.savedAt)
    }
    if (computers.size <= 1) {
        val computer = computers.firstOrNull()
        return MirrorHeader("全部会话", "${computer?.name ?: "电脑"} · ${resolved.groups.size} 个布局", computer?.savedAt)
    }
    return MirrorHeader("全部会话", "全部电脑 · ${resolved.groups.size} 个布局", null)
}

/** 选择器搜索：电脑名命中 → 保留该电脑全部布局；否则只留名字命中的布局。空查询原样返回（含无布局的电脑）。 */
fun filterMirrorComputers(computers: List<MirrorComputer>, query: String): List<MirrorComputer> {
    val needle = query.trim()
    if (needle.isEmpty()) return computers
    fun hit(text: String) = text.contains(needle, ignoreCase = true)
    return computers.mapNotNull { computer ->
        if (hit(computer.name)) return@mapNotNull computer
        val narrowed = computer.groups.filter { hit(it.title) }
        if (narrowed.isEmpty()) null else computer.copy(groups = narrowed)
    }
}
