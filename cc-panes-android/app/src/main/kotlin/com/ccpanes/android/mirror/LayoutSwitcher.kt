package com.ccpanes.android.mirror

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.QuestionMark
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ccpanes.core.LayoutShape
import com.ccpanes.core.MirrorGroup
import com.ccpanes.core.MirrorGroupKind
import com.ccpanes.core.PhaseCounts
import com.ccpanes.core.SessionPhase
import com.ccpanes.core.design.DK
import com.ccpanes.core.design.PhaseDot
import com.ccpanes.core.design.color

private val tabularNumbers = TextStyle(fontFeatureSettings = "tnum")

/** 分屏几何缩略图：按 LayoutShape 递归切分，每个 pane 按其最紧急相位着色；可选显示序号、点按回调。 */
@Composable
fun LayoutThumbnail(
    shape: LayoutShape,
    phaseOf: (Int) -> SessionPhase?,
    modifier: Modifier = Modifier,
    spacing: Dp = 2.dp,
    radius: Dp = 3.dp,
    showsOrdinals: Boolean = false,
    /** 紧凑序号（小号数字、不带相位点；等待输入的格子加粗橙框）——布局条用。 */
    compactOrdinals: Boolean = false,
    highlighted: Int? = null,
    onTapPane: ((Int) -> Unit)? = null,
) {
    Box(modifier) {
        ThumbnailNode(shape, phaseOf, spacing, radius, showsOrdinals, compactOrdinals, highlighted, onTapPane)
    }
}

