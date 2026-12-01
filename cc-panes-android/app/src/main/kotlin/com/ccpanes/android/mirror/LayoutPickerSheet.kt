package com.ccpanes.android.mirror

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ccpanes.core.KeyValueStore
import com.ccpanes.core.MirrorComputer
import com.ccpanes.core.MirrorGroup
import com.ccpanes.core.MirrorScope
import com.ccpanes.core.ResolvedMirrorScope
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.SectionLabel
import com.ccpanes.core.design.cardSurface
import com.ccpanes.core.design.pressableCard
import com.ccpanes.core.filterMirrorComputers
import kotlinx.coroutines.launch

/** 选择器的两种视角（记住上次选择，存 [KeyValueStore] 的 [storageKey]）。 */
enum class LayoutPickerMode(val rawValue: String, val title: String) {
    Layouts("layouts", "按布局"),
    Computers("computers", "按电脑"),
    ;

    companion object {
        const val storageKey = "layoutPickerMode"

        fun of(rawValue: String?): LayoutPickerMode = entries.firstOrNull { it.rawValue == rawValue } ?: Layouts
    }
}

/**
 * 「终端」tab 的布局 / 电脑选择器（标题点按弹出的底部 sheet：半屏 / 全屏）：按布局 = 两列卡片网格（多电脑分节）；
 * 按电脑 = 电脑列表，点行选「这台电脑的全部布局」，展开可直接选它的某个布局。顶部搜索按名称过滤。
 *
 * @param status 电脑状态（状态点）；返回 null = 按 isOnline 推断。
 * @param store 记住视角；null = 不持久化。
 * @param expandFully 直接展开到全屏（调试 / 截图用）。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LayoutPickerSheet(
    computers: List<MirrorComputer>,
    resolved: ResolvedMirrorScope,
    current: MirrorScope,
    status: (String) -> LinkDot?,
    onSelect: (MirrorScope) -> Unit,
    onDismiss: () -> Unit,
    store: KeyValueStore? = null,
    initialQuery: String = "",
    expandFully: Boolean = false,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = expandFully)
    val scope = rememberCoroutineScope()
    var mode by remember { mutableStateOf(LayoutPickerMode.of(store?.string(LayoutPickerMode.storageKey))) }
    var query by rememberSaveable { mutableStateOf(initialQuery) }
    var expanded by remember {
        mutableStateOf(setOfNotNull(resolved.layout?.computerId?.takeIf { it.isNotEmpty() } ?: resolved.computerId))
    }

    val multi = computers.size > 1
    val filtered = filterMirrorComputers(computers, query)
    val searching = query.isNotBlank()

    fun close() {
        scope.launch { sheetState.hide() }.invokeOnCompletion { onDismiss() }
    }

    fun choose(next: MirrorScope) {
        onSelect(next)
        close()
    }

    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState, containerColor = DK.canvas) {
        Column(Modifier.fillMaxWidth()) {
            Box(Modifier.fillMaxWidth().padding(horizontal = DK.gutter)) {
                SingleChoiceSegmentedButtonRow(Modifier.align(Alignment.Center).width(200.dp)) {
                    LayoutPickerMode.entries.forEachIndexed { index, item ->
                        SegmentedButton(
                            selected = mode == item,
                            onClick = {
                                mode = item
                                store?.set(LayoutPickerMode.storageKey, item.rawValue)
                            },
                            shape = SegmentedButtonDefaults.itemShape(index, LayoutPickerMode.entries.size),
                            icon = {},
                        ) { Text(item.title, style = IosText.footnote, maxLines = 1) }
                    }
                }
                TextButton(onClick = ::close, modifier = Modifier.align(Alignment.CenterEnd)) { Text("完成") }
            }
            SearchField(
                query, { query = it }, placeholder = "搜索布局或电脑",
                modifier = Modifier.fillMaxWidth().padding(horizontal = DK.gutter, vertical = 8.dp),
            )
            Box(Modifier.fillMaxWidth().weight(1f, fill = false)) {
                LazyVerticalGrid(
                    columns = GridCells.Adaptive(150.dp),
                    contentPadding = PaddingValues(start = DK.gutter, end = DK.gutter, top = 6.dp, bottom = 24.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    when (mode) {
                        LayoutPickerMode.Layouts -> {
                            if (!searching) {
                                fullSpan("everything") { EverythingCard(computers, resolved, multi) { choose(MirrorScope.everything) } }
                            }
                            for (computer in filtered.filter { it.groups.isNotEmpty() }) {
                                if (multi) {
                                    fullSpan("header:" + computer.id) {
                                        SectionLabel(
                                            computer.name, Modifier.padding(horizontal = 4.dp, vertical = 2.dp),
                                            icon = Icons.Filled.Computer, trailing = "${computer.groups.size} 个布局",
                                        )
                                    }
                                }
                                // 电脑名已由分节标题 / 电脑行表达，卡上只标「桌面当前」
                                layoutCards(computer.groups, resolved) { choose(current.selectingLayout(it)) }
                            }
                        }
                        LayoutPickerMode.Computers -> {
                            if (!searching) {
                                fullSpan("all-computers") {
                                    ComputerRow(
                                        id = null, name = "全部电脑", status = null,
                                        detail = "${computers.sumOf { it.groups.size }} 个布局 · ${computers.sumOf { it.sessionCount }} 会话",
                                        waiting = computers.sumOf { it.waitingCount },
                                        selected = resolved.isAll && resolved.computerId == null,
                                        expandable = false, isExpanded = false,
                                        onChoose = { choose(MirrorScope.everything) }, onToggle = {},
                                    )
                                }
                            }
                            for (computer in filtered) {
                                val dot = status(computer.id) ?: if (computer.isOnline) LinkDot.online else LinkDot.offline
                                val isExpanded = searching || computer.id in expanded
                                fullSpan("computer:" + computer.id) {
                                    ComputerRow(
                                        id = computer.id, name = computer.name, status = dot,
                                        detail = computerDetail(computer, dot), waiting = computer.waitingCount,
                                        selected = resolved.isAll && resolved.computerId == computer.id,
                                        expandable = computer.groups.isNotEmpty() && !searching, isExpanded = isExpanded,
                                        onChoose = { choose(MirrorScope.computer(computer.id)) },
                                        onToggle = {
                                            expanded = if (computer.id in expanded) expanded - computer.id else expanded + computer.id
                                        },
                                    )
                                }
                                if (isExpanded && computer.groups.isNotEmpty()) {
                                    layoutCards(computer.groups, resolved) { choose(MirrorScope.layout(it, onComputer = true)) }
                                }
                            }
                        }
                    }
                }
                if (filtered.isEmpty() && searching) {
                    UnavailableView(
                        "没有“${query.trim()}”的结果", Icons.Filled.GridView,
                        modifier = Modifier.matchParentSize(), description = "检查拼写或换一个关键词",
                    )
                }
            }
        }
    }
}

private fun LazyGridScope.fullSpan(key: String, content: @Composable () -> Unit) {
    item(key = key, span = { GridItemSpan(maxLineSpan) }) { content() }
}

private fun LazyGridScope.layoutCards(groups: List<MirrorGroup>, resolved: ResolvedMirrorScope, onPick: (MirrorGroup) -> Unit) {
    items(groups, key = { "layout:" + it.id }) { group ->
        LayoutGridCard(
            group, selected = resolved.layout?.id == group.id,
            modifier = Modifier.pressableCard { onPick(group) },
        )
    }
}

private fun computerDetail(computer: MirrorComputer, status: LinkDot): String = buildList {
    computer.route?.let { add(it) }
    if (!computer.isOnline) {
        add(status.label)
    } else {
        add("${computer.groups.size} 个布局")
        add("${computer.sessionCount} 会话")
    }
}.joinToString(" · ")

/** 首项「全部会话」：全部电脑、全部布局。 */
@Composable
private fun EverythingCard(computers: List<MirrorComputer>, resolved: ResolvedMirrorScope, multi: Boolean, onClick: () -> Unit) {
    val selected = resolved.isAll && resolved.computerId == null
    val sessions = computers.sumOf { it.sessionCount }
    val waiting = computers.sumOf { it.waitingCount }
    val layouts = computers.sumOf { it.groups.size }
    val accent = MaterialTheme.colorScheme.primary
    Row(
        Modifier
            .pressableCard(onClick = onClick)
            .cardSurface(stroke = if (selected) accent else null, padding = 12.dp)
            .semantics { this.selected = selected },
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier.size(40.dp).background(accent.copy(alpha = 0.14f), RoundedCornerShape(10.dp)),
            contentAlignment = Alignment.Center,
        ) { Icon(Icons.Filled.GridView, contentDescription = null, tint = accent, modifier = Modifier.size(22.dp)) }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text("全部会话", style = IosText.subheadline.copy(fontWeight = FontWeight.SemiBold))
            Text(
                if (multi) "${computers.size} 台电脑 · $layouts 个布局 · $sessions 会话" else "$layouts 个布局 · $sessions 会话",
                color = DK.colors.secondary, style = IosText.caption, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
        if (waiting > 0) WaitingBadge(waiting)
        Checkmark(selected)
    }
}