@Composable
private fun ThumbnailNode(
    shape: LayoutShape,
    phaseOf: (Int) -> SessionPhase?,
    spacing: Dp,
    radius: Dp,
    showsOrdinals: Boolean,
    compactOrdinals: Boolean,
    highlighted: Int?,
    onTapPane: ((Int) -> Unit)?,
) {
    when (shape) {
        is LayoutShape.Pane ->
            ThumbnailCell(shape.ordinal, phaseOf(shape.ordinal), radius, showsOrdinals, compactOrdinals, highlighted, onTapPane)
        is LayoutShape.Split -> {
            val weight = { index: Int -> (shape.weights.getOrNull(index) ?: 1.0).toFloat().coerceAtLeast(0.0001f) }
            if (shape.horizontal) {
                Row(Modifier.fillMaxSize(), horizontalArrangement = Arrangement.spacedBy(spacing)) {
                    shape.children.forEachIndexed { index, child ->
                        Box(Modifier.weight(weight(index)).fillMaxHeight()) {
                            ThumbnailNode(child, phaseOf, spacing, radius, showsOrdinals, compactOrdinals, highlighted, onTapPane)
                        }
                    }
                }
            } else {
                Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(spacing)) {
                    shape.children.forEachIndexed { index, child ->
                        Box(Modifier.weight(weight(index)).fillMaxWidth()) {
                            ThumbnailNode(child, phaseOf, spacing, radius, showsOrdinals, compactOrdinals, highlighted, onTapPane)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ThumbnailCell(
    ordinal: Int,
    phase: SessionPhase?,
    radius: Dp,
    showsOrdinals: Boolean,
    compactOrdinals: Boolean,
    highlighted: Int?,
    onTapPane: ((Int) -> Unit)?,
) {
    val fill = phase?.color ?: DK.colors.secondary
    val shape = RoundedCornerShape(radius)
    val isHighlighted = highlighted == ordinal
    val strokeColor = if (isHighlighted) MaterialTheme.colorScheme.primary else fill.copy(alpha = if (phase == null) 0.25f else 0.7f)
    val strokeWidth = if (isHighlighted || (compactOrdinals && phase == SessionPhase.Waiting)) 2.dp else 1.dp
    val textColor = if (phase == null) DK.colors.secondary else MaterialTheme.colorScheme.onSurface
    val label = "窗格 $ordinal，${phase?.label ?: "无终端"}"
    Box(
        Modifier
            .fillMaxSize()
            .clip(shape)
            .background(fill.copy(alpha = if (phase == null) 0.12f else 0.28f))
            .border(strokeWidth, strokeColor, shape)
            .then(if (onTapPane != null) Modifier.clickable { onTapPane(ordinal) } else Modifier)
            .clearAndSetSemantics {
                contentDescription = label
                if (onTapPane != null) role = Role.Button
            },
        contentAlignment = Alignment.Center,
    ) {
        if (compactOrdinals) {
            Text(
                "$ordinal", color = textColor, maxLines = 1,
                style = tabularNumbers.copy(fontSize = 9.sp, lineHeight = 10.sp, fontWeight = FontWeight.Bold),
            )
        } else if (showsOrdinals) {
            Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text("$ordinal", color = textColor, style = IosText.caption.merge(tabularNumbers).copy(fontWeight = FontWeight.Bold))
                if (phase != null) PhaseDot(phase, size = 6.dp)
            }
        }
    }
}

/** 布局缩略图（无几何的组 = 图标占位：手机远程会话 / 未归入布局）。 */
@Composable
fun LayoutPreview(group: MirrorGroup, modifier: Modifier = Modifier) {
    val shape = group.shape
    if (shape != null) {
        LayoutThumbnail(shape, phaseOf = { group.phase(ofPane = it) }, modifier = modifier)
    } else {
        Box(
            modifier.background(DK.colors.gray.copy(alpha = 0.12f), RoundedCornerShape(4.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                if (group.kind == MirrorGroupKind.MobileRemote) Icons.Filled.Smartphone else Icons.Filled.QuestionMark,
                contentDescription = null, tint = DK.colors.secondary, modifier = Modifier.fillMaxHeight(0.7f),
            )
        }
    }
}

/** 相位计数：彩点 + 数字（等待 / 运行 / 空闲 / 结束，0 不显示）。 */
@Composable
fun PhaseCountsRow(counts: PhaseCounts, modifier: Modifier = Modifier) {
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        for (phase in listOf(SessionPhase.Waiting, SessionPhase.Running, SessionPhase.Idle, SessionPhase.Exited)) {
            val n = when (phase) {
                SessionPhase.Waiting -> counts.waiting
                SessionPhase.Running -> counts.running
                SessionPhase.Idle -> counts.idle
                SessionPhase.Exited -> counts.exited
            }
            if (n > 0) {
                Row(
                    Modifier.clearAndSetSemantics { contentDescription = "$n 个${phase.label}" },
                    horizontalArrangement = Arrangement.spacedBy(3.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(6.dp).background(phase.color, CircleShape))
                    Text(
                        "$n", color = DK.colors.secondary,
                        style = IosText.caption2.merge(tabularNumbers).copy(fontWeight = FontWeight.Medium),
                    )
                }
            }
        }
    }
}

/** 橙色「等待输入」角标。 */
@Composable
fun WaitingBadge(count: Int, modifier: Modifier = Modifier) {
    Box(
        modifier
            .defaultMinSize(minWidth = 20.dp, minHeight = 20.dp)
            .background(DK.colors.orange, CircleShape)
            .padding(horizontal = if (count > 9) 4.dp else 0.dp)
            .clearAndSetSemantics { contentDescription = "$count 个等待输入" },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            "$count", color = androidx.compose.ui.graphics.Color.White,
            style = IosText.caption2.merge(tabularNumbers).copy(fontWeight = FontWeight.Bold),
        )
    }
}

/** 选择器里的布局卡：缩略图 + 名称（桌面当前标记）+ 电脑名 + 相位汇总；等待输入角标、选中勾。 */
@Composable
fun LayoutGridCard(group: MirrorGroup, selected: Boolean, modifier: Modifier = Modifier, computerName: String? = null) {
    val accent = MaterialTheme.colorScheme.primary
    val shape = RoundedCornerShape(14.dp)
    val counts = group.counts
    Box(modifier.semantics(mergeDescendants = true) { this.selected = selected }) {
        Column(
            Modifier
                .fillMaxWidth()
                .background(if (selected) accent.copy(alpha = 0.12f) else DK.card, shape)
                .border(
                    if (selected) 2.dp else 1.dp,
                    if (selected) accent else MaterialTheme.colorScheme.onSurface.copy(alpha = 0.06f),
                    shape,
                )
                .padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            LayoutPreview(group, Modifier.fillMaxWidth().height(58.dp))
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    group.title, style = IosText.subheadline.copy(fontWeight = FontWeight.SemiBold),
                    maxLines = 1, overflow = TextOverflow.MiddleEllipsis,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (group.isCurrentLayout) {
                        Icon(Icons.Filled.Computer, contentDescription = "桌面当前布局", tint = accent, modifier = Modifier.size(12.dp))
                    }
                    val detailStyle = IosText.caption2
                    when {
                        computerName != null ->
                            Text(computerName, color = DK.colors.secondary, style = detailStyle, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        group.isCurrentLayout -> Text("桌面当前", color = accent, style = detailStyle, maxLines = 1)
                        else ->
                            Text(kindDetail(group), color = DK.colors.secondary, style = detailStyle, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
            Row(Modifier.heightIn(min = 20.dp), verticalAlignment = Alignment.CenterVertically) {
                PhaseCountsRow(counts)
                Spacer(Modifier.weight(1f).width(4.dp))
                if (selected) {
                    Icon(Icons.Filled.CheckCircle, contentDescription = null, tint = accent, modifier = Modifier.size(18.dp))
                }
            }
        }
        if (counts.waiting > 0) {
            WaitingBadge(
                counts.waiting,
                Modifier.align(Alignment.TopEnd).offset(x = 5.dp, y = (-5).dp).border(2.dp, DK.canvas, CircleShape),
            )
        }
    }
}

private fun kindDetail(group: MirrorGroup): String = when (group.kind) {
    MirrorGroupKind.Layout -> group.shape?.let { "${it.paneCount} 个窗格" } ?: "布局"
    MirrorGroupKind.MobileRemote -> "手机启动"
    MirrorGroupKind.Orphan -> "未在电脑布局中"
}

/**
 * 布局页顶部的细条（~36dp）：左侧分屏小地图（相位着色、小序号、等待格橙框；点格跳到该会话），右侧一行相位汇总。
 * 单窗格布局不显示（调用方判断 [layoutStripIsUseful]）。
 */
@Composable
fun LayoutStrip(group: MirrorGroup, modifier: Modifier = Modifier, onTapPane: (Int) -> Unit) {
    val summary = group.counts.compactSummary
    Row(
        modifier.fillMaxWidth().height(36.dp).semantics { contentDescription = "布局地图，$summary" },
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        group.shape?.let { shape ->
            LayoutThumbnail(
                shape, phaseOf = { group.phase(ofPane = it) },
                modifier = Modifier.width(minOf(132, shape.paneCount * 26 + 20).dp).height(30.dp),
                spacing = 2.dp, radius = 4.dp, compactOrdinals = true, onTapPane = onTapPane,
            )
        }
        Text(
            summary, color = DK.colors.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis,
            style = IosText.caption.merge(tabularNumbers).copy(fontWeight = FontWeight.Medium),
        )
    }
}

fun layoutStripIsUseful(group: MirrorGroup): Boolean = (group.shape?.paneCount ?: 0) > 1