@Composable
private fun ComputerRow(
    id: String?,
    name: String,
    status: LinkDot?,
    detail: String,
    waiting: Int,
    selected: Boolean,
    expandable: Boolean,
    isExpanded: Boolean,
    onChoose: () -> Unit,
    onToggle: () -> Unit,
) {
    Row(
        Modifier.cardSurface(stroke = if (selected) MaterialTheme.colorScheme.primary else null, padding = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier.weight(1f).clickable(onClick = onChoose).semantics { this.selected = selected },
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box {
                Box(Modifier.size(36.dp).background(DK.inset, RoundedCornerShape(9.dp)), contentAlignment = Alignment.Center) {
                    Icon(
                        if (id == null) Icons.Filled.Devices else Icons.Filled.Computer,
                        contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.size(20.dp),
                    )
                }
                if (id != null) {
                    Box(
                        Modifier.align(Alignment.BottomEnd).offset(x = 3.dp, y = 3.dp).background(DK.card, CircleShape).padding(2.dp),
                    ) { LinkStatusDot(status) }
                }
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(name, style = IosText.subheadline.copy(fontWeight = FontWeight.SemiBold), maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(detail, color = DK.colors.secondary, style = IosText.caption, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (waiting > 0) WaitingBadge(waiting)
            Checkmark(selected)
        }
        if (expandable && id != null) {
            val angle by animateFloatAsState(if (isExpanded) 0f else -90f, label = "expand")
            Box(
                Modifier.size(32.dp).background(DK.inset, CircleShape).clickable(onClick = onToggle),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Filled.ExpandMore,
                    contentDescription = if (isExpanded) "收起 $name 的布局" else "展开 $name 的布局",
                    tint = DK.colors.secondary, modifier = Modifier.size(18.dp).rotate(angle),
                )
            }
        }
    }
}

@Composable
private fun Checkmark(selected: Boolean) {
    if (selected) {
        Icon(Icons.Filled.CheckCircle, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(20.dp))
    }
}
